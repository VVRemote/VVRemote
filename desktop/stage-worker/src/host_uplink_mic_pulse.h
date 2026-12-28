#pragma once

#include <pulse/pulseaudio.h>
#include <chrono>
#include <string_view>

namespace vibe::host_daemon {
  class PlatformMicEndpoint final: public VirtualMicEndpoint {
    static constexpr const char *sink_name = "vv_remote_mic";
    pa_mainloop *loop_ = nullptr;
    pa_context *context_ = nullptr;
    pa_stream *stream_ = nullptr;
    uint32_t sink_ = PA_INVALID_INDEX;
    uint32_t module_ = PA_INVALID_INDEX;
    bool null_sink_ = false;
    bool separate_ = false;
    bool started_ = false;

    bool poll(int timeout) {
      return pa_mainloop_prepare(loop_, timeout) >= 0 && pa_mainloop_poll(loop_) >= 0 &&
             pa_mainloop_dispatch(loop_) >= 0 && PA_CONTEXT_IS_GOOD(pa_context_get_state(context_));
    }

    template<class Ready>
    bool wait(Ready ready) {
      auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(350);
      while (!ready()) {
        if (std::chrono::steady_clock::now() >= deadline || !poll(10)) {
          return false;
        }
      }
      return true;
    }

    bool complete(pa_operation *op) {
      if (!op) {
        return false;
      }
      const bool ok = wait([&] {
        return pa_operation_get_state(op) != PA_OPERATION_RUNNING;
      });
      if (!ok) {
        pa_operation_cancel(op);
      }
      const bool done = ok && pa_operation_get_state(op) == PA_OPERATION_DONE;
      pa_operation_unref(op);
      return done;
    }

  public:
    ~PlatformMicEndpoint() override {
      if (stream_) {
        pa_stream_disconnect(stream_);
        pa_stream_unref(stream_);
      }
      if (context_) {
        pa_context_disconnect(context_);
        pa_context_unref(context_);
      }
      if (loop_) {
        pa_mainloop_free(loop_);
      }
    }

    bool open() override {
      loop_ = pa_mainloop_new();
      if (!loop_) {
        return false;
      }
      context_ = pa_context_new(pa_mainloop_get_api(loop_), "VV Remote microphone");
      if (!context_ || pa_context_connect(context_, nullptr, PA_CONTEXT_NOAUTOSPAWN, nullptr) < 0 ||
          !wait([&] {
            return pa_context_get_state(context_) == PA_CONTEXT_READY;
          })) {
        return false;
      }

      auto server = [](pa_context *, const pa_server_info *info, void *data) {
        if (info && info->default_sink_name && std::string_view(info->default_sink_name) != sink_name) {
          static_cast<PlatformMicEndpoint *>(data)->separate_ = true;
        }
      };
      if (!complete(pa_context_get_server_info(context_, server, this)) || !separate_) {
        return false;
      }
      auto sink = [](pa_context *, const pa_sink_info *info, int end, void *data) {
        if (end || !info || !info->name || std::string_view(info->name) != sink_name ||
            !info->monitor_source_name || info->monitor_source == PA_INVALID_INDEX ||
            (info->flags & PA_SINK_HARDWARE)) {
          return;
        }
        auto &self = *static_cast<PlatformMicEndpoint *>(data);
        self.sink_ = info->index;
        self.module_ = info->owner_module;
        const char *factory = info->proplist ? pa_proplist_gets(info->proplist, "factory.name") : nullptr;
        self.null_sink_ = (info->driver && std::string_view(info->driver) == "module-null-sink.c") ||
                          (factory && std::string_view(factory) == "support.null-audio-sink");
      };
      if (!complete(pa_context_get_sink_info_by_name(context_, sink_name, sink, this)) ||
          sink_ == PA_INVALID_INDEX) {
        return false;
      }
      if (!null_sink_ && module_ != PA_INVALID_INDEX) {
        auto module = [](pa_context *, const pa_module_info *info, int end, void *data) {
          if (!end && info && info->name && std::string_view(info->name) == "module-null-sink") {
            static_cast<PlatformMicEndpoint *>(data)->null_sink_ = true;
          }
        };
        if (!complete(pa_context_get_module_info(context_, module_, module, this))) {
          return false;
        }
      }
      if (!null_sink_) {
        return false;
      }
      pa_sample_spec format {PA_SAMPLE_S16NE, 48000, 1};
      stream_ = pa_stream_new(context_, "Remote microphone", &format, nullptr);
      // Start corked and verify the actual target after server policy runs.
      // Never create a sink, move a stream or fall back to a default device.
      pa_buffer_attr attrs {5760, 2880, 0, 480, UINT32_MAX};
      auto flags = static_cast<pa_stream_flags_t>(
        PA_STREAM_DONT_MOVE | PA_STREAM_START_CORKED | PA_STREAM_ADJUST_LATENCY
      );
      if (!stream_ || pa_stream_connect_playback(stream_, sink_name, &attrs, flags, nullptr, nullptr) < 0 ||
          !wait([&] {
            const auto state = pa_stream_get_state(stream_);
            return !PA_STREAM_IS_GOOD(state) || state == PA_STREAM_READY;
          })) {
        return false;
      }
      return pa_stream_get_state(stream_) == PA_STREAM_READY && pa_stream_get_device_index(stream_) == sink_;
    }

    int writable() override {
      if (!poll(0) || pa_stream_get_state(stream_) != PA_STREAM_READY ||
          pa_stream_get_device_index(stream_) != sink_) {
        return -1;
      }
      const auto bytes = pa_stream_writable_size(stream_);
      if (bytes == static_cast<size_t>(-1)) {
        return -1;
      }
      return static_cast<int>(std::min<size_t>(480, bytes / sizeof(int16_t)));
    }

    bool write(std::span<const int16_t> pcm) override {
      if (pa_stream_write(stream_, pcm.data(), pcm.size_bytes(), nullptr, 0, PA_SEEK_RELATIVE) < 0) {
        return false;
      }
      if (!started_) {
        auto unpause = [](pa_stream *, int ok, void *data) {
          static_cast<PlatformMicEndpoint *>(data)->started_ = ok != 0;
        };
        if (!complete(pa_stream_cork(stream_, 0, unpause, this)) || !started_) {
          return false;
        }
      }
      return poll(0);
    }
  };
}  // namespace vibe::host_daemon
