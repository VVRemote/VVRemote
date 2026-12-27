#pragma once
#if defined(VIBE_HAS_PULSE)
#include "host_audio_streamer.h"
#include <pulse/pulseaudio.h>
#include <atomic>
#include <thread>
#include <chrono>
#include <cstring>
#include <string>

namespace vibe::host_daemon {
  // PulseAudio and the PipeWire PulseAudio bridge both expose the monitor of
  // the selected playback sink. Do not fall back to a physical microphone.
  class PulseMonitor {
    pa_mainloop *loop_ = nullptr;
    pa_context *context_ = nullptr;
    pa_stream *stream_ = nullptr;
    uint32_t index_ = PA_INVALID_INDEX;
    std::string monitor_;
    bool muted_by_us_ = false;
    bool original_mute_ = false;
    uint32_t active_channels_ = 2U;
    uint32_t requested_channels_ = 2U;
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
    bool mute(bool value) {
      if (index_ == PA_INVALID_INDEX || original_mute_ || muted_by_us_ == value) return true;
      int success=0;
      auto done=[](pa_context *,int result,void *out) { *static_cast<int *>(out)=result; };
      if (!complete(pa_context_set_sink_mute_by_index(context_, index_,value,done,&success)) || !success)
        return false;
      muted_by_us_ = value;
      return true;
    }
    bool open() {
      loop_ = pa_mainloop_new();
      if (!loop_) return false;
      context_ = pa_context_new(pa_mainloop_get_api(loop_),"VV Remote");
      if (!context_ || pa_context_connect(context_,nullptr,PA_CONTEXT_NOAUTOSPAWN,nullptr)<0 ||
          !wait_for([&]{return pa_context_get_state(context_)==PA_CONTEXT_READY;})) return false;
      std::string name;
      auto find_sink = [](pa_context *, const pa_server_info *info, void *user) {
        if (info && info->default_sink_name) *static_cast<std::string *>(user)=info->default_sink_name;
      };
      if (!complete(pa_context_get_server_info(context_,find_sink,&name)) || name.empty()) return false;
      auto find_monitor = [](pa_context *,const pa_sink_info *info,int end,void *user) {
        auto &self = *static_cast<PulseMonitor *>(user);
        if (end || !info || !info->monitor_source_name) return;
        self.index_=info->index;
        self.original_mute_=info->mute!=0;
        self.monitor_=info->monitor_source_name;
      };
      return complete(pa_context_get_sink_info_by_name(context_,name.c_str(),find_monitor,this)) && !monitor_.empty();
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
      monitor_.clear();
    }
    bool connect_stream(uint32_t channels) {
      pa_sample_spec format { PA_SAMPLE_FLOAT32NE, 48000, static_cast<uint8_t>(channels) };
      pa_channel_map map {};
      const pa_channel_map *map_ptr = pa_channel_map_init_auto(&map, channels, PA_CHANNEL_MAP_WAVEEX);
      stream_ = pa_stream_new(context_, "Remote desktop audio", &format, map_ptr);
      pa_buffer_attr attrs {UINT32_MAX, UINT32_MAX, UINT32_MAX, UINT32_MAX,
                            static_cast<uint32_t>(480U * channels * sizeof(float))};
      if (!stream_ || pa_stream_connect_record(stream_, monitor_.c_str(), &attrs,
           static_cast<pa_stream_flags_t>(PA_STREAM_ADJUST_LATENCY | PA_STREAM_DONT_MOVE)) < 0 ||
          !wait_for([&]{ return !PA_STREAM_IS_GOOD(pa_stream_get_state(stream_)) ||
                                pa_stream_get_state(stream_) == PA_STREAM_READY; })) {
        stop_recording();
        return false;
      }
      active_channels_ = channels;
      (void) encoder_.configure(audio_mask_from_channels(channels));
      encoder_.reset();
      return true;
    }
    bool capture(uint32_t desired_channels) {
      if (stream_ && desired_channels != requested_channels_) {
        stop_recording();
      }
      if (!stream_) {
        requested_channels_ = desired_channels;
        if (!connect_stream(desired_channels)) {
          if (desired_channels <= 2U || !connect_stream(2U)) return false;
        }
      }
      if (!poll_once() || pa_stream_get_state(stream_) != PA_STREAM_READY) return false;
      const std::size_t frame_bytes = static_cast<std::size_t>(active_channels_) * sizeof(float);
      while (true) {
        const void *data = nullptr;
        size_t bytes = 0;
        if (pa_stream_peek(stream_, &data, &bytes) < 0) return false;
        if (!bytes) break;
        if (data && bytes >= frame_bytes) {
          (void) encoder_.encode_interleaved_f32(
            static_cast<const float *>(data),
            bytes / frame_bytes,
            send_
          );
        }
        if (pa_stream_drop(stream_) < 0) return false;
      }
      return true;
    }
  public:
    explicit PulseMonitor(const EncodedAudioPacketCallback &send):send_(send) {}
    ~PulseMonitor() { close(); }
    void run(
      const std::atomic<bool> &stop,
      const std::atomic<uint8_t> &route,
      const std::atomic<uint16_t> &channels_mask
    ) {
      using T = HostAudioRoutingTarget;
      using namespace std::chrono_literals;
      while (!stop.load(std::memory_order_acquire)) {
        const auto mode = static_cast<T>(route.load(std::memory_order_acquire));
        const uint32_t desired_ch = audio_channels_from_mask(
          normalize_audio_channels_mask(channels_mask.load(std::memory_order_acquire))
        );
        if (mode == T::StandbyRestore || mode == T::ActiveHostOnly) {
          if (loop_) close();
          std::this_thread::sleep_for(65ms);
          continue;
        }
        if ((!context_ && !open()) || !mute(mode == T::ActiveControllerOnly || mode == T::HoldHostMuteOnly)) {
          close();
          std::this_thread::sleep_for(250ms);
          continue;
        }
        if (mode == T::HoldHostMuteOnly) {
          stop_recording();
          if (!poll_once()) close();
        } else if (!capture(desired_ch)) {
          close();
          std::this_thread::sleep_for(180ms);
        }
      }
    }
  };
}
#endif
