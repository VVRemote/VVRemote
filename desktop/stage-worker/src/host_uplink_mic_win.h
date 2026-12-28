#pragma once

#include "host_win_audio_router.h"

namespace vibe::host_daemon {
  class PlatformMicEndpoint final: public VirtualMicEndpoint {
    template<class T>
    using Ptr = win_audio::ComPtr<T>;
    HRESULT apartment_ = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    Ptr<IMMDeviceEnumerator> enumerator_;
    Ptr<IMMDevice> input_, output_;
    Ptr<IAudioClient> client_;
    Ptr<IAudioRenderClient> render_;
    UINT32 frames_ = 0;
    bool started_ = false;

    // Match the driver-reported interface as well as the exact paired
    // endpoint role. Reject duplicates instead of guessing a device.
    Ptr<IMMDevice> find(EDataFlow flow) {
      Ptr<IMMDeviceCollection> devices;
      UINT count = 0;
      if (FAILED(enumerator_->EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE, &devices)) ||
          !devices || FAILED(devices->GetCount(&count))) {
        return {};
      }
      Ptr<IMMDevice> match;
      for (UINT index = 0; index < count; ++index) {
        Ptr<IMMDevice> dev;
        if (FAILED(devices->Item(index, &dev)) || !win_audio::is_microphone_cable(dev.Get())) {
          continue;
        }
        const auto name = win_audio::to_lower_wide(win_audio::read_endpoint_friendly_name(dev.Get()));
        if (flow == eRender ? name != L"cable input (vb-audio virtual cable)" : name != L"cable output (vb-audio virtual cable)") {
          continue;
        }
        if (match) {
          return {};
        }
        match = dev;
      }
      return match;
    }

    bool separate_from_desktop() const {
      const auto id = win_audio::read_endpoint_id(input_.Get());
      if (id.empty()) {
        return false;
      }
      for (auto role : {eConsole, eMultimedia, eCommunications}) {
        Ptr<IMMDevice> selected;
        if (SUCCEEDED(enumerator_->GetDefaultAudioEndpoint(eRender, role, &selected)) &&
            win_audio::read_endpoint_id(selected.Get()) == id) {
          return false;
        }
      }
      return true;
    }

  public:
    ~PlatformMicEndpoint() override {
      if (started_) {
        client_->Stop();
        client_->Reset();
      }
      render_.Reset();
      client_.Reset();
      output_.Reset();
      input_.Reset();
      enumerator_.Reset();
      if (SUCCEEDED(apartment_)) {
        CoUninitialize();
      }
    }

    bool open() override {
      if (FAILED(apartment_) && apartment_ != RPC_E_CHANGED_MODE) {
        return false;
      }
      if (FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, IID_PPV_ARGS(&enumerator_)))) {
        return false;
      }
      input_ = find(eRender);
      output_ = find(eCapture);
      if (!input_ || !output_ || !separate_from_desktop()) {
        return false;
      }
      if (FAILED(input_->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, reinterpret_cast<void **>(client_.GetAddressOf())))) {
        return false;
      }
      WAVEFORMATEX format {WAVE_FORMAT_PCM, 2, 48000, 192000, 4, 16, 0};
      // IMMDevice::Activate binds the WASAPI client to this one endpoint.
      // A device invalidation never follows Windows' default speaker.
      constexpr DWORD flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM |
                              AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY | AUDCLNT_STREAMFLAGS_NOPERSIST;
      return SUCCEEDED(client_->Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 300000, 0, &format, nullptr)) && SUCCEEDED(client_->GetBufferSize(&frames_)) && frames_ > 0 && SUCCEEDED(client_->GetService(IID_PPV_ARGS(&render_)));
    }

    int writable() override {
      UINT32 pending = 0;
      DWORD state = 0;
      if (FAILED(client_->GetCurrentPadding(&pending)) || pending > frames_ ||
          FAILED(output_->GetState(&state)) || state != DEVICE_STATE_ACTIVE) {
        return -1;
      }
      return static_cast<int>(frames_ - pending);
    }

    bool write(std::span<const int16_t> pcm) override {
      BYTE *buffer = nullptr;
      const auto size = static_cast<UINT32>(pcm.size());
      if (FAILED(render_->GetBuffer(size, &buffer))) {
        return false;
      }
      auto *stereo = reinterpret_cast<int16_t *>(buffer);
      for (auto value : pcm) {
        *stereo++ = value;
        *stereo++ = value;
      }
      if (FAILED(render_->ReleaseBuffer(size, 0))) {
        return false;
      }
      if (!started_) {
        started_ = SUCCEEDED(client_->Start());
      }
      return started_;
    }
  };
}  // namespace vibe::host_daemon
