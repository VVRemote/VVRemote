/**
 * @file src/platform/windows/winlogon_broker_client.h
 * @brief Client IPC bridge from unprivileged (`asInvoker`) Vibepollo host to session-scoped Dual-Pipe
 *        (`input_v3_s<sid>` & `vram_v3_s<sid>`) `vibepollo_winlogon_agent.exe`, with local-first `< 2 µs`
 *        1000Hz fast path, one-time inherited anonymous-pipe authentication,
 *        and session-scoped input authorization.
 */
#pragma once

#ifdef _WIN32

  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #include <windows.h>
  #include <d3d11_1.h>
  #include <dxgi1_2.h>
  #include <wrl/client.h>

  #include <atomic>
  #include <cstdint>
  #include <mutex>
  #include <functional>

  #include "winlogon_broker_protocol.h"
  #include "winlogon_client_input_tracker.h"

namespace platf::winlogon_broker {

  struct SharedWinlogonFrameResult {
    BrokerStatus status = BrokerStatus::AccessDeniedOrNoBroker;
    bool on_winlogon_desktop = false;
    uint64_t frame_id = 0;
    uint64_t acquired_qpc = 0;
    uint32_t width = 0;
    uint32_t height = 0;
    DXGI_FORMAT format = DXGI_FORMAT_B8G8R8A8_UNORM;
    LUID adapter_luid {};
    Microsoft::WRL::ComPtr<ID3D11Texture2D> shared_texture;
    Microsoft::WRL::ComPtr<IDXGIKeyedMutex> keyed_mutex;
  };

  class WinlogonBrokerClient {
  public:
    static WinlogonBrokerClient &instance() noexcept;

    void register_active_unprivileged_host() noexcept;
    bool try_wake_installed_broker_service_unprivileged() noexcept;

    /// Sets whether the active streaming session is authorized to inject input into `Winlogon / SAD`
    /// Only a connected controller with launch and input permissions is eligible.
    void set_winlogon_desktop_input_authorized(bool authorized) noexcept {
      winlogon_desktop_input_authorized_.store(authorized, std::memory_order_release);
    }

    [[nodiscard]] bool is_winlogon_desktop_input_authorized() const noexcept {
      return winlogon_desktop_input_authorized_.load(std::memory_order_acquire);
    }

    bool consume_inherited_auth_secret_pipe() noexcept {
      uint64_t secret = 0ULL;
      if (!consume_inherited_one_time_auth_secret_env(secret)) return false;
      auth_secret_.store(secret, std::memory_order_release);
      scrub_sensitive_memory(&secret, sizeof(secret));
      return true;
    }

    bool consume_inherited_auth_secret_pipe(HANDLE read_pipe) noexcept {
      uint64_t secret = 0ULL;
      if (!consume_one_time_auth_secret_from_pipe_handle(read_pipe, secret)) return false;
      auth_secret_.store(secret, std::memory_order_release);
      scrub_sensitive_memory(&secret, sizeof(secret));
      return true;
    }

    void set_session_auth_secret(uint64_t secret) noexcept {
      auth_secret_.store(secret, std::memory_order_release);
    }

    [[nodiscard]] bool is_broker_reachable() noexcept;
    [[nodiscard]] bool query_secure_desktop_active_fast() noexcept;
    [[nodiscard]] bool query_broker_desktop_available_fast() noexcept;
    [[nodiscard]] bool latest_winlogon_cursor_pos(POINT &out_pt) const noexcept;
    [[nodiscard]] bool has_live_pipe() const noexcept {
      return has_live_input_pipe_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool has_broker_held_keys_or_buttons() const noexcept {
      return tracker_.has_broker_held_km();
    }

    [[nodiscard]] bool has_broker_held_pointers() const noexcept {
      return tracker_.has_broker_held_ptr();
    }

    [[nodiscard]] bool has_pending_local_releases() const noexcept {
      return tracker_.has_pending_local_releases();
    }

    // The video channel belongs to a single capture lifetime. Discard the
    // previous GPU generation without disrupting the separate input pipe.
    void end_frame_stream() noexcept;
    SharedWinlogonFrameResult acquire_shared_frame(
      ID3D11Device *encoder_device,
      LUID target_adapter_luid,
      uint32_t output_index,
      uint32_t wait_timeout_ms
    ) noexcept;

    bool inject_inputs(const INPUT *inputs, uint32_t count) noexcept;
    bool inject_pointers(const POINTER_TYPE_INFO *pointers, uint32_t count) noexcept;
    // Recheck the session after acquiring the shared input pipe, including
    // on reconnect. A locked privacy display never enables interactive input.
    struct RecoveryGuard {
      RecoveryScope scope;
      std::function<bool()> still_valid;
    };
    [[nodiscard]] PromptIdentity inspect_uac_prompt(const RecoveryGuard &guard) noexcept;
    bool cancel_uac_prompt_fail_safe(const RecoveryGuard &guard, PromptIdentity expected) noexcept;

    void record_local_injected_inputs(const INPUT *inputs, uint32_t sent_count) noexcept {
      tracker_.record_local_injected(inputs, sent_count);
    }

    void reconcile_local_held_on_broker_dispatch(const INPUT *inputs, uint32_t count) noexcept {
      tracker_.reconcile_local_on_broker_dispatch(inputs, count);
    }

    void flush_pending_local_releases_if_possible(bool on_default_desktop_allow_broker = true) noexcept;

    void note_portable_uipi_blocked() noexcept {
      portable_uipi_blocked_events_.fetch_add(1, std::memory_order_relaxed);
    }

    [[nodiscard]] uint64_t portable_uipi_blocked_events() const noexcept {
      return portable_uipi_blocked_events_.load(std::memory_order_relaxed);
    }

    void disconnect() noexcept;

  private:
    WinlogonBrokerClient() = default;
    ~WinlogonBrokerClient();

    bool ensure_pipe_locked(HANDLE &pipe_slot, const wchar_t *pipe_path, bool is_input_channel) noexcept;
    void close_input_pipe_locked() noexcept;
    void close_vram_pipe_locked() noexcept;
    bool transact_locked(
      HANDLE &pipe_slot,
      const wchar_t *pipe_path,
      bool is_input_channel,
      BrokerRequestPacket &req,
      BrokerResponsePacket &out_resp,
      bool *out_switched_back_to_default = nullptr,
      const RecoveryGuard *guard = nullptr
    ) noexcept;
    bool recovery_eligible(const RecoveryGuard &guard) const noexcept;
    bool recovery_request(const RecoveryGuard &guard, BrokerRequestPacket &req, BrokerResponsePacket &resp) noexcept;
    void flush_pending_local_releases_locked(const wchar_t *pipe_path) noexcept;
    bool send_input_records_locked(
      const wchar_t *pipe_path,
      const INPUT *inputs,
      uint32_t count,
      bool *out_all_injected_on_default = nullptr,
      bool allow_recursive_flush = true
    ) noexcept;

    std::mutex input_mutex_;
    std::mutex vram_mutex_;
    HANDLE input_pipe_ = INVALID_HANDLE_VALUE;
    HANDLE vram_pipe_ = INVALID_HANDLE_VALUE;
    HANDLE active_host_event_ = nullptr;
    std::atomic<bool> has_live_input_pipe_ {false};
    std::atomic<bool> winlogon_desktop_input_authorized_ {false};
    std::atomic<uint64_t> auth_secret_ {0ULL};
    std::atomic<uint64_t> req_seq_ {1};
    std::atomic<ULONGLONG> last_service_wake_tick_ {0};
    std::atomic<ULONGLONG> portable_no_service_until_tick_ {0};
    std::atomic<ULONGLONG> last_secure_desktop_probe_tick_ {0};
    std::atomic<int8_t> observed_on_winlogon_ {-1};
    std::atomic<int32_t> latest_cursor_packed_ {static_cast<int32_t>(0x80008000U)};
    int8_t last_broker_on_winlogon_ = -1;
    ClientCrossDesktopInputTracker tracker_;

    HANDLE cached_nt_handle_ = nullptr;
    uint64_t cached_texture_generation_ = 0;
    const void *cached_device_identity_ = nullptr;
    Microsoft::WRL::ComPtr<ID3D11Texture2D> cached_shared_tex_;
    Microsoft::WRL::ComPtr<IDXGIKeyedMutex> cached_keyed_mutex_;

    std::atomic<uint64_t> portable_uipi_blocked_events_ {0};
  };

  bool does_input_target_require_broker(const INPUT *optional_input, bool *out_is_secure_desktop = nullptr) noexcept;
  bool dispatch_inputs_uipi_safe(const INPUT *inputs, uint32_t count) noexcept;
  bool dispatch_input_uipi_safe(INPUT &i) noexcept;
  bool dispatch_pointer_uipi_safe(const POINTER_TYPE_INFO *pointers, uint32_t count) noexcept;

}  // namespace platf::winlogon_broker

#endif  // _WIN32
