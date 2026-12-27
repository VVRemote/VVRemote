#pragma once
#include <filesystem>
#include <fstream>
#include <string>
#include <vector>

namespace vibe::host_daemon::pulse_journal {
  [[nodiscard]] inline std::filesystem::path recovery_path(const std::filesystem::path &config_dir) {
    if (config_dir.empty()) return {};
    return config_dir / "host_audio_recovery.txt";
  }

  [[nodiscard]] inline bool exists(const std::filesystem::path &path) noexcept {
    if (path.empty()) return false;
    std::error_code ec;
    return std::filesystem::is_regular_file(path, ec);
  }

  inline bool write_sink(const std::filesystem::path &path, const std::string &sink_name) noexcept {
    if (path.empty() || sink_name.empty()) return false;
    try {
      std::error_code ec;
      if (const auto parent = path.parent_path(); !parent.empty()) {
        std::filesystem::create_directories(parent, ec);
      }
      const auto tmp = std::filesystem::path(path.string() + ".tmp");
      {
        std::ofstream out(tmp, std::ios::trunc);
        if (!out) return false;
        out << sink_name << "\n";
        out.flush();
        if (!out.good()) return false;
      }
      std::filesystem::rename(tmp, path, ec);
      return !ec;
    } catch (...) {
      return false;
    }
  }

  [[nodiscard]] inline std::vector<std::string> read_sinks(const std::filesystem::path &path) noexcept {
    std::vector<std::string> sinks;
    if (!pulse_journal::exists(path)) return sinks;
    try {
      std::ifstream in(path);
      std::string line;
      while (std::getline(in, line)) {
        while (!line.empty() && (line.back() == '\r' || line.back() == '\n')) {
          line.pop_back();
        }
        if (!line.empty()) sinks.push_back(std::move(line));
      }
    } catch (...) {}
    return sinks;
  }

  inline void remove(const std::filesystem::path &path) noexcept {
    if (path.empty()) return;
    std::error_code ec;
    std::filesystem::remove(path, ec);
  }
}  // namespace vibe::host_daemon::pulse_journal

#if defined(VIBE_HAS_PULSE)
#include "host_audio_streamer.h"
#include <pulse/pulseaudio.h>
#include <atomic>
#include <thread>
#include <chrono>
#include <cstring>

namespace vibe::host_daemon {
  // PulseAudio and the PipeWire PulseAudio bridge both expose the monitor of
  // the selected playback sink. Do not fall back to a physical microphone.
  class PulseMonitor {
    pa_mainloop *loop_ = nullptr;
    pa_context *context_ = nullptr;
    pa_stream *stream_ = nullptr;
    uint32_t index_ = PA_INVALID_INDEX;
    std::string sink_name_;
    std::string monitor_;
    std::filesystem::path journal_path_;
    bool muted_by_us_ = false;
    bool original_mute_ = false;
    HostOpusAudioEncoder encoder_;
    const EncodedAudioPacketCallback &send_;

    bool poll_once() {
      if (!loop_ || pa_mainloop_prepare(loop_, 15) < 0 || pa_mainloop_poll(loop_) < 0 ||
          pa_mainloop_dispatch(loop_) < 0) return false;
      return PA_CONTEXT_IS_GOOD(pa_context_get_state(context_));
    }
    template<class Ready> bool wait_for(Ready ready, int ms = 800) {
      const auto end = std::chrono::steady_clock::now() + std::chrono::milliseconds(ms);
      while (!ready()) if (std::chrono::steady_clock::now() >= end || !poll_once()) return false;
      return true;
    }
    bool complete(pa_operation *op) {
      if (!op) return false;
      const bool ok = wait_for([&] {return pa_operation_get_state(op) != PA_OPERATION_RUNNING;});
      if (!ok) pa_operation_cancel(op);
      const bool done = ok && pa_operation_get_state(op) == PA_OPERATION_DONE;
      pa_operation_unref(op);
      return done;
    }
    void recover_previous_crash_mute() {
      if (!context_ || pa_context_get_state(context_) != PA_CONTEXT_READY) return;
      if (!pulse_journal::exists(journal_path_)) return;
      const auto sinks = pulse_journal::read_sinks(journal_path_);
      auto done = [](pa_context *, int result, void *out) { *static_cast<int *>(out) = result; };
      for (const auto &sink : sinks) {
        int success = 0;
        (void)complete(pa_context_set_sink_mute_by_name(context_, sink.c_str(), 0, done, &success));
      }
      pulse_journal::remove(journal_path_);
    }
    bool connect_context() {
      loop_ = pa_mainloop_new();
      if (!loop_) return false;
      context_ = pa_context_new(pa_mainloop_get_api(loop_), "VV Remote");
      if (!context_ || pa_context_connect(context_, nullptr, PA_CONTEXT_NOAUTOSPAWN, nullptr) < 0 ||
          !wait_for([&] { return pa_context_get_state(context_) == PA_CONTEXT_READY; })) return false;
      recover_previous_crash_mute();
      return true;
    }
    bool mute(bool value) {
      if (index_ == PA_INVALID_INDEX || original_mute_ || muted_by_us_ == value) return true;
      int success=0;
      auto done=[](pa_context *,int result,void *out) { *static_cast<int *>(out)=result; };
      if (!complete(pa_context_set_sink_mute_by_index(context_, index_,value,done,&success)) || !success)
        return false;
      muted_by_us_ = value;
      if (value) {
        (void)pulse_journal::write_sink(journal_path_, sink_name_);
      } else {
        pulse_journal::remove(journal_path_);
      }
      return true;
    }
    bool open() {
      if (!connect_context()) return false;
      std::string name;
      auto find_sink = [](pa_context *, const pa_server_info *info, void *user) {
        if (info && info->default_sink_name) *static_cast<std::string *>(user)=info->default_sink_name;
      };
      if (!complete(pa_context_get_server_info(context_,find_sink,&name)) || name.empty()) return false;
      auto find_monitor = [](pa_context *,const pa_sink_info *info,int end,void *user) {
        auto &self = *static_cast<PulseMonitor *>(user);
        if (end || !info || !info->monitor_source_name) return;
        self.index_=info->index;
        self.sink_name_ = info->name ? info->name : "";
        self.original_mute_=info->mute!=0;
        self.monitor_=info->monitor_source_name;
      };
      if (!complete(pa_context_get_sink_info_by_name(context_,name.c_str(),find_monitor,this)) || monitor_.empty())
        return false;
      if (sink_name_.empty()) sink_name_ = std::move(name);
      return true;
    }
    void stop_recording() {
      if (!stream_) return;
      pa_stream_disconnect(stream_);
      pa_stream_unref(stream_);
      stream_ = nullptr;
      encoder_.reset();
    }
    void close() {
      stop_recording();
      if (context_) {
        if (pa_context_get_state(context_) == PA_CONTEXT_READY) (void)mute(false);
        pa_context_disconnect(context_);
        pa_context_unref(context_);
        context_=nullptr;
      }
      if (loop_) { pa_mainloop_free(loop_); loop_=nullptr; }
      index_=PA_INVALID_INDEX;
      original_mute_=muted_by_us_=false;
      sink_name_.clear();
      monitor_.clear();
    }
    bool capture() {
      if (!stream_) {
        pa_sample_spec format { PA_SAMPLE_FLOAT32NE,48000,2 };
        stream_ = pa_stream_new(context_,"Remote desktop audio",&format,nullptr);
        pa_buffer_attr attrs {UINT32_MAX,UINT32_MAX,UINT32_MAX,UINT32_MAX,480*2*sizeof(float)};
        if (!stream_ || pa_stream_connect_record(stream_,monitor_.c_str(),&attrs,
             static_cast<pa_stream_flags_t>(PA_STREAM_ADJUST_LATENCY|PA_STREAM_DONT_MOVE)) < 0 ||
            !wait_for([&]{return !PA_STREAM_IS_GOOD(pa_stream_get_state(stream_)) ||
                              pa_stream_get_state(stream_)==PA_STREAM_READY;})) return false;
      }
      if (!poll_once() || pa_stream_get_state(stream_)!=PA_STREAM_READY) return false;
      while (true) {
        const void *data=nullptr;
        size_t bytes=0;
        if (pa_stream_peek(stream_,&data,&bytes)<0) return false;
        if (!bytes) break;
        if (data) (void)encoder_.encode_interleaved_stereo_f32(static_cast<const float *>(data),
             static_cast<uint32_t>(bytes/(2*sizeof(float))),send_);
        if (pa_stream_drop(stream_)<0) return false;
      }
      return true;
    }
  public:
    explicit PulseMonitor(const std::filesystem::path &config_dir, const EncodedAudioPacketCallback &send)
        : journal_path_(pulse_journal::recovery_path(config_dir)), send_(send) {}
    ~PulseMonitor() { close(); }
    void run(const std::atomic<bool> &stop, const std::atomic<uint8_t> &route) {
      using T = HostAudioRoutingTarget;
      using namespace std::chrono_literals;
      while (!stop.load(std::memory_order_acquire)) {
        const auto mode = static_cast<T>(route.load(std::memory_order_acquire));
        if (!context_ && pulse_journal::exists(journal_path_)) {
          (void)connect_context();
          close();
        }
        if (mode == T::StandbyRestore || mode == T::ActiveHostOnly) {
          if (loop_) close();
          std::this_thread::sleep_for(65ms);
          continue;
        }
        if ((!context_ && !open()) || !mute(mode==T::ActiveControllerOnly || mode==T::HoldHostMuteOnly)) {
          close();
          std::this_thread::sleep_for(250ms);
          continue;
        }
        if (mode == T::HoldHostMuteOnly) {
          stop_recording();
          if (!poll_once()) close();
        } else if (!capture()) {
          close();
          std::this_thread::sleep_for(180ms);
        }
      }
    }
  };
}
#endif
