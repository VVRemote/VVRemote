/**
 * @file desktop/stage-worker/src/host_win_audio_router.h
 * @brief Windows Core Audio Process-Loopback capture (`PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE`),
 *        4-tier virtual audio sink discovery/provisioning (`Steam Streaming Speakers` / `VB-Cable`),
 *        zero-soundcard headless rescue, physical speaker mute (`IAudioEndpointVolume::SetMute`),
 *        and crash-safe recovery journal (`host_audio_recovery.txt`).
 */
#pragma once

#include "host_audio_streamer.h"

#if defined(_WIN32)
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <objbase.h>
  #include <mmdeviceapi.h>
  #include <audioclient.h>
  #include <audioclientactivationparams.h>
  #include <endpointvolume.h>
  #include <wrl/client.h>

  #include <array>
  #include <chrono>
  #include <filesystem>
  #include <fstream>
  #include <string>
  #include <thread>
  #include <unordered_map>

namespace vibe::host_daemon::win_audio {

  using Microsoft::WRL::ComPtr;

  inline constexpr GUID kVibeAudioMuteEventGuid {
    0x9d7a3c41,
    0x62b8,
    0x4f1a,
    {0x9b, 0x32, 0x71, 0xd8, 0x4e, 0x20, 0x55, 0xa9}
  };

  inline constexpr PROPERTYKEY kPkeyDeviceFriendlyName {
    {0xa45c254e, 0xdf1c, 0x4efd, {0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0}},
    14
  };

  interface DECLSPEC_UUID("f8679f50-850a-41cf-9c72-430f290290c8") IVibePolicyConfig: public IUnknown {
  public:
    virtual HRESULT STDMETHODCALLTYPE GetMixFormat(PCWSTR, WAVEFORMATEX **) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetDeviceFormat(PCWSTR, INT, WAVEFORMATEX **) = 0;
    virtual HRESULT STDMETHODCALLTYPE ResetDeviceFormat(PCWSTR) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetDeviceFormat(PCWSTR, WAVEFORMATEX *, WAVEFORMATEX *) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetProcessingPeriod(PCWSTR, INT, PINT64, PINT64) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetProcessingPeriod(PCWSTR, PINT64) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetShareMode(PCWSTR, struct DeviceShareMode *) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetShareMode(PCWSTR, struct DeviceShareMode *) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetPropertyValue(PCWSTR, const PROPERTYKEY &, PROPVARIANT *) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetPropertyValue(PCWSTR, const PROPERTYKEY &, PROPVARIANT *) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetDefaultEndpoint(PCWSTR wszDeviceId, ERole eRole) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetEndpointVisibility(PCWSTR wszDeviceId, INT bVisible) = 0;
  };
  class DECLSPEC_UUID("870af99c-171d-4f9e-af0d-e63df40c2bc9") CVibePolicyConfigClient;

  inline std::wstring to_lower_wide(std::wstring s) {
    for (auto &ch : s) {
      if (ch >= L'A' && ch <= L'Z') {
        ch = static_cast<wchar_t>(ch - L'A' + L'a');
      }
    }
    return s;
  }

  inline std::string wide_to_utf8(const std::wstring &w) {
    if (w.empty()) {
      return {};
    }
    const int n = WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), nullptr, 0, nullptr, nullptr);
    if (n <= 0) {
      return {};
    }
    std::string out(static_cast<std::size_t>(n), '\0');
    WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), out.data(), n, nullptr, nullptr);
    return out;
  }

  inline std::wstring utf8_to_wide(const std::string &s) {
    if (s.empty()) {
      return {};
    }
    const int n = MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
    if (n <= 0) {
      return {};
    }
    std::wstring out(static_cast<std::size_t>(n), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), out.data(), n);
    return out;
  }

  inline bool is_virtual_sink_name(const std::wstring &friendly_name, bool *out_is_steam = nullptr) {
    const std::wstring low = to_lower_wide(friendly_name);
    const bool steam = low.find(L"steam streaming speakers") != std::wstring::npos;
    if (out_is_steam != nullptr) {
      *out_is_steam = steam;
    }
    return steam ||
           low.find(L"vb-audio") != std::wstring::npos ||
           low.find(L"cable input") != std::wstring::npos ||
           low.find(L"virtual audio") != std::wstring::npos ||
           low.find(L"vvremote") != std::wstring::npos;
  }

  inline std::wstring endpoint_text(IMMDevice *dev, const PROPERTYKEY &property) {
    if (dev == nullptr) {
      return {};
    }
    ComPtr<IPropertyStore> props;
    if (FAILED(dev->OpenPropertyStore(STGM_READ, &props)) || !props) {
      return {};
    }
    PROPVARIANT pv {};
    PropVariantInit(&pv);
    std::wstring name;
    if (SUCCEEDED(props->GetValue(property, &pv)) && pv.vt == VT_LPWSTR && pv.pwszVal != nullptr) {
      name = pv.pwszVal;
    }
    PropVariantClear(&pv);
    return name;
  }

  inline std::wstring read_endpoint_friendly_name(IMMDevice *dev) {
    return endpoint_text(dev, kPkeyDeviceFriendlyName);
  }

  // A user-renamable endpoint label alone must never authorize voice output.
  inline bool is_microphone_cable(IMMDevice *dev) {
    constexpr PROPERTYKEY interface_name {
      {0x026e516e, 0xb814, 0x414b, {0x83, 0xcd, 0x85, 0x6d, 0x6f, 0xef, 0x48, 0x22}},
      2
    };
    return to_lower_wide(endpoint_text(dev, interface_name)) == L"vb-audio virtual cable";
  }

  inline std::wstring read_endpoint_id(IMMDevice *dev) {
    if (dev == nullptr) {
      return {};
    }
    LPWSTR raw_id = nullptr;
    if (FAILED(dev->GetId(&raw_id)) || raw_id == nullptr) {
      return {};
    }
    std::wstring id(raw_id);
    CoTaskMemFree(raw_id);
    return id;
  }

  class ProcessLoopbackActivateHandler final: public IActivateAudioInterfaceCompletionHandler, public IAgileObject {
  public:
    ProcessLoopbackActivateHandler():
        done_event_(CreateEventW(nullptr, TRUE, FALSE, nullptr)) {}

    ~ProcessLoopbackActivateHandler() {
      if (done_event_ != nullptr) {
        CloseHandle(done_event_);
      }
    }

    ULONG STDMETHODCALLTYPE AddRef() override {
      return static_cast<ULONG>(InterlockedIncrement(&refs_));
    }

    ULONG STDMETHODCALLTYPE Release() override {
      const ULONG next = static_cast<ULONG>(InterlockedDecrement(&refs_));
      if (next == 0U) {
        delete this;
      }
      return next;
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void **ppv) override {
      if (ppv == nullptr) {
        return E_POINTER;
      }
      if (riid == __uuidof(IUnknown) || riid == __uuidof(IActivateAudioInterfaceCompletionHandler)) {
        *ppv = static_cast<IActivateAudioInterfaceCompletionHandler *>(this);
        AddRef();
        return S_OK;
      }
      if (riid == __uuidof(IAgileObject)) {
        *ppv = static_cast<IAgileObject *>(this);
        AddRef();
        return S_OK;
      }
      *ppv = nullptr;
      return E_NOINTERFACE;
    }

    HRESULT STDMETHODCALLTYPE ActivateCompleted(IActivateAudioInterfaceAsyncOperation *op) override {
      if (op != nullptr) {
        HRESULT act_hr = E_FAIL;
        ComPtr<IUnknown> unk;
        if (SUCCEEDED(op->GetActivateResult(&act_hr, &unk)) && SUCCEEDED(act_hr) && unk) {
          activate_hr_ = unk.As(&client_);
        } else {
          activate_hr_ = FAILED(act_hr) ? act_hr : E_FAIL;
        }
      }
      if (done_event_ != nullptr) {
        SetEvent(done_event_);
      }
      return S_OK;
    }

    ComPtr<IAudioClient> wait_client(DWORD timeout_ms) {
      if (done_event_ != nullptr && WaitForSingleObject(done_event_, timeout_ms) == WAIT_OBJECT_0 &&
          SUCCEEDED(activate_hr_)) {
        return client_;
      }
      return nullptr;
    }

  private:
    LONG refs_ = 1;
    HANDLE done_event_ = nullptr;
    HRESULT activate_hr_ = E_FAIL;
    ComPtr<IAudioClient> client_;
  };

  struct WasapiCaptureStream {
    ComPtr<IAudioClient> client;
    ComPtr<IAudioCaptureClient> capture;
    HANDLE sample_event = nullptr;
    bool is_process_loopback = false;
    std::wstring bound_endpoint_id;

    ~WasapiCaptureStream() {
      close();
    }

    void close() noexcept {
      if (client) {
        (void) client->Stop();
      }
      capture.Reset();
      client.Reset();
      if (sample_event != nullptr) {
        CloseHandle(sample_event);
        sample_event = nullptr;
      }
      is_process_loopback = false;
      bound_endpoint_id.clear();
    }

    bool init_format_and_start(IAudioClient *ac) {
      WAVEFORMATEX fmt {};
      fmt.wFormatTag = WAVE_FORMAT_IEEE_FLOAT;
      fmt.nChannels = 2;
      fmt.nSamplesPerSec = 48000;
      fmt.wBitsPerSample = 32;
      fmt.nBlockAlign = static_cast<WORD>(fmt.nChannels * (fmt.wBitsPerSample / 8));
      fmt.nAvgBytesPerSec = fmt.nSamplesPerSec * fmt.nBlockAlign;
      fmt.cbSize = 0;

      sample_event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
      const DWORD base_flags = AUDCLNT_STREAMFLAGS_LOOPBACK |
                               AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM |
                               AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
      HRESULT hr = E_FAIL;
      if (sample_event != nullptr) {
        hr = ac->Initialize(AUDCLNT_SHAREMODE_SHARED, base_flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 200000, 0, &fmt, nullptr);
        if (SUCCEEDED(hr) && FAILED(ac->SetEventHandle(sample_event))) {
          hr = E_FAIL;
        }
        if (FAILED(hr)) {
          CloseHandle(sample_event);
          sample_event = nullptr;
        }
      }
      if (FAILED(hr) && FAILED(ac->Initialize(AUDCLNT_SHAREMODE_SHARED, base_flags, 200000, 0, &fmt, nullptr))) {
        return false;
      }
      if (FAILED(ac->GetService(__uuidof(IAudioCaptureClient), reinterpret_cast<void **>(capture.GetAddressOf())))) {
        return false;
      }
      return SUCCEEDED(ac->Start());
    }

    bool open_process_loopback() {
      close();
      using FnActivateAsync = HRESULT(STDAPICALLTYPE *)(
        LPCWSTR,
        REFIID,
        PROPVARIANT *,
        IActivateAudioInterfaceCompletionHandler *,
        IActivateAudioInterfaceAsyncOperation **
      );
      static FnActivateAsync fn_activate = []() -> FnActivateAsync {
        HMODULE mod = LoadLibraryExW(L"mmdevapi.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        return mod != nullptr ? reinterpret_cast<FnActivateAsync>(GetProcAddress(mod, "ActivateAudioInterfaceAsync")) : nullptr;
      }();
      if (fn_activate == nullptr) {
        return false;
      }

      AUDIOCLIENT_ACTIVATION_PARAMS params {};
      params.ActivationType = AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK;
      params.ProcessLoopbackParams.TargetProcessId = GetCurrentProcessId();
      params.ProcessLoopbackParams.ProcessLoopbackMode = PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE;

      PROPVARIANT pv {};
      PropVariantInit(&pv);
      pv.vt = VT_BLOB;
      pv.blob.cbSize = sizeof(params);
      pv.blob.pBlobData = reinterpret_cast<BYTE *>(&params);

      auto *handler = new ProcessLoopbackActivateHandler();
      ComPtr<IActivateAudioInterfaceAsyncOperation> async_op;
      const HRESULT hr = fn_activate(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        __uuidof(IAudioClient),
        &pv,
        handler,
        &async_op
      );
      ComPtr<IAudioClient> activated;
      if (SUCCEEDED(hr)) {
        activated = handler->wait_client(1500);
      }
      handler->Release();
      if (!activated) {
        return false;
      }
      client = std::move(activated);
      if (!init_format_and_start(client.Get())) {
        close();
        return false;
      }
      is_process_loopback = true;
      return true;
    }

    bool open_endpoint_loopback(IMMDeviceEnumerator *enumerator, const std::wstring &preferred_id) {
      close();
      if (enumerator == nullptr) {
        return false;
      }
      ComPtr<IMMDevice> dev;
      if (!preferred_id.empty()) {
        (void) enumerator->GetDevice(preferred_id.c_str(), &dev);
      }
      if (!dev && FAILED(enumerator->GetDefaultAudioEndpoint(eRender, eConsole, &dev))) {
        return false;
      }
      if (!dev || is_microphone_cable(dev.Get())) {
        return false;
      }
      bound_endpoint_id = read_endpoint_id(dev.Get());
      if (FAILED(dev->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, reinterpret_cast<void **>(client.GetAddressOf())))) {
        close();
        return false;
      }
      if (!init_format_and_start(client.Get())) {
        close();
        return false;
      }
      is_process_loopback = false;
      return true;
    }
  };

  class WinHostAudioRouter {
  public:
    explicit WinHostAudioRouter(std::filesystem::path config_dir):
        journal_path_(std::move(config_dir) / "host_audio_recovery.txt") {
      (void) CoCreateInstance(
        __uuidof(MMDeviceEnumerator),
        nullptr,
        CLSCTX_ALL,
        __uuidof(IMMDeviceEnumerator),
        reinterpret_cast<void **>(enumerator_.GetAddressOf())
      );
      (void) CoCreateInstance(
        __uuidof(CVibePolicyConfigClient),
        nullptr,
        CLSCTX_ALL,
        __uuidof(IVibePolicyConfig),
        reinterpret_cast<void **>(policy_.GetAddressOf())
      );
      recover_from_journal_if_present();
    }

    ~WinHostAudioRouter() {
      restore_all(true);
    }

    std::wstring active_virtual_sink_id() const {
      return active_virtual_sink_id_;
    }

    std::wstring desired_fallback_capture_endpoint_id() const {
      if (!active_virtual_sink_id_.empty()) {
        return active_virtual_sink_id_;
      }
      if (!enumerator_) {
        return {};
      }
      ComPtr<IMMDevice> dev;
      if (SUCCEEDED(enumerator_->GetDefaultAudioEndpoint(eRender, eConsole, &dev)) && dev) {
        return read_endpoint_id(dev.Get());
      }
      return {};
    }

    void apply_target(HostAudioRoutingTarget target) {
      const auto now = std::chrono::steady_clock::now();
      if (target == HostAudioRoutingTarget::StandbyRestore ||
          target == HostAudioRoutingTarget::ActiveHostOnly) {
        if (mute_or_redirect_active_) {
          begin_restore();
        }
        tick_pending_role_restore(now);
        return;
      }
      if (target == HostAudioRoutingTarget::ActiveBoth) {
        if (mute_or_redirect_active_) {
          begin_restore();
        }
        tick_pending_role_restore(now);
        std::size_t phys_count = 0U;
        (void) count_active_endpoints(&phys_count);
        if (phys_count == 0U) {
          (void) ensure_virtual_sink_for_headless();
        }
        return;
      }
      pending_role_restore_ = false;
      if (!mute_or_redirect_active_ || now - last_enforce_ >= std::chrono::milliseconds(450)) {
        enforce_controller_only_silence();
        last_enforce_ = now;
      }
    }

    void restore_all(bool immediate) {
      begin_restore();
      if (immediate) {
        complete_role_restore_attempt(true);
      } else {
        tick_pending_role_restore(std::chrono::steady_clock::now());
      }
    }

  private:
    struct SavedRole {
      std::wstring id;
      std::wstring friendly;
    };

    std::size_t count_active_endpoints(std::size_t *out_physical_count) const {
      if (out_physical_count != nullptr) {
        *out_physical_count = 0U;
      }
      if (!enumerator_) {
        return 0U;
      }
      ComPtr<IMMDeviceCollection> coll;
      if (FAILED(enumerator_->EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE, &coll)) || !coll) {
        return 0U;
      }
      UINT count = 0;
      if (FAILED(coll->GetCount(&count))) {
        return 0U;
      }
      std::size_t phys = 0U;
      for (UINT i = 0; i < count; ++i) {
        ComPtr<IMMDevice> dev;
        if (SUCCEEDED(coll->Item(i, &dev)) && dev && !is_microphone_cable(dev.Get()) &&
            !is_virtual_sink_name(read_endpoint_friendly_name(dev.Get()))) {
          ++phys;
        }
      }
      if (out_physical_count != nullptr) {
        *out_physical_count = phys;
      }
      return static_cast<std::size_t>(count);
    }

    bool find_virtual_sink(
      DWORD state_mask,
      std::wstring &out_id,
      bool &out_is_steam,
      DWORD &out_state,
      std::wstring *out_friendly = nullptr
    ) const {
      out_id.clear();
      out_is_steam = false;
      out_state = 0;
      if (out_friendly != nullptr) {
        out_friendly->clear();
      }
      if (!enumerator_) {
        return false;
      }
      ComPtr<IMMDeviceCollection> coll;
      if (FAILED(enumerator_->EnumAudioEndpoints(eRender, state_mask, &coll)) || !coll) {
        return false;
      }
      UINT count = 0;
      if (FAILED(coll->GetCount(&count))) {
        return false;
      }
      std::wstring fallback_id;
      std::wstring fallback_name;
      DWORD fallback_state = 0;
      for (UINT i = 0; i < count; ++i) {
        ComPtr<IMMDevice> dev;
        if (FAILED(coll->Item(i, &dev)) || !dev) {
          continue;
        }
        bool is_steam = false;
        const std::wstring fname = read_endpoint_friendly_name(dev.Get());
        if (!is_virtual_sink_name(fname, &is_steam) || is_microphone_cable(dev.Get())) {
          continue;
        }
        DWORD st = 0;
        (void) dev->GetState(&st);
        const std::wstring id = read_endpoint_id(dev.Get());
        if (id.empty()) {
          continue;
        }
        if (is_steam) {
          out_id = id;
          out_is_steam = true;
          out_state = st;
          if (out_friendly != nullptr) {
            *out_friendly = fname;
          }
          return true;
        }
        if (fallback_id.empty()) {
          fallback_id = id;
          fallback_name = fname;
          fallback_state = st;
        }
      }
      if (!fallback_id.empty()) {
        out_id = fallback_id;
        out_state = fallback_state;
        if (out_friendly != nullptr) {
          *out_friendly = fallback_name;
        }
        return true;
      }
      return false;
    }

    bool ensure_virtual_sink_for_headless() {
      std::wstring vs_id;
      bool is_steam = false;
      DWORD st = 0;
      const DWORD mask = DEVICE_STATE_ACTIVE | DEVICE_STATE_NOTPRESENT | DEVICE_STATE_DISABLED;
      if (!find_virtual_sink(mask, vs_id, is_steam, st)) {
        return false;
      }
      if (st != DEVICE_STATE_ACTIVE && policy_) {
        (void) policy_->SetEndpointVisibility(vs_id.c_str(), TRUE);
      }
      if (policy_) {
        for (ERole role : {eConsole, eMultimedia, eCommunications}) {
          ComPtr<IMMDevice> cur;
          if (FAILED(enumerator_->GetDefaultAudioEndpoint(eRender, role, &cur)) || !cur) {
            (void) policy_->SetDefaultEndpoint(vs_id.c_str(), role);
          }
        }
      }
      active_virtual_sink_id_ = vs_id;
      return true;
    }

    void snapshot_original_roles_once() {
      if (roles_snapshotted_ || !enumerator_) {
        return;
      }
      const ERole roles[3] = {eConsole, eMultimedia, eCommunications};
      for (int i = 0; i < 3; ++i) {
        ComPtr<IMMDevice> dev;
        if (SUCCEEDED(enumerator_->GetDefaultAudioEndpoint(eRender, roles[i], &dev)) && dev) {
          const std::wstring fname = read_endpoint_friendly_name(dev.Get());
          if (!is_microphone_cable(dev.Get())) {
            saved_roles_[i].id = read_endpoint_id(dev.Get());
            saved_roles_[i].friendly = fname;
          }
        }
      }
      roles_snapshotted_ = true;
    }

    void enforce_controller_only_silence() {
      if (!enumerator_) {
        return;
      }
      snapshot_original_roles_once();
      std::size_t phys_count = 0U;
      (void) count_active_endpoints(&phys_count);

      std::wstring vs_id;
      bool is_steam = false;
      DWORD st = 0;
      const DWORD mask = DEVICE_STATE_ACTIVE | DEVICE_STATE_NOTPRESENT | DEVICE_STATE_DISABLED;
      const bool have_vs = find_virtual_sink(mask, vs_id, is_steam, st);

      bool journal_dirty = false;
      if (have_vs && policy_) {
        if (st != DEVICE_STATE_ACTIVE && SUCCEEDED(policy_->SetEndpointVisibility(vs_id.c_str(), TRUE)) &&
            is_steam && unhidden_steam_id_.empty()) {
          unhidden_steam_id_ = vs_id;
          journal_dirty = true;
        }
        for (ERole role : {eConsole, eMultimedia, eCommunications}) {
          ComPtr<IMMDevice> cur;
          const std::wstring cur_id = (SUCCEEDED(enumerator_->GetDefaultAudioEndpoint(eRender, role, &cur)) && cur) ? read_endpoint_id(cur.Get()) : std::wstring {};
          if (cur && is_microphone_cable(cur.Get())) {
            continue;
          }
          if (cur_id != vs_id && SUCCEEDED(policy_->SetDefaultEndpoint(vs_id.c_str(), role))) {
            redirected_roles_ = true;
            journal_dirty = true;
          }
        }
        active_virtual_sink_id_ = vs_id;
      }

      ComPtr<IMMDeviceCollection> coll;
      if (SUCCEEDED(enumerator_->EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE, &coll)) && coll) {
        UINT count = 0;
        (void) coll->GetCount(&count);
        for (UINT i = 0; i < count; ++i) {
          ComPtr<IMMDevice> dev;
          if (FAILED(coll->Item(i, &dev)) || !dev) {
            continue;
          }
          if (is_microphone_cable(dev.Get()) || is_virtual_sink_name(read_endpoint_friendly_name(dev.Get()))) {
            continue;
          }
          const std::wstring id = read_endpoint_id(dev.Get());
          if (id.empty()) {
            continue;
          }

          ComPtr<IAudioEndpointVolume> vol;
          if (FAILED(dev->Activate(__uuidof(IAudioEndpointVolume), CLSCTX_ALL, nullptr, reinterpret_cast<void **>(vol.GetAddressOf()))) || !vol) {
            continue;
          }
          BOOL currently_muted = FALSE;
          if (FAILED(vol->GetMute(&currently_muted))) {
            continue;
          }

          auto it = muted_by_us_.find(id);
          if (it == muted_by_us_.end()) {
            if (!currently_muted && SUCCEEDED(vol->SetMute(TRUE, &kVibeAudioMuteEventGuid))) {
              muted_by_us_.emplace(id, true);
              journal_dirty = true;
            }
          } else if (!currently_muted) {
            (void) vol->SetMute(TRUE, &kVibeAudioMuteEventGuid);
          }
        }
      }

      mute_or_redirect_active_ = true;
      if (journal_dirty) {
        write_journal();
      }
    }

    void unmute_tracked_endpoints() {
      if (!enumerator_) {
        return;
      }
      for (auto it = muted_by_us_.begin(); it != muted_by_us_.end();) {
        ComPtr<IMMDevice> dev;
        if (SUCCEEDED(enumerator_->GetDevice(it->first.c_str(), &dev)) && dev) {
          ComPtr<IAudioEndpointVolume> vol;
          if (SUCCEEDED(dev->Activate(__uuidof(IAudioEndpointVolume), CLSCTX_ALL, nullptr, reinterpret_cast<void **>(vol.GetAddressOf()))) && vol &&
              SUCCEEDED(vol->SetMute(FALSE, &kVibeAudioMuteEventGuid))) {
            it = muted_by_us_.erase(it);
            continue;
          }
        }
        ++it;
      }
    }

    std::wstring resolve_active_restore_endpoint(const SavedRole &saved) const {
      if (!enumerator_) {
        return {};
      }
      if (!saved.id.empty()) {
        ComPtr<IMMDevice> dev;
        DWORD st = 0;
        if (SUCCEEDED(enumerator_->GetDevice(saved.id.c_str(), &dev)) && dev &&
            SUCCEEDED(dev->GetState(&st)) && st == DEVICE_STATE_ACTIVE) {
          return saved.id;
        }
      }
      if (!saved.friendly.empty()) {
        ComPtr<IMMDeviceCollection> coll;
        if (SUCCEEDED(enumerator_->EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE, &coll)) && coll) {
          UINT count = 0;
          (void) coll->GetCount(&count);
          for (UINT i = 0; i < count; ++i) {
            ComPtr<IMMDevice> dev;
            if (SUCCEEDED(coll->Item(i, &dev)) && dev &&
                read_endpoint_friendly_name(dev.Get()) == saved.friendly) {
              return read_endpoint_id(dev.Get());
            }
          }
        }
      }
      return {};
    }

    void begin_restore() {
      unmute_tracked_endpoints();
      mute_or_redirect_active_ = false;
      active_virtual_sink_id_.clear();
      if (redirected_roles_ || !unhidden_steam_id_.empty() || !muted_by_us_.empty()) {
        pending_role_restore_ = true;
        restore_deadline_ = std::chrono::steady_clock::now() + std::chrono::seconds(8);
        complete_role_restore_attempt(false);
      } else {
        roles_snapshotted_ = false;
        remove_journal();
      }
    }

    void tick_pending_role_restore(std::chrono::steady_clock::time_point now) {
      if (!pending_role_restore_ || now - last_restore_try_ < std::chrono::milliseconds(400)) {
        return;
      }
      last_restore_try_ = now;
      complete_role_restore_attempt(now >= restore_deadline_);
    }

    void complete_role_restore_attempt(bool force_finalize) {
      if (!pending_role_restore_) {
        return;
      }
      unmute_tracked_endpoints();
      bool all_restored = muted_by_us_.empty() && (!redirected_roles_ || policy_);
      if (redirected_roles_ && policy_) {
        const ERole roles[3] = {eConsole, eMultimedia, eCommunications};
        for (int i = 0; i < 3; ++i) {
          if (saved_roles_[i].id.empty() && saved_roles_[i].friendly.empty()) {
            continue;
          }
          const std::wstring target_id = resolve_active_restore_endpoint(saved_roles_[i]);
          if (!target_id.empty() && SUCCEEDED(policy_->SetDefaultEndpoint(target_id.c_str(), roles[i]))) {
            saved_roles_[i] = {};
          } else {
            all_restored = false;
          }
        }
      }
      if (!all_restored && force_finalize) {
        // A monitor may still be reconnecting its HDMI endpoints. Preserve
        // unresolved entries for the next owner instead of losing the journal.
        write_journal();
        pending_role_restore_ = false;
      }
      if (all_restored) {
        std::size_t phys_count = 0U;
        (void) count_active_endpoints(&phys_count);
        if (!unhidden_steam_id_.empty() && policy_ && phys_count > 0U) {
          (void) policy_->SetEndpointVisibility(unhidden_steam_id_.c_str(), FALSE);
        }
        unhidden_steam_id_.clear();
        redirected_roles_ = false;
        roles_snapshotted_ = false;
        pending_role_restore_ = false;
        for (auto &r : saved_roles_) {
          r = {};
        }
        remove_journal();
      }
    }

    void write_journal() const {
      std::error_code ec;
      if (journal_path_.has_parent_path()) {
        std::filesystem::create_directories(journal_path_.parent_path(), ec);
      }
      const auto tmp = journal_path_.wstring() + L".tmp";
      std::ofstream out(std::filesystem::path(tmp), std::ios::binary | std::ios::trunc);
      if (!out.is_open()) {
        return;
      }
      if (!unhidden_steam_id_.empty()) {
        out << "UNHIDDEN_STEAM=" << wide_to_utf8(unhidden_steam_id_) << "\n";
      }
      for (int i = 0; i < 3; ++i) {
        if (!saved_roles_[i].id.empty() || !saved_roles_[i].friendly.empty()) {
          out << "ROLE" << i << "=" << wide_to_utf8(saved_roles_[i].id)
              << "\t" << wide_to_utf8(saved_roles_[i].friendly) << "\n";
        }
      }
      for (const auto &[id, _] : muted_by_us_) {
        out << "MUTED=" << wide_to_utf8(id) << "\n";
      }
      out.close();
      std::filesystem::rename(std::filesystem::path(tmp), journal_path_, ec);
    }

    void remove_journal() const {
      std::error_code ec;
      std::filesystem::remove(journal_path_, ec);
    }

    void recover_from_journal_if_present() {
      std::error_code ec;
      if (!std::filesystem::is_regular_file(journal_path_, ec)) {
        return;
      }
      std::ifstream in(journal_path_, std::ios::binary);
      if (!in.is_open()) {
        return;
      }
      std::string line;
      while (std::getline(in, line)) {
        if (!line.empty() && line.back() == '\r') {
          line.pop_back();
        }
        if (line.rfind("UNHIDDEN_STEAM=", 0) == 0) {
          unhidden_steam_id_ = utf8_to_wide(line.substr(15));
        } else if (line.rfind("MUTED=", 0) == 0) {
          muted_by_us_.emplace(utf8_to_wide(line.substr(6)), true);
        } else if (line.rfind("ROLE", 0) == 0 && line.size() > 6 && line[5] == '=') {
          const int idx = line[4] - '0';
          if (idx >= 0 && idx < 3) {
            const std::string rest = line.substr(6);
            const auto tab = rest.find('\t');
            saved_roles_[idx].id = utf8_to_wide(tab == std::string::npos ? rest : rest.substr(0, tab));
            if (tab != std::string::npos) {
              saved_roles_[idx].friendly = utf8_to_wide(rest.substr(tab + 1));
            }
            redirected_roles_ = true;
          }
        }
      }
      in.close();
      restore_all(true);
    }

    std::filesystem::path journal_path_;
    ComPtr<IMMDeviceEnumerator> enumerator_;
    ComPtr<IVibePolicyConfig> policy_;
    bool mute_or_redirect_active_ = false;
    bool roles_snapshotted_ = false;
    bool redirected_roles_ = false;
    bool pending_role_restore_ = false;
    std::wstring unhidden_steam_id_;
    std::wstring active_virtual_sink_id_;
    std::array<SavedRole, 3> saved_roles_ {};
    std::unordered_map<std::wstring, bool> muted_by_us_;
    std::chrono::steady_clock::time_point last_enforce_ {};
    std::chrono::steady_clock::time_point last_restore_try_ {};
    std::chrono::steady_clock::time_point restore_deadline_ {};
  };

  inline void probe_audio_environment(
    uint32_t &out_physical_count,
    bool &out_virtual_installed,
    std::string &out_virtual_name
  ) noexcept {
    out_physical_count = 0U;
    out_virtual_installed = false;
    out_virtual_name.clear();
    const HRESULT hr_co = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    const bool need_uninit = (hr_co == S_OK || hr_co == S_FALSE);
    {
      ComPtr<IMMDeviceEnumerator> enumerator;
      if (SUCCEEDED(CoCreateInstance(
            __uuidof(MMDeviceEnumerator),
            nullptr,
            CLSCTX_ALL,
            __uuidof(IMMDeviceEnumerator),
            reinterpret_cast<void **>(enumerator.GetAddressOf())
          )) &&
          enumerator) {
        ComPtr<IMMDeviceCollection> active_coll;
        if (SUCCEEDED(enumerator->EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE, &active_coll)) && active_coll) {
          UINT n = 0;
          if (SUCCEEDED(active_coll->GetCount(&n))) {
            for (UINT i = 0; i < n; ++i) {
              ComPtr<IMMDevice> dev;
              if (SUCCEEDED(active_coll->Item(i, &dev)) && dev &&
                  !is_virtual_sink_name(read_endpoint_friendly_name(dev.Get()))) {
                ++out_physical_count;
              }
            }
          }
        }
        ComPtr<IMMDeviceCollection> all_coll;
        const DWORD mask = DEVICE_STATE_ACTIVE | DEVICE_STATE_NOTPRESENT | DEVICE_STATE_DISABLED;
        if (SUCCEEDED(enumerator->EnumAudioEndpoints(eRender, mask, &all_coll)) && all_coll) {
          UINT n = 0;
          if (SUCCEEDED(all_coll->GetCount(&n))) {
            std::wstring fallback_name;
            for (UINT i = 0; i < n; ++i) {
              ComPtr<IMMDevice> dev;
              if (FAILED(all_coll->Item(i, &dev)) || !dev) {
                continue;
              }
              bool is_steam = false;
              const std::wstring fname = read_endpoint_friendly_name(dev.Get());
              if (!is_virtual_sink_name(fname, &is_steam) || is_microphone_cable(dev.Get())) {
                continue;
              }
              out_virtual_installed = true;
              if (is_steam) {
                out_virtual_name = wide_to_utf8(fname);
                break;
              }
              if (fallback_name.empty()) {
                fallback_name = fname;
              }
            }
            if (out_virtual_installed && out_virtual_name.empty()) {
              out_virtual_name = wide_to_utf8(fallback_name);
            }
          }
        }
      }
    }
    if (need_uninit) {
      CoUninitialize();
    }
  }

}  // namespace vibe::host_daemon::win_audio
#endif  // defined(_WIN32)
