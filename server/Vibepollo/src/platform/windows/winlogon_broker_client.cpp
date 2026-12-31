/**
 * @file src/platform/windows/winlogon_broker_client.cpp
 * @brief Session-scoped Dual-Pipe (`input_v3_s<sid>` & `vram_v3_s<sid>`) `WinlogonBrokerClient` (< 610 lines):
 *        - Consumes one-time inherited anonymous-pipe `64-bit auth_secret` (`SecureZeroMemory`-scrubbed)!
 *        - Session-scoped `Winlogon / SAD` authorization: refuses secure-desktop injection unless
 *          `is_winlogon_desktop_input_authorized()` (the active stream input grant) is true!
 *        - Two-phase `Winlogon -> winsta0\Default` pending-release commit + surrogate/BMP boundary alignment!
 */
#include "winlogon_broker_client.h"

#ifdef _WIN32

  #include <algorithm>
  #include <array>
  #include <cwchar>

  #include "win32_desktop_uipi.h"

namespace platf::winlogon_broker {

  namespace {

    DWORD cached_process_pid() noexcept {
      static const DWORD s_pid = GetCurrentProcessId();
      return s_pid;
    }

    DWORD cached_process_session_id() noexcept {
      static const DWORD s_sid = []() noexcept {
        DWORD sid = 0;
        ProcessIdToSessionId(GetCurrentProcessId(), &sid);
        return sid;
      }();
      return s_sid;
    }

  }  // namespace

  WinlogonBrokerClient &WinlogonBrokerClient::instance() noexcept {
    static WinlogonBrokerClient inst;
    return inst;
  }

  WinlogonBrokerClient::~WinlogonBrokerClient() {
    disconnect();
    uint64_t zero = 0ULL;
    auth_secret_.store(zero, std::memory_order_release);
    if (active_host_event_) {
      CloseHandle(active_host_event_);
      active_host_event_ = nullptr;
    }
  }

  void WinlogonBrokerClient::register_active_unprivileged_host() noexcept {
    (void) consume_inherited_auth_secret_pipe();

    const DWORD sid = cached_process_session_id();
    if (!active_host_event_) {
      wchar_t global_ev[96] {};
      format_global_active_host_event_name(sid, global_ev);
      active_host_event_ = CreateEventW(nullptr, TRUE, TRUE, global_ev);
      if (!active_host_event_) {
        wchar_t local_ev[96] {};
        format_local_active_host_event_name(sid, local_ev);
        active_host_event_ = CreateEventW(nullptr, TRUE, TRUE, local_ev);
      } else {
        SetEvent(active_host_event_);
      }
    }
    portable_no_service_until_tick_.store(0, std::memory_order_release);
    (void) try_wake_installed_broker_service_unprivileged();
  }

  bool WinlogonBrokerClient::try_wake_installed_broker_service_unprivileged() noexcept {
    SC_HANDLE scm = OpenSCManagerW(nullptr, nullptr, SC_MANAGER_CONNECT);
    if (!scm) return false;

    static constexpr const wchar_t *kCandidateServiceNames[] = {
      L"VVRemoteHostService", L"ApolloService", L"VibepolloService", L"SunshineService", L"VibeshineService"
    };
    bool running_or_started = false;
    bool any_installed = false;
    for (const wchar_t *svc_name : kCandidateServiceNames) {
      SC_HANDLE svc = OpenServiceW(scm, svc_name, SERVICE_QUERY_STATUS | SERVICE_START);
      if (!svc) continue;
      any_installed = true;
      SERVICE_STATUS st {};
      if (QueryServiceStatus(svc, &st)) {
        if (st.dwCurrentState == SERVICE_RUNNING || st.dwCurrentState == SERVICE_START_PENDING) {
          running_or_started = true;
        } else if (StartServiceW(svc, 0, nullptr) || GetLastError() == ERROR_SERVICE_ALREADY_RUNNING) {
          running_or_started = true;
        }
      }
      CloseServiceHandle(svc);
      if (running_or_started) break;
    }
    CloseServiceHandle(scm);

    if (!any_installed) {
      portable_no_service_until_tick_.store(GetTickCount64() + 2500ULL, std::memory_order_release);
    } else if (running_or_started) {
      portable_no_service_until_tick_.store(0, std::memory_order_release);
    }
    return running_or_started;
  }

  void WinlogonBrokerClient::close_input_pipe_locked() noexcept {
    if (input_pipe_ != INVALID_HANDLE_VALUE) {
      CloseHandle(input_pipe_);
      input_pipe_ = INVALID_HANDLE_VALUE;
    }
    has_live_input_pipe_.store(false, std::memory_order_release);
    last_broker_on_winlogon_ = -1;
    tracker_.clear_broker_held_locked();
  }

  void WinlogonBrokerClient::close_vram_pipe_locked() noexcept {
    if (vram_pipe_ != INVALID_HANDLE_VALUE) {
      CloseHandle(vram_pipe_);
      vram_pipe_ = INVALID_HANDLE_VALUE;
    }
    cached_keyed_mutex_.Reset();
    cached_shared_tex_.Reset();
    cached_device_identity_ = nullptr;
    cached_texture_generation_ = 0;
    if (cached_nt_handle_) {
      CloseHandle(cached_nt_handle_);
      cached_nt_handle_ = nullptr;
    }
  }

  void WinlogonBrokerClient::end_frame_stream() noexcept {
    std::lock_guard<std::mutex> lk(vram_mutex_);
    close_vram_pipe_locked();
  }

  void WinlogonBrokerClient::disconnect() noexcept {
    {
      std::lock_guard<std::mutex> lk_in(input_mutex_);
      close_input_pipe_locked();
    }
    end_frame_stream();
    tracker_.clear_local_state();
    win32_uipi::invalidate_all_uipi_caches();
    portable_no_service_until_tick_.store(0, std::memory_order_release);
    last_secure_desktop_probe_tick_.store(0, std::memory_order_release);
    observed_on_winlogon_.store(-1, std::memory_order_release);
    latest_cursor_packed_.store(static_cast<int32_t>(0x80008000U), std::memory_order_release);
  }

  bool WinlogonBrokerClient::ensure_pipe_locked(
    HANDLE &pipe_slot,
    const wchar_t *pipe_path,
    bool is_input_channel
  ) noexcept {
    if (pipe_slot != INVALID_HANDLE_VALUE) return true;

    const ULONGLONG now = GetTickCount64();
    const ULONGLONG neg_until = portable_no_service_until_tick_.load(std::memory_order_acquire);
    if (neg_until != 0 && now < neg_until) return false;

    auto try_open = [&]() noexcept -> HANDLE {
      return CreateFileW(
        pipe_path,
        GENERIC_READ | GENERIC_WRITE,
        0,
        nullptr,
        OPEN_EXISTING,
        SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
        nullptr
      );
    };

    pipe_slot = try_open();
    if (pipe_slot == INVALID_HANDLE_VALUE && GetLastError() == ERROR_PIPE_BUSY) {
      if (WaitNamedPipeW(pipe_path, 15)) pipe_slot = try_open();
    }

    if (pipe_slot == INVALID_HANDLE_VALUE) {
      const ULONGLONG prev_wake = last_service_wake_tick_.load(std::memory_order_relaxed);
      if (now - prev_wake > 2500ULL) {
        last_service_wake_tick_.store(now, std::memory_order_relaxed);
        if (try_wake_installed_broker_service_unprivileged()) {
          for (int attempt = 0; attempt < 4 && pipe_slot == INVALID_HANDLE_VALUE; ++attempt) {
            Sleep(15);
            pipe_slot = try_open();
          }
        } else if (portable_no_service_until_tick_.load(std::memory_order_acquire) == 0) {
          portable_no_service_until_tick_.store(now + 2500ULL, std::memory_order_release);
        }
      }
    }

    const bool ok = (pipe_slot != INVALID_HANDLE_VALUE);
    if (ok) portable_no_service_until_tick_.store(0, std::memory_order_release);
    if (is_input_channel) has_live_input_pipe_.store(ok, std::memory_order_release);
    return ok;
  }

  bool WinlogonBrokerClient::transact_locked(
    HANDLE &pipe_slot,
    const wchar_t *pipe_path,
    bool is_input_channel,
    BrokerRequestPacket &req,
    BrokerResponsePacket &out_resp,
    bool *out_switched_back_to_default,
    const RecoveryGuard *guard
  ) noexcept {
    if (out_switched_back_to_default) *out_switched_back_to_default = false;
    const DWORD sid = cached_process_session_id();
    const uint64_t secret = auth_secret_.load(std::memory_order_acquire);
    req.magic = kBrokerWireMagic;
    req.version = kBrokerWireVersion;
    req.client_pid = cached_process_pid();
    req.request_seq = req_seq_.fetch_add(1, std::memory_order_relaxed);

    for (int attempt = 0; attempt < 2; ++attempt) {
      if (!ensure_pipe_locked(pipe_slot, pipe_path, is_input_channel)) return false;
      // A cold pipe or reconnect may have outlived the session that requested recovery.
      if (guard && !recovery_eligible(*guard)) return false;

      if (write_broker_request(pipe_slot, req, sid, secret) &&
          read_exact_sync(pipe_slot, &out_resp, sizeof(out_resp)) &&
          out_resp.magic == kBrokerWireMagic &&
          out_resp.version == kBrokerWireVersion) {
        const int8_t cur_wl = static_cast<int8_t>(out_resp.on_winlogon_desktop ? 1 : 0);
        observed_on_winlogon_.store(cur_wl, std::memory_order_release);
        last_secure_desktop_probe_tick_.store(GetTickCount64(), std::memory_order_release);
        const uint32_t packed_cursor =
          (static_cast<uint32_t>(static_cast<uint16_t>(out_resp.cursor_x)) << 16U) |
          static_cast<uint32_t>(static_cast<uint16_t>(out_resp.cursor_y));
        latest_cursor_packed_.store(static_cast<int32_t>(packed_cursor), std::memory_order_release);
        if (is_input_channel) {
          if (last_broker_on_winlogon_ >= 0 && last_broker_on_winlogon_ != cur_wl) {
            tracker_.clear_broker_held_locked();
            if (last_broker_on_winlogon_ == 1 && cur_wl == 0 && out_switched_back_to_default) {
              *out_switched_back_to_default = true;
            }
          }
          last_broker_on_winlogon_ = cur_wl;
        }
        return true;
      }

      if (is_input_channel) close_input_pipe_locked();
      else close_vram_pipe_locked();
      // A lost reply does not prove the action failed. Only the recovery
      // policy may schedule a retry after another observation of this prompt.
      if (guard && req.op == static_cast<uint16_t>(BrokerOp::CancelUacPrompt)) break;
    }
    return false;
  }

  bool WinlogonBrokerClient::is_broker_reachable() noexcept {
    std::lock_guard<std::mutex> lk(input_mutex_);
    wchar_t pipe_path[96] {};
    format_broker_input_pipe_path(cached_process_session_id(), pipe_path);
    BrokerRequestPacket req {};
    req.op = static_cast<uint16_t>(BrokerOp::PingStatus);
    BrokerResponsePacket resp {};
    bool switched_default = false;
    const bool ok = transact_locked(input_pipe_, pipe_path, true, req, resp, &switched_default) &&
                    resp.status == static_cast<uint16_t>(BrokerStatus::Ok);
    if (ok && !resp.on_winlogon_desktop && tracker_.has_pending_local_releases() &&
        is_active_input_desktop_default() && win32_uipi::is_current_process_session_wts_active()) {
      if (switched_default) flush_pending_local_releases_locked(pipe_path);
      else (void) tracker_.try_local_or_peek_pending_releases(nullptr, 0, nullptr);
    }
    return ok;
  }

  bool WinlogonBrokerClient::query_secure_desktop_active_fast() noexcept {
    const ULONGLONG now = GetTickCount64();
    const int8_t cached = observed_on_winlogon_.load(std::memory_order_acquire);
    const ULONGLONG last_tick = last_secure_desktop_probe_tick_.load(std::memory_order_acquire);
    if (cached >= 0 && now >= last_tick && (now - last_tick) < 12ULL) {
      return cached == 1;
    }
    if (!is_broker_reachable()) {
      observed_on_winlogon_.store(-1, std::memory_order_release);
      return false;
    }
    return observed_on_winlogon_.load(std::memory_order_acquire) == 1;
  }

  bool WinlogonBrokerClient::query_broker_desktop_available_fast() noexcept {
    const ULONGLONG now = GetTickCount64();
    const int8_t cached = observed_on_winlogon_.load(std::memory_order_acquire);
    const ULONGLONG last_tick = last_secure_desktop_probe_tick_.load(std::memory_order_acquire);
    if (cached >= 0 && now >= last_tick && (now - last_tick) < 12ULL) {
      return true;
    }
    if (!is_broker_reachable()) {
      observed_on_winlogon_.store(-1, std::memory_order_release);
      return false;
    }
    return observed_on_winlogon_.load(std::memory_order_acquire) >= 0;
  }

  bool WinlogonBrokerClient::latest_winlogon_cursor_pos(POINT &out_pt) const noexcept {
    const auto packed = static_cast<uint32_t>(latest_cursor_packed_.load(std::memory_order_acquire));
    const auto cx = static_cast<int16_t>((packed >> 16U) & 0xFFFFU);
    const auto cy = static_cast<int16_t>(packed & 0xFFFFU);
    if (cx == kInvalidWinlogonCursorCoord || cy == kInvalidWinlogonCursorCoord) {
      return false;
    }
    out_pt = POINT {static_cast<LONG>(cx), static_cast<LONG>(cy)};
    return true;
  }

  SharedWinlogonFrameResult WinlogonBrokerClient::acquire_shared_frame(
    ID3D11Device *encoder_device,
    LUID target_adapter_luid,
    uint32_t output_index,
    uint32_t wait_timeout_ms
  ) noexcept {
    SharedWinlogonFrameResult res {};
    if (!encoder_device) { res.status = BrokerStatus::InvalidRequest; return res; }

    std::lock_guard<std::mutex> lk(vram_mutex_);
    if (cached_device_identity_ != nullptr && cached_device_identity_ != encoder_device) {
      cached_keyed_mutex_.Reset();
      cached_shared_tex_.Reset();
      cached_device_identity_ = nullptr;
    }

    auto try_open_nt_handle_on_device = [&](HANDLE nt_h) noexcept -> bool {
      if (!nt_h) return false;
      Microsoft::WRL::ComPtr<ID3D11Device1> dev1;
      if (FAILED(encoder_device->QueryInterface(IID_PPV_ARGS(&dev1))) || !dev1) return false;
      Microsoft::WRL::ComPtr<ID3D11Texture2D> new_tex;
      Microsoft::WRL::ComPtr<IDXGIKeyedMutex> new_mtx;
      if (FAILED(dev1->OpenSharedResource1(nt_h, IID_PPV_ARGS(&new_tex))) ||
          FAILED(new_tex.As(&new_mtx))) {
        return false;
      }
      cached_shared_tex_ = new_tex;
      cached_keyed_mutex_ = new_mtx;
      cached_device_identity_ = encoder_device;
      return true;
    };

    if (!cached_shared_tex_ && cached_nt_handle_ != nullptr) {
      if (!try_open_nt_handle_on_device(cached_nt_handle_)) {
        CloseHandle(cached_nt_handle_);
        cached_nt_handle_ = nullptr;
        cached_texture_generation_ = 0;
      }
    }

    BrokerRequestPacket req {};
    req.op = static_cast<uint16_t>(BrokerOp::AcquireSharedFrame);
    req.target_adapter_luid_high = target_adapter_luid.HighPart;
    req.target_adapter_luid_low = target_adapter_luid.LowPart;
    req.output_index = output_index;
    req.wait_timeout_ms = (std::clamp<uint32_t>)(wait_timeout_ms, 1U, 100U);
    req.client_known_generation = (cached_shared_tex_ && cached_nt_handle_) ? cached_texture_generation_ : 0ULL;

    wchar_t vram_pipe_path[96] {};
    format_broker_vram_pipe_path(cached_process_session_id(), vram_pipe_path);
    BrokerResponsePacket resp {};
    if (!transact_locked(vram_pipe_, vram_pipe_path, false, req, resp)) {
      res.status = BrokerStatus::AccessDeniedOrNoBroker;
      return res;
    }

    res.status = static_cast<BrokerStatus>(resp.status);
    res.on_winlogon_desktop = (resp.on_winlogon_desktop != 0);
    res.frame_id = resp.frame_id;
    res.acquired_qpc = resp.acquired_qpc;
    res.width = resp.width;
    res.height = resp.height;
    res.format = static_cast<DXGI_FORMAT>(resp.dxgi_format);
    res.adapter_luid.HighPart = resp.adapter_luid_high;
    res.adapter_luid.LowPart = resp.adapter_luid_low;
    if (res.status == BrokerStatus::TimeoutNoFrame && cached_shared_tex_ && cached_keyed_mutex_) {
      res.shared_texture = cached_shared_tex_;
      res.keyed_mutex = cached_keyed_mutex_;
      return res;
    }
    if (res.status != BrokerStatus::Ok) return res;

    if (resp.duplicated_nt_texture_handle != 0) {
      HANDLE new_nt = reinterpret_cast<HANDLE>(static_cast<uintptr_t>(resp.duplicated_nt_texture_handle));
      cached_keyed_mutex_.Reset();
      cached_shared_tex_.Reset();
      if (cached_nt_handle_ && cached_nt_handle_ != new_nt) CloseHandle(cached_nt_handle_);
      cached_nt_handle_ = new_nt;
      cached_texture_generation_ = resp.texture_generation;
      if (!try_open_nt_handle_on_device(cached_nt_handle_)) {
        CloseHandle(cached_nt_handle_);
        cached_nt_handle_ = nullptr;
        cached_texture_generation_ = 0;
        res.status = BrokerStatus::DeviceOrDuplicationError;
        return res;
      }
    } else if (!cached_shared_tex_ || !cached_keyed_mutex_) {
      res.status = BrokerStatus::DesktopSwitchReinit;
      return res;
    }

    res.shared_texture = cached_shared_tex_;
    res.keyed_mutex = cached_keyed_mutex_;
    return res;
  }

  void WinlogonBrokerClient::flush_pending_local_releases_locked(const wchar_t *pipe_path) noexcept {
    for (int pass = 0; pass < 4 && tracker_.has_pending_local_releases(); ++pass) {
      std::array<INPUT, kMaxInputBatchRecords> fallback {};
      PendingLocalReleaseTxn txn {};
      const uint32_t n = tracker_.try_local_or_peek_pending_releases(
        fallback.data(), kMaxInputBatchRecords, &txn
      );
      if (n == 0) break;
      bool all_on_default = false;
      if (!send_input_records_locked(pipe_path, fallback.data(), n, &all_on_default, false) ||
          !all_on_default || !win32_uipi::is_current_process_session_wts_active()) {
        break;
      }
      tracker_.commit_broker_flushed_pending_releases(txn);
    }
  }

  void WinlogonBrokerClient::flush_pending_local_releases_if_possible(
    bool on_default_desktop_allow_broker
  ) noexcept {
    if (!tracker_.has_pending_local_releases()) return;
    if (!win32_uipi::is_current_process_session_wts_active()) return;
    if (!on_default_desktop_allow_broker) {
      (void) tracker_.try_local_or_peek_pending_releases(nullptr, 0, nullptr);
      return;
    }
    std::array<INPUT, kMaxInputBatchRecords> fallback {};
    PendingLocalReleaseTxn txn {};
    const uint32_t n = tracker_.try_local_or_peek_pending_releases(
      fallback.data(), kMaxInputBatchRecords, &txn
    );
    if (n == 0) return;

    wchar_t pipe_path[96] {};
    format_broker_input_pipe_path(cached_process_session_id(), pipe_path);
    std::lock_guard<std::mutex> lk(input_mutex_);
    bool all_on_default = false;
    if (send_input_records_locked(pipe_path, fallback.data(), n, &all_on_default, false) &&
        all_on_default && win32_uipi::is_current_process_session_wts_active()) {
      tracker_.commit_broker_flushed_pending_releases(txn);
      flush_pending_local_releases_locked(pipe_path);
    }
  }

  bool WinlogonBrokerClient::send_input_records_locked(
    const wchar_t *pipe_path,
    const INPUT *inputs,
    uint32_t count,
    bool *out_all_injected_on_default,
    bool allow_recursive_flush
  ) noexcept {
    if (out_all_injected_on_default) *out_all_injected_on_default = false;
    const uint32_t wl_flag = is_winlogon_desktop_input_authorized() ? kBrokerReqFlagAllowWinlogonDesktop : 0U;
    uint32_t offset = 0;
    bool pending_default_flush = false;
    bool all_on_default = (count > 0);
    while (offset < count) {
      BrokerRequestPacket req {};
      req.op = static_cast<uint16_t>(BrokerOp::InjectInputBatch);
      req.output_index = wl_flag;
      const uint32_t slice_start = offset;
      const uint32_t valid = pack_wire_input_slice(inputs, count, offset, req.payload.inputs);
      if (valid == 0) continue;

      req.input_count = valid;
      BrokerResponsePacket resp {};
      bool switched_default = false;
      const bool tx_ok = transact_locked(input_pipe_, pipe_path, true, req, resp, &switched_default);
      if (switched_default) pending_default_flush = true;
      if (!tx_ok ||
          resp.status != static_cast<uint16_t>(BrokerStatus::Ok) ||
          resp.injected_count == 0) {
        tracker_.clear_broker_held_for_release_inputs_locked(inputs + slice_start, count - slice_start);
        return false;
      }
      if (resp.on_winlogon_desktop != 0) all_on_default = false;
      const uint32_t actual_sent = (std::min<uint32_t>)(valid, resp.injected_count);
      tracker_.record_broker_injected_km_locked(inputs + slice_start, actual_sent);
      if (actual_sent < valid) {
        tracker_.clear_broker_held_for_release_inputs_locked(
          inputs + slice_start + actual_sent,
          count - (slice_start + actual_sent)
        );
        return false;
      }
    }

    if (out_all_injected_on_default) *out_all_injected_on_default = all_on_default;
    if (allow_recursive_flush && pending_default_flush && tracker_.has_pending_local_releases()) {
      flush_pending_local_releases_locked(pipe_path);
    }
    return true;
  }

  bool WinlogonBrokerClient::inject_inputs(const INPUT *inputs, uint32_t count) noexcept {
    if (!inputs || count == 0) return false;

    reconcile_local_held_on_broker_dispatch(inputs, count);

    wchar_t pipe_path[96] {};
    format_broker_input_pipe_path(cached_process_session_id(), pipe_path);
    bool all_on_default = false;
    bool ok = false;
    {
      std::lock_guard<std::mutex> lk(input_mutex_);
      ok = send_input_records_locked(pipe_path, inputs, count, &all_on_default, true);
    }
    if (ok && all_on_default && win32_uipi::is_current_process_session_wts_active()) {
      tracker_.clear_pending_local_releases_matching(inputs, count);
    }
    return ok;
  }

  bool WinlogonBrokerClient::inject_pointers(const POINTER_TYPE_INFO *pointers, uint32_t count) noexcept {
    if (!pointers || count == 0) return false;

    const uint32_t wl_flag = is_winlogon_desktop_input_authorized() ? kBrokerReqFlagAllowWinlogonDesktop : 0U;
    wchar_t pipe_path[96] {};
    format_broker_input_pipe_path(cached_process_session_id(), pipe_path);
    std::lock_guard<std::mutex> lk(input_mutex_);
    uint32_t offset = 0;
    bool pending_default_flush = false;
    while (offset < count) {
      const uint32_t chunk = (std::min)(count - offset, kMaxPointerBatchRecords);
      BrokerRequestPacket req {};
      req.op = static_cast<uint16_t>(BrokerOp::InjectPointerBatch);
      req.output_index = wl_flag;
      req.input_count = chunk;
      pack_wire_pointer_chunk(pointers, offset, chunk, req.payload.pointers);

      BrokerResponsePacket resp {};
      bool switched_default = false;
      const bool tx_ok = transact_locked(input_pipe_, pipe_path, true, req, resp, &switched_default);
      if (switched_default) pending_default_flush = true;
      if (!tx_ok ||
          resp.status != static_cast<uint16_t>(BrokerStatus::Ok) ||
          resp.injected_count == 0) {
        tracker_.clear_broker_held_for_release_pointers_locked(pointers + offset, count - offset);
        return false;
      }
      const uint32_t actual_sent = (std::min<uint32_t>)(chunk, resp.injected_count);
      tracker_.record_broker_injected_ptr_locked(pointers + offset, actual_sent);
      if (actual_sent < chunk) {
        tracker_.clear_broker_held_for_release_pointers_locked(
          pointers + offset + actual_sent,
          count - (offset + actual_sent)
        );
        return false;
      }
      offset += chunk;
    }
    if (pending_default_flush && tracker_.has_pending_local_releases()) {
      flush_pending_local_releases_locked(pipe_path);
    }
    return true;
  }

  bool WinlogonBrokerClient::recovery_eligible(const RecoveryGuard &guard) const noexcept {
    if (!guard.still_valid || !guard.still_valid()) return false;
    if (guard.scope == RecoveryScope::Controller) return true;
    return guard.scope == RecoveryScope::PrivacyHold && !is_winlogon_desktop_input_authorized();
  }

  bool WinlogonBrokerClient::recovery_request(
    const RecoveryGuard &guard, BrokerRequestPacket &req, BrokerResponsePacket &resp
  ) noexcept {
    if (!recovery_eligible(guard)) return false;
    wchar_t pipe_path[96] {};
    format_broker_input_pipe_path(cached_process_session_id(), pipe_path);
    std::lock_guard<std::mutex> lk(input_mutex_);
    req.output_index = static_cast<uint32_t>(guard.scope);
    if (!transact_locked(input_pipe_, pipe_path, true, req, resp, nullptr, &guard)) return false;
    return resp.status == static_cast<uint16_t>(BrokerStatus::Ok);
  }

  PromptIdentity WinlogonBrokerClient::inspect_uac_prompt(const RecoveryGuard &guard) noexcept {
    BrokerRequestPacket req {};
    req.op = static_cast<uint16_t>(BrokerOp::InspectUacPrompt);
    BrokerResponsePacket resp {};
    if (!recovery_request(guard, req, resp) || !resp.on_winlogon_desktop) return {};
    return {resp.texture_generation, resp.frame_id};
  }

  bool WinlogonBrokerClient::cancel_uac_prompt_fail_safe(
    const RecoveryGuard &guard, PromptIdentity expected
  ) noexcept {
    if (!expected) return false;
    BrokerRequestPacket req {};
    req.op = static_cast<uint16_t>(BrokerOp::CancelUacPrompt);
    req.target_adapter_luid_low = expected.pid;
    req.client_known_generation = expected.created;
    BrokerResponsePacket resp {};
    if (!recovery_request(guard, req, resp) || resp.on_winlogon_desktop) return false;
    win32_uipi::invalidate_all_uipi_caches();
    // The broker's first observation can already be Default. A missed
    // transition must not strand locally held keys waiting for another input,
    // including when an elevated (High-IL) window owns foreground focus on Default.
    if (!is_active_input_desktop_default() || !win32_uipi::is_current_process_session_wts_active())
      return false;
    flush_pending_local_releases_if_possible(true);
    return true;
  }

  bool does_input_target_require_broker(
    const INPUT *optional_input,
    bool *out_is_secure_desktop
  ) noexcept {
    if (out_is_secure_desktop) *out_is_secure_desktop = false;
    const WindowUipiProfile self_prof =
      win32_uipi::query_process_uipi_profile_uncached(cached_process_pid());
    if (self_prof.integrity_rid >= win32_uipi::kIntegritySystemRid) return false;

    const bool pure_move = is_pure_mouse_move_event(optional_input);
    const bool allow_desk_cache = pure_move && !WinlogonBrokerClient::instance().has_pending_local_releases();
    bool secure_desk = false;
    if (!win32_uipi::is_input_desktop_accessible_fast(allow_desk_cache, &secure_desk) || secure_desk) {
      if (out_is_secure_desktop) *out_is_secure_desktop = true;
      return true;
    }
    const HWND raw_fg = GetForegroundWindow();
    const HWND fg_anc = raw_fg ? GetAncestor(raw_fg, GA_ROOT) : nullptr;
    const HWND fg_hwnd = fg_anc ? fg_anc : raw_fg;
    const WindowUipiProfile fg_prof = win32_uipi::query_hwnd_uipi_profile_fast(fg_hwnd, pure_move);
    const POINT target_pt = win32_uipi::resolve_target_screen_point(optional_input, pure_move);
    const HWND raw_hit = win32_uipi::resolve_hit_hwnd_fast(target_pt, fg_hwnd, pure_move);
    const HWND hit_anc = raw_hit ? GetAncestor(raw_hit, GA_ROOT) : nullptr;
    const HWND hit_hwnd = hit_anc ? hit_anc : raw_hit;
    const WindowUipiProfile hit_prof =
      (hit_hwnd == fg_hwnd || !hit_hwnd) ? fg_prof : win32_uipi::query_hwnd_uipi_profile_fast(hit_hwnd, pure_move);
    return would_uipi_block_sender(self_prof.integrity_rid, self_prof.has_ui_access, false, fg_prof, hit_prof);
  }

  bool dispatch_inputs_uipi_safe(const INPUT *inputs, uint32_t count) noexcept {
    if (!inputs || count == 0) return false;
    auto &broker = WinlogonBrokerClient::instance();

    bool secure_desk = false;
    const bool needs_broker_target = does_input_target_require_broker(&inputs[0], &secure_desk);

    if (!secure_desk && broker.has_pending_local_releases()) {
      broker.flush_pending_local_releases_if_possible(true);
    }

    if (secure_desk && !broker.is_winlogon_desktop_input_authorized()) {
      broker.reconcile_local_held_on_broker_dispatch(inputs, count);
      broker.note_portable_uipi_blocked();
      return false;
    }

    if (!broker.has_broker_held_keys_or_buttons() && !needs_broker_target) {
      const UINT sent = SendInput(count, const_cast<INPUT *>(inputs), sizeof(INPUT));
      if (sent > 0) broker.record_local_injected_inputs(inputs, sent);
      if (sent == count) return true;
      win32_uipi::invalidate_all_uipi_caches();
      const uint32_t aligned_offset = align_unicode_fallback_offset(inputs, count, static_cast<uint32_t>(sent));
      return broker.inject_inputs(inputs + aligned_offset, count - aligned_offset);
    }

    if (broker.inject_inputs(inputs, count)) return true;

    broker.note_portable_uipi_blocked();
    uint32_t local_released = 0;
    for (uint32_t i = 0; i < count; ++i) {
      if (is_release_input_record(inputs[i])) {
        INPUT rel = inputs[i];
        if (SendInput(1, &rel, sizeof(INPUT)) == 1) {
          broker.record_local_injected_inputs(&rel, 1);
          ++local_released;
        }
      }
    }
    return local_released == count;
  }

  bool dispatch_input_uipi_safe(INPUT &i) noexcept {
    return dispatch_inputs_uipi_safe(&i, 1);
  }

  bool dispatch_pointer_uipi_safe(const POINTER_TYPE_INFO *pointers, uint32_t count) noexcept {
    if (!pointers || count == 0) return false;
    auto &broker = WinlogonBrokerClient::instance();
    bool secure_desk = false;
    const bool needs_broker = does_input_target_require_broker(nullptr, &secure_desk);
    if (!secure_desk && broker.has_pending_local_releases()) {
      broker.flush_pending_local_releases_if_possible(true);
    }
    if (secure_desk && !broker.is_winlogon_desktop_input_authorized()) {
      broker.note_portable_uipi_blocked();
      return false;
    }
    if (!broker.has_broker_held_pointers() && !needs_broker) return false;
    if (broker.inject_pointers(pointers, count)) return true;
    broker.note_portable_uipi_blocked();
    return false;
  }

}  // namespace platf::winlogon_broker

#endif  // _WIN32
