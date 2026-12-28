/**
 * @file src/vibe_quic/vsp_virtual_mic_backend.cpp
 * @brief Platform virtual microphone backends for Linux (PulseAudio/PipeWire),
 *        Windows (WASAPI render to user-installed loopback endpoint), and
 *        macOS (CoreAudio HAL output to user-installed loopback device).
 */
#include "vsp_virtual_mic_backend.h"

#include <algorithm>
#include <cctype>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#if defined(__linux__) && !defined(VIBE_VSP_COORDINATOR_STANDALONE_TEST) && (defined(VIBE_HAS_PULSE) || __has_include(<pulse/pulseaudio.h>))
  #include <pulse/pulseaudio.h>
  #define VIBE_VIRTUAL_MIC_PULSE 1
#elif defined(_WIN32)
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <objbase.h>
  #include <mmdeviceapi.h>
  #include <audioclient.h>
  #include <wrl/client.h>
  #define VIBE_VIRTUAL_MIC_WASAPI 1
#elif defined(__APPLE__)
  #include <CoreAudio/CoreAudio.h>
  #include <CoreFoundation/CoreFoundation.h>
  #include "../platform/macos/coreaudio_helpers.h"
  #define VIBE_VIRTUAL_MIC_COREAUDIO 1
#endif

namespace vibe::audio {

  namespace {

    [[maybe_unused]] std::string to_lower_ascii(std::string s) {
      for (char &c : s) {
        if (c >= 'A' && c <= 'Z') {
          c = static_cast<char>(c - 'A' + 'a');
        }
      }
      return s;
    }

    [[maybe_unused]] std::string resolve_preferred_device(const VirtualMicConfig &cfg) {
      if (!cfg.preferred_device_name.empty()) {
        return cfg.preferred_device_name;
      }
      if (const char *env = std::getenv("VV_VIRTUAL_MIC_DEVICE"); env != nullptr && env[0] != '\0') {
        return std::string(env);
      }
      return {};
    }

    class NullVirtualMicBackend final : public IVirtualMicBackend {
    public:
      explicit NullVirtualMicBackend(std::string reason) : reason_(std::move(reason)) {}

      bool open(const VirtualMicConfig &) noexcept override { return false; }
      void close() noexcept override {}
      bool is_ready() const noexcept override { return false; }
      VirtualMicStatus status() const noexcept override {
        VirtualMicStatus s {};
        s.ready = false;
        s.backend_name = "none";
        s.last_error = reason_;
        return s;
      }
      bool write_pcm_48khz_mono(std::span<const int16_t>) noexcept override { return false; }

    private:
      std::string reason_;
    };

#if defined(VIBE_VIRTUAL_MIC_PULSE)
    class PulseVirtualMicBackend final : public IVirtualMicBackend {
    public:
      ~PulseVirtualMicBackend() override { close(); }

      bool open(const VirtualMicConfig &) noexcept override {
        std::lock_guard<std::mutex> lk(mu_);
        close_locked();

        loop_ = pa_mainloop_new();
        if (loop_ == nullptr) {
          last_error_ = "pa_mainloop_new failed";
          return false;
        }
        ctx_ = pa_context_new(pa_mainloop_get_api(loop_), "VVRemote Virtual Microphone");
        if (ctx_ == nullptr) {
          last_error_ = "pa_context_new failed";
          close_locked();
          return false;
        }
        if (pa_context_connect(ctx_, nullptr, PA_CONTEXT_NOAUTOSPAWN, nullptr) < 0 ||
            !wait_for_locked([this]() {
              const auto st = pa_context_get_state(ctx_);
              return st == PA_CONTEXT_READY || !PA_CONTEXT_IS_GOOD(st);
            }, 1000) ||
            pa_context_get_state(ctx_) != PA_CONTEXT_READY) {
          last_error_ = "PulseAudio/PipeWire server unavailable";
          close_locked();
          return false;
        }

        const std::string null_args =
          std::string("sink_name=") + kLinuxVirtualMicSinkName +
          " rate=48000 channels=1 channel_map=mono"
          " sink_properties=device.description=VVRemote_Virtual_Mic_Sink";
        null_sink_module_idx_ = load_module_locked("module-null-sink", null_args.c_str());
        if (null_sink_module_idx_ == PA_INVALID_INDEX) {
          last_error_ = "Failed to load PulseAudio module-null-sink";
          close_locked();
          return false;
        }

        const std::string remap_args =
          std::string("master=") + kLinuxVirtualMicSinkName + ".monitor"
          " source_name=" + kLinuxVirtualMicSourceName +
          " rate=48000 channels=1 channel_map=mono"
          " source_properties=device.description=VVRemote_Virtual_Microphone";
        remap_source_module_idx_ = load_module_locked("module-remap-source", remap_args.c_str());
        if (remap_source_module_idx_ == PA_INVALID_INDEX) {
          last_error_ = "Failed to load PulseAudio module-remap-source";
          close_locked();
          return false;
        }

        pa_sample_spec spec {};
        spec.format = PA_SAMPLE_S16LE;
        spec.rate = 48000U;
        spec.channels = 1U;

        stream_ = pa_stream_new(ctx_, "VVRemote Uplink Microphone", &spec, nullptr);
        if (stream_ == nullptr) {
          last_error_ = "pa_stream_new failed";
          close_locked();
          return false;
        }

        pa_buffer_attr attr {};
        attr.maxlength = static_cast<uint32_t>(4800U * sizeof(int16_t));  // 100 ms max
        attr.tlength = static_cast<uint32_t>(960U * sizeof(int16_t));     // 20 ms target
        attr.prebuf = static_cast<uint32_t>(480U * sizeof(int16_t));      // 10 ms prebuf
        attr.minreq = static_cast<uint32_t>(480U * sizeof(int16_t));
        attr.fragsize = UINT32_MAX;

        const auto flags = static_cast<pa_stream_flags_t>(PA_STREAM_ADJUST_LATENCY | PA_STREAM_DONT_MOVE);
        if (pa_stream_connect_playback(stream_, kLinuxVirtualMicSinkName, &attr, flags, nullptr, nullptr) < 0 ||
            !wait_for_locked([this]() {
              const auto st = pa_stream_get_state(stream_);
              return st == PA_STREAM_READY || !PA_STREAM_IS_GOOD(st);
            }, 1000) ||
            pa_stream_get_state(stream_) != PA_STREAM_READY) {
          last_error_ = "pa_stream_connect_playback failed";
          close_locked();
          return false;
        }

        ready_.store(true, std::memory_order_release);
        last_error_.clear();
        set_active_virtual_mic_device_id(kLinuxVirtualMicSinkName);
        return true;
      }

      void close() noexcept override {
        std::lock_guard<std::mutex> lk(mu_);
        close_locked();
      }

      bool is_ready() const noexcept override {
        return ready_.load(std::memory_order_acquire);
      }

      VirtualMicStatus status() const noexcept override {
        std::lock_guard<std::mutex> lk(mu_);
        VirtualMicStatus s {};
        s.ready = ready_.load(std::memory_order_acquire);
        s.backend_name = "pulseaudio";
        s.device_name = s.ready ? "VVRemote Virtual Microphone" : std::string {};
        s.device_id = s.ready ? std::string(kLinuxVirtualMicSinkName) : std::string {};
        s.last_error = last_error_;
        return s;
      }

      bool write_pcm_48khz_mono(std::span<const int16_t> pcm) noexcept override {
        if (pcm.empty()) return true;
        std::lock_guard<std::mutex> lk(mu_);
        if (!ready_.load(std::memory_order_acquire) || stream_ == nullptr || ctx_ == nullptr) {
          return false;
        }
        const uint8_t *ptr = reinterpret_cast<const uint8_t *>(pcm.data());
        std::size_t remaining = pcm.size() * sizeof(int16_t);
        const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(50);

        while (remaining > 0U) {
          if (!poll_once_locked(5) || pa_stream_get_state(stream_) != PA_STREAM_READY) {
            ready_.store(false, std::memory_order_release);
            last_error_ = "PulseAudio stream disconnected";
            return false;
          }
          const std::size_t writable = pa_stream_writable_size(stream_);
          if (writable == static_cast<std::size_t>(-1)) {
            ready_.store(false, std::memory_order_release);
            last_error_ = "pa_stream_writable_size error";
            return false;
          }
          if (writable == 0U) {
            if (std::chrono::steady_clock::now() >= deadline) {
              return false;
            }
            continue;
          }
          const std::size_t chunk = std::min(remaining, writable);
          if (pa_stream_write(stream_, ptr, chunk, nullptr, 0, PA_SEEK_RELATIVE) < 0) {
            ready_.store(false, std::memory_order_release);
            last_error_ = "pa_stream_write failed";
            return false;
          }
          ptr += chunk;
          remaining -= chunk;
        }
        (void) poll_once_locked(0);
        return true;
      }

      void flush_silence() noexcept override {
        std::lock_guard<std::mutex> lk(mu_);
        if (stream_ == nullptr || ctx_ == nullptr || !ready_.load(std::memory_order_acquire)) {
          return;
        }
        if (pa_operation *op = pa_stream_flush(stream_, nullptr, nullptr)) {
          complete_op_locked(op, 200);
        }
      }

    private:
      bool poll_once_locked(int timeout_ms) noexcept {
        if (loop_ == nullptr || ctx_ == nullptr) return false;
        if (pa_mainloop_prepare(loop_, timeout_ms * 1000) < 0 ||
            pa_mainloop_poll(loop_) < 0 ||
            pa_mainloop_dispatch(loop_) < 0) {
          return false;
        }
        return PA_CONTEXT_IS_GOOD(pa_context_get_state(ctx_));
      }

      template <typename Pred>
      bool wait_for_locked(Pred pred, int timeout_ms) noexcept {
        const auto end = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeout_ms);
        while (!pred()) {
          if (std::chrono::steady_clock::now() >= end || !poll_once_locked(10)) {
            return false;
          }
        }
        return true;
      }

      void complete_op_locked(pa_operation *op, int timeout_ms = 800) noexcept {
        if (op == nullptr) return;
        const bool ok = wait_for_locked([&]() {
          return pa_operation_get_state(op) != PA_OPERATION_RUNNING;
        }, timeout_ms);
        if (!ok) pa_operation_cancel(op);
        pa_operation_unref(op);
      }

      uint32_t load_module_locked(const char *mod_name, const char *args) noexcept {
        struct LoadResult {
          bool done = false;
          uint32_t index = PA_INVALID_INDEX;
        } res;
        auto cb = [](pa_context *, uint32_t idx, void *userdata) {
          auto *r = static_cast<LoadResult *>(userdata);
          r->index = idx;
          r->done = true;
        };
        pa_operation *op = pa_context_load_module(ctx_, mod_name, args, cb, &res);
        if (op == nullptr) return PA_INVALID_INDEX;
        complete_op_locked(op, 1000);
        return res.done ? res.index : PA_INVALID_INDEX;
      }

      void unload_module_locked(uint32_t &mod_idx) noexcept {
        if (mod_idx == PA_INVALID_INDEX || ctx_ == nullptr) {
          mod_idx = PA_INVALID_INDEX;
          return;
        }
        if (pa_context_get_state(ctx_) == PA_CONTEXT_READY) {
          auto cb = [](pa_context *, int, void *) {};
          if (pa_operation *op = pa_context_unload_module(ctx_, mod_idx, cb, nullptr)) {
            complete_op_locked(op, 500);
          }
        }
        mod_idx = PA_INVALID_INDEX;
      }

      void close_locked() noexcept {
        ready_.store(false, std::memory_order_release);
        if (active_virtual_mic_device_id() == kLinuxVirtualMicSinkName) {
          set_active_virtual_mic_device_id({});
        }
        if (stream_ != nullptr) {
          pa_stream_disconnect(stream_);
          pa_stream_unref(stream_);
          stream_ = nullptr;
        }
        unload_module_locked(remap_source_module_idx_);
        unload_module_locked(null_sink_module_idx_);
        if (ctx_ != nullptr) {
          pa_context_disconnect(ctx_);
          pa_context_unref(ctx_);
          ctx_ = nullptr;
        }
        if (loop_ != nullptr) {
          pa_mainloop_free(loop_);
          loop_ = nullptr;
        }
      }

      mutable std::mutex mu_;
      std::atomic<bool> ready_ {false};
      pa_mainloop *loop_ = nullptr;
      pa_context *ctx_ = nullptr;
      pa_stream *stream_ = nullptr;
      uint32_t null_sink_module_idx_ = PA_INVALID_INDEX;
      uint32_t remap_source_module_idx_ = PA_INVALID_INDEX;
      std::string last_error_;
    };
#endif  // VIBE_VIRTUAL_MIC_PULSE

#if defined(VIBE_VIRTUAL_MIC_WASAPI)
    inline constexpr PROPERTYKEY kMicPkeyDeviceFriendlyName {
      {0xa45c254e, 0xdf1c, 0x4efd, {0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0}}, 14
    };

    std::string wide_to_utf8(const std::wstring &w) {
      if (w.empty()) return {};
      const int n = WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), nullptr, 0, nullptr, nullptr);
      if (n <= 0) return {};
      std::string out(static_cast<std::size_t>(n), '\0');
      WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), out.data(), n, nullptr, nullptr);
      return out;
    }

    int score_windows_loopback_mic_candidate(const std::string &friendly_lower, const std::string &preferred_lower) {
      if (!preferred_lower.empty()) {
        return friendly_lower.find(preferred_lower) != std::string::npos ? 100 : -1;
      }
      // Never route uplink mic into downlink speaker virtual sinks.
      if (friendly_lower.find("steam streaming speakers") != std::string::npos) {
        return -1;
      }
      if (friendly_lower.find("cable input") != std::string::npos ||
          friendly_lower.find("vb-audio virtual cable") != std::string::npos) {
        return 90;
      }
      if (friendly_lower.find("steam streaming microphone") != std::string::npos) {
        return 80;
      }
      if (friendly_lower.find("virtual audio cable") != std::string::npos ||
          friendly_lower.find("voicemeeter input") != std::string::npos ||
          friendly_lower.find("voicemeeter aux input") != std::string::npos) {
        return 70;
      }
      return -1;
    }

    class WasapiVirtualMicBackend final : public IVirtualMicBackend {
    public:
      ~WasapiVirtualMicBackend() override { close(); }

      bool open(const VirtualMicConfig &cfg) noexcept override {
        std::lock_guard<std::mutex> lk(mu_);
        close_locked();

        const HRESULT com_hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
        if (SUCCEEDED(com_hr)) {
          com_initialized_ = true;
          com_init_thread_id_ = GetCurrentThreadId();
        } else if (com_hr != RPC_E_CHANGED_MODE) {
          last_error_ = "CoInitializeEx failed";
          return false;
        }

        if (!open_wasapi_locked(cfg)) {
          // All local ComPtr instances in open_wasapi_locked() are destroyed
          // before close_locked() resets member interfaces and uninitializes COM.
          close_locked();
          return false;
        }
        return true;
      }

      void close() noexcept override {
        std::lock_guard<std::mutex> lk(mu_);
        close_locked();
      }

      bool is_ready() const noexcept override {
        return ready_.load(std::memory_order_acquire);
      }

      VirtualMicStatus status() const noexcept override {
        std::lock_guard<std::mutex> lk(mu_);
        VirtualMicStatus s {};
        s.ready = ready_.load(std::memory_order_acquire);
        s.backend_name = "wasapi";
        s.device_name = device_name_;
        s.device_id = device_id_;
        s.last_error = last_error_;
        return s;
      }

      bool write_pcm_48khz_mono(std::span<const int16_t> pcm) noexcept override {
        if (pcm.empty()) return true;
        std::lock_guard<std::mutex> lk(mu_);
        if (!ready_.load(std::memory_order_acquire) || !audio_client_ || !render_client_) {
          return false;
        }

        std::size_t offset = 0U;
        const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(50);
        while (offset < pcm.size()) {
          UINT32 padding = 0;
          const HRESULT phr = audio_client_->GetCurrentPadding(&padding);
          if (phr == AUDCLNT_E_DEVICE_INVALIDATED || phr == AUDCLNT_E_SERVICE_NOT_RUNNING) {
            ready_.store(false, std::memory_order_release);
            last_error_ = "WASAPI virtual mic endpoint invalidated";
            return false;
          }
          if (FAILED(phr)) return false;

          const UINT32 avail = (buffer_frames_ > padding) ? (buffer_frames_ - padding) : 0U;
          if (avail == 0U) {
            if (std::chrono::steady_clock::now() >= deadline) return false;
            std::this_thread::sleep_for(std::chrono::milliseconds(2));
            continue;
          }

          const UINT32 frames = static_cast<UINT32>(
            std::min<std::size_t>(pcm.size() - offset, static_cast<std::size_t>(avail))
          );
          BYTE *dst = nullptr;
          if (FAILED(render_client_->GetBuffer(frames, &dst)) || dst == nullptr) {
            return false;
          }
          auto *dst16 = reinterpret_cast<int16_t *>(dst);
          if (opened_channels_ == 1U) {
            std::memcpy(dst16, pcm.data() + offset, static_cast<std::size_t>(frames) * sizeof(int16_t));
          } else {
            for (UINT32 i = 0; i < frames; ++i) {
              const int16_t s = pcm[offset + i];
              dst16[i * 2U + 0U] = s;
              dst16[i * 2U + 1U] = s;
            }
          }
          if (FAILED(render_client_->ReleaseBuffer(frames, 0))) {
            return false;
          }
          offset += frames;
        }
        return true;
      }

      void flush_silence() noexcept override {
        std::lock_guard<std::mutex> lk(mu_);
        if (!audio_client_ || !ready_.load(std::memory_order_acquire)) return;
        (void) audio_client_->Stop();
        (void) audio_client_->Reset();
        (void) audio_client_->Start();
      }

    private:
      bool open_wasapi_locked(const VirtualMicConfig &cfg) noexcept {
        Microsoft::WRL::ComPtr<IMMDeviceEnumerator> enumerator;
        if (FAILED(CoCreateInstance(
              __uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL,
              __uuidof(IMMDeviceEnumerator), reinterpret_cast<void **>(enumerator.GetAddressOf()))) ||
            !enumerator) {
          last_error_ = "Failed to create MMDeviceEnumerator";
          return false;
        }

        Microsoft::WRL::ComPtr<IMMDeviceCollection> coll;
        if (FAILED(enumerator->EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE, &coll)) || !coll) {
          last_error_ = "Failed to enumerate active WASAPI render endpoints";
          return false;
        }

        const std::string preferred_lower = to_lower_ascii(resolve_preferred_device(cfg));
        UINT count = 0;
        (void) coll->GetCount(&count);
        Microsoft::WRL::ComPtr<IMMDevice> best_dev;
        int best_score = -1;
        std::string best_name;
        std::string best_id;

        for (UINT i = 0; i < count; ++i) {
          Microsoft::WRL::ComPtr<IMMDevice> dev;
          if (FAILED(coll->Item(i, &dev)) || !dev) continue;

          std::string friendly;
          Microsoft::WRL::ComPtr<IPropertyStore> props;
          if (SUCCEEDED(dev->OpenPropertyStore(STGM_READ, &props)) && props) {
            PROPVARIANT pv {};
            PropVariantInit(&pv);
            if (SUCCEEDED(props->GetValue(kMicPkeyDeviceFriendlyName, &pv)) &&
                pv.vt == VT_LPWSTR && pv.pwszVal != nullptr) {
              friendly = wide_to_utf8(pv.pwszVal);
            }
            PropVariantClear(&pv);
          }
          if (friendly.empty()) continue;

          const int sc = score_windows_loopback_mic_candidate(to_lower_ascii(friendly), preferred_lower);
          if (sc > best_score) {
            LPWSTR raw_id = nullptr;
            std::string dev_id;
            if (SUCCEEDED(dev->GetId(&raw_id)) && raw_id != nullptr) {
              dev_id = wide_to_utf8(raw_id);
              CoTaskMemFree(raw_id);
            }
            best_score = sc;
            best_dev = dev;
            best_name = std::move(friendly);
            best_id = std::move(dev_id);
          }
        }

        if (!best_dev) {
          last_error_ = "No virtual microphone loopback render device detected (install VB-Cable)";
          return false;
        }

        if (FAILED(best_dev->Activate(
              __uuidof(IAudioClient), CLSCTX_ALL, nullptr,
              reinterpret_cast<void **>(audio_client_.GetAddressOf()))) || !audio_client_) {
          last_error_ = "IAudioClient activation failed";
          return false;
        }

        const DWORD stream_flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        auto try_init = [&](WORD ch) -> bool {
          WAVEFORMATEX fmt {};
          fmt.wFormatTag = WAVE_FORMAT_PCM;
          fmt.nChannels = ch;
          fmt.nSamplesPerSec = 48000;
          fmt.wBitsPerSample = 16;
          fmt.nBlockAlign = static_cast<WORD>(ch * 2U);
          fmt.nAvgBytesPerSec = fmt.nSamplesPerSec * fmt.nBlockAlign;
          fmt.cbSize = 0;
          return SUCCEEDED(audio_client_->Initialize(
            AUDCLNT_SHAREMODE_SHARED, stream_flags, 400000 /*40 ms*/, 0, &fmt, nullptr
          ));
        };

        if (try_init(1)) {
          opened_channels_ = 1U;
        } else if (try_init(2)) {
          opened_channels_ = 2U;
        } else {
          last_error_ = "IAudioClient::Initialize failed for 48 kHz s16le";
          return false;
        }

        if (FAILED(audio_client_->GetBufferSize(&buffer_frames_)) || buffer_frames_ == 0U ||
            FAILED(audio_client_->GetService(
              __uuidof(IAudioRenderClient), reinterpret_cast<void **>(render_client_.GetAddressOf()))) ||
            !render_client_ ||
            FAILED(audio_client_->Start())) {
          last_error_ = "IAudioRenderClient startup failed";
          return false;
        }

        device_name_ = std::move(best_name);
        device_id_ = std::move(best_id);
        last_error_.clear();
        ready_.store(true, std::memory_order_release);
        set_active_virtual_mic_device_id(device_id_);
        return true;
      }

      void close_locked() noexcept {
        ready_.store(false, std::memory_order_release);
        if (!device_id_.empty() && active_virtual_mic_device_id() == device_id_) {
          set_active_virtual_mic_device_id({});
        }
        if (audio_client_) {
          (void) audio_client_->Stop();
        }
        render_client_.Reset();
        audio_client_.Reset();
        buffer_frames_ = 0U;
        opened_channels_ = 1U;
        device_name_.clear();
        device_id_.clear();
        if (com_initialized_) {
          if (GetCurrentThreadId() == com_init_thread_id_) {
            CoUninitialize();
          }
          com_initialized_ = false;
          com_init_thread_id_ = 0;
        }
      }

      mutable std::mutex mu_;
      std::atomic<bool> ready_ {false};
      bool com_initialized_ = false;
      DWORD com_init_thread_id_ = 0;
      Microsoft::WRL::ComPtr<IAudioClient> audio_client_;
      Microsoft::WRL::ComPtr<IAudioRenderClient> render_client_;
      UINT32 buffer_frames_ = 0U;
      WORD opened_channels_ = 1U;
      std::string device_name_;
      std::string device_id_;
      std::string last_error_;
    };
#endif  // VIBE_VIRTUAL_MIC_WASAPI

#if defined(VIBE_VIRTUAL_MIC_COREAUDIO)
    std::string cfstring_to_utf8(CFStringRef str) {
      if (str == nullptr) return {};
      const CFIndex len = CFStringGetLength(str);
      const CFIndex cap = CFStringGetMaximumSizeForEncoding(len, kCFStringEncodingUTF8) + 1;
      std::string out(static_cast<std::size_t>(cap), '\0');
      if (CFStringGetCString(str, out.data(), cap, kCFStringEncodingUTF8)) {
        out.resize(std::strlen(out.c_str()));
        return out;
      }
      return {};
    }

    int score_macos_loopback_candidate(const std::string &name_lower, const std::string &preferred_lower) {
      if (!preferred_lower.empty()) {
        return name_lower.find(preferred_lower) != std::string::npos ? 100 : -1;
      }
      if (name_lower.find("blackhole") != std::string::npos) return 90;
      if (name_lower.find("vb-cable") != std::string::npos || name_lower.find("vbcable") != std::string::npos) return 85;
      if (name_lower.find("loopback") != std::string::npos) return 80;
      if (name_lower.find("soundflower") != std::string::npos) return 75;
      return -1;
    }

    class CoreAudioVirtualMicBackend final : public IVirtualMicBackend {
    public:
      ~CoreAudioVirtualMicBackend() override { close(); }

      bool open(const VirtualMicConfig &cfg) noexcept override {
        std::lock_guard<std::mutex> lk(mu_);
        close_locked();

        AudioObjectPropertyAddress list_addr {
          kAudioHardwarePropertyDevices,
          kAudioObjectPropertyScopeGlobal,
          kAudioObjectPropertyElementMain
        };
        UInt32 data_size = 0;
        OSStatus err = AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &list_addr, 0, nullptr, &data_size);
        if (err != noErr || data_size < sizeof(AudioDeviceID)) {
          last_error_ = "CoreAudio device list query failed: " + ca::OSStatusToString(err);
          return false;
        }
        const std::size_t dev_count = data_size / sizeof(AudioDeviceID);
        std::vector<AudioDeviceID> devices(dev_count, kAudioObjectUnknown);
        err = AudioObjectGetPropertyData(kAudioObjectSystemObject, &list_addr, 0, nullptr, &data_size, devices.data());
        if (err != noErr) {
          last_error_ = "CoreAudio device enumeration failed: " + ca::OSStatusToString(err);
          return false;
        }

        const std::string preferred_lower = to_lower_ascii(resolve_preferred_device(cfg));
        AudioDeviceID best_dev = kAudioObjectUnknown;
        int best_score = -1;
        std::string best_name;
        std::string best_uid;

        for (AudioDeviceID dev : devices) {
          AudioObjectPropertyAddress out_streams_addr {
            kAudioDevicePropertyStreams,
            kAudioDevicePropertyScopeOutput,
            kAudioObjectPropertyElementMain
          };
          UInt32 stream_bytes = 0;
          if (AudioObjectGetPropertyDataSize(dev, &out_streams_addr, 0, nullptr, &stream_bytes) != noErr ||
              stream_bytes == 0U) {
            continue;
          }

          CFStringRef cf_name = nullptr;
          UInt32 name_size = sizeof(cf_name);
          AudioObjectPropertyAddress name_addr {
            kAudioObjectPropertyName,
            kAudioObjectPropertyScopeGlobal,
            kAudioObjectPropertyElementMain
          };
          if (AudioObjectGetPropertyData(dev, &name_addr, 0, nullptr, &name_size, &cf_name) != noErr ||
              cf_name == nullptr) {
            continue;
          }
          std::string name = cfstring_to_utf8(cf_name);
          CFRelease(cf_name);

          const int sc = score_macos_loopback_candidate(to_lower_ascii(name), preferred_lower);
          if (sc > best_score) {
            CFStringRef cf_uid = nullptr;
            UInt32 uid_size = sizeof(cf_uid);
            AudioObjectPropertyAddress uid_addr {
              kAudioDevicePropertyDeviceUID,
              kAudioObjectPropertyScopeGlobal,
              kAudioObjectPropertyElementMain
            };
            std::string uid;
            if (AudioObjectGetPropertyData(dev, &uid_addr, 0, nullptr, &uid_size, &cf_uid) == noErr &&
                cf_uid != nullptr) {
              uid = cfstring_to_utf8(cf_uid);
              CFRelease(cf_uid);
            }
            best_score = sc;
            best_dev = dev;
            best_name = std::move(name);
            best_uid = std::move(uid);
          }
        }

        if (best_dev == kAudioObjectUnknown) {
          last_error_ = "No virtual microphone loopback device detected (install BlackHole)";
          return false;
        }

        AudioObjectPropertyAddress rate_addr {
          kAudioDevicePropertyNominalSampleRate,
          kAudioDevicePropertyScopeOutput,
          kAudioObjectPropertyElementMain
        };
        Float64 nominal_rate = 48000.0;
        UInt32 rate_size = sizeof(nominal_rate);
        if (AudioObjectGetPropertyData(best_dev, &rate_addr, 0, nullptr, &rate_size, &nominal_rate) == noErr &&
            nominal_rate >= 8000.0 && nominal_rate <= 192000.0) {
          device_sample_rate_ = nominal_rate;
        } else {
          device_sample_rate_ = 48000.0;
        }

        {
          std::lock_guard<std::mutex> rlk(ring_mu_);
          ring_.assign(48000U, 0);
          ring_head_ = 0U;
          ring_count_ = 0U;
        }

        err = AudioDeviceCreateIOProcID(best_dev, &CoreAudioVirtualMicBackend::io_proc, this, &io_proc_id_);
        if (err != noErr || io_proc_id_ == nullptr) {
          last_error_ = "AudioDeviceCreateIOProcID failed: " + ca::OSStatusToString(err);
          close_locked();
          return false;
        }
        err = AudioDeviceStart(best_dev, io_proc_id_);
        if (err != noErr) {
          last_error_ = "AudioDeviceStart failed: " + ca::OSStatusToString(err);
          close_locked();
          return false;
        }

        device_id_num_ = best_dev;
        device_name_ = std::move(best_name);
        device_uid_ = std::move(best_uid);
        last_error_.clear();
        ready_.store(true, std::memory_order_release);
        set_active_virtual_mic_device_id(device_uid_);
        return true;
      }

      void close() noexcept override {
        std::lock_guard<std::mutex> lk(mu_);
        close_locked();
      }

      bool is_ready() const noexcept override {
        return ready_.load(std::memory_order_acquire);
      }

      VirtualMicStatus status() const noexcept override {
        std::lock_guard<std::mutex> lk(mu_);
        VirtualMicStatus s {};
        s.ready = ready_.load(std::memory_order_acquire);
        s.backend_name = "coreaudio";
        s.device_name = device_name_;
        s.device_id = device_uid_;
        s.last_error = last_error_;
        return s;
      }

      bool write_pcm_48khz_mono(std::span<const int16_t> pcm) noexcept override {
        if (!ready_.load(std::memory_order_acquire)) return false;
        if (pcm.empty()) return true;
        std::lock_guard<std::mutex> rlk(ring_mu_);
        const std::size_t cap = ring_.size();
        if (cap == 0U) return false;
        for (const int16_t s : pcm) {
          if (ring_count_ == cap) {
            ring_head_ = (ring_head_ + 1U) % cap;
            --ring_count_;
          }
          ring_[(ring_head_ + ring_count_) % cap] = s;
          ++ring_count_;
        }
        return true;
      }

      void flush_silence() noexcept override {
        std::lock_guard<std::mutex> rlk(ring_mu_);
        ring_head_ = 0U;
        ring_count_ = 0U;
      }

    private:
      static OSStatus io_proc(
        AudioObjectID,
        const AudioTimeStamp *,
        const AudioBufferList *,
        const AudioTimeStamp *,
        AudioBufferList *out_output_data,
        const AudioTimeStamp *,
        void *in_client_data
      ) {
        auto *self = static_cast<CoreAudioVirtualMicBackend *>(in_client_data);
        if (self == nullptr || out_output_data == nullptr || out_output_data->mNumberBuffers == 0U) {
          return noErr;
        }
        const UInt32 ch0 = std::max<UInt32>(1U, out_output_data->mBuffers[0].mNumberChannels);
        const UInt32 frames = out_output_data->mBuffers[0].mDataByteSize / (sizeof(float) * ch0);
        if (frames == 0U) return noErr;

        std::vector<float> mono(frames, 0.0f);
        {
          std::lock_guard<std::mutex> rlk(self->ring_mu_);
          const std::size_t cap = self->ring_.size();
          if (cap > 0U && self->ring_count_ > 0U) {
            const std::size_t to_pop = std::min<std::size_t>(frames, self->ring_count_);
            for (std::size_t i = 0; i < to_pop; ++i) {
              const int16_t s = self->ring_[(self->ring_head_ + i) % cap];
              mono[i] = static_cast<float>(s) / 32768.0f;
            }
            self->ring_head_ = (self->ring_head_ + to_pop) % cap;
            self->ring_count_ -= to_pop;
          }
        }

        for (UInt32 b = 0; b < out_output_data->mNumberBuffers; ++b) {
          AudioBuffer &buf = out_output_data->mBuffers[b];
          if (buf.mData == nullptr) continue;
          auto *dst = static_cast<float *>(buf.mData);
          const UInt32 ch = std::max<UInt32>(1U, buf.mNumberChannels);
          const UInt32 buf_frames = buf.mDataByteSize / (sizeof(float) * ch);
          const UInt32 n = std::min(frames, buf_frames);
          for (UInt32 i = 0; i < n; ++i) {
            for (UInt32 c = 0; c < ch; ++c) {
              dst[i * ch + c] = mono[i];
            }
          }
        }
        return noErr;
      }

      void close_locked() noexcept {
        ready_.store(false, std::memory_order_release);
        if (!device_uid_.empty() && active_virtual_mic_device_id() == device_uid_) {
          set_active_virtual_mic_device_id({});
        }
        if (device_id_num_ != kAudioObjectUnknown && io_proc_id_ != nullptr) {
          (void) AudioDeviceStop(device_id_num_, io_proc_id_);
          (void) AudioDeviceDestroyIOProcID(device_id_num_, io_proc_id_);
        }
        io_proc_id_ = nullptr;
        device_id_num_ = kAudioObjectUnknown;
        device_name_.clear();
        device_uid_.clear();
      }

      mutable std::mutex mu_;
      std::atomic<bool> ready_ {false};
      AudioDeviceID device_id_num_ = kAudioObjectUnknown;
      AudioDeviceIOProcID io_proc_id_ = nullptr;
      double device_sample_rate_ = 48000.0;
      std::string device_name_;
      std::string device_uid_;
      std::string last_error_;

      std::mutex ring_mu_;
      std::vector<int16_t> ring_;
      std::size_t ring_head_ = 0U;
      std::size_t ring_count_ = 0U;
    };
#endif  // VIBE_VIRTUAL_MIC_COREAUDIO

  }  // namespace

  std::shared_ptr<IVirtualMicBackend> create_platform_virtual_mic_backend() {
#if defined(VIBE_VIRTUAL_MIC_PULSE)
    return std::make_shared<PulseVirtualMicBackend>();
#elif defined(VIBE_VIRTUAL_MIC_WASAPI)
    return std::make_shared<WasapiVirtualMicBackend>();
#elif defined(VIBE_VIRTUAL_MIC_COREAUDIO)
    return std::make_shared<CoreAudioVirtualMicBackend>();
#else
    return std::make_shared<NullVirtualMicBackend>("No virtual microphone backend compiled for this platform");
#endif
  }

}  // namespace vibe::audio
