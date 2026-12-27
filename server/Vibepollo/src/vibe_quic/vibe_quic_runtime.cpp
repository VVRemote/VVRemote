/**
 * @file src/vibe_quic/vibe_quic_runtime.cpp
 * @brief Vibepollo VSP/1 v1.2 Single-Port QUIC Server Runtime implementation (< 635 lines).
 *
 * Key Invariants:
 *  1. **Reader/Writer FFI Lifetime Fence (`ffi_rw_mutex_`)**:
 *     All FFI operations (`send_video_frame_packetized_ex`, `send_spatial_audio_frame`, `pop_*`,
 *     `tick`) hold `std::shared_lock<std::shared_mutex>`, permitting parallel 240 Hz video, 100 Hz
 *     audio, and 667 Hz input pumping without serializing media threads. `stop()` acquires
 *     `std::unique_lock<std::shared_mutex>`, guaranteeing zero in-flight Rust handle reads when
 *     `vibe_server_stop(srv)` and `vibe_identity_destroy(identity_handle_)` execute.
 *  2. **Lock-Free Callback Dispatch (`slock.unlock()` before callbacks)**:
 *     `tick()` stages drained IME UTF-8 commits and uplink mic packets into stack/local buffers
 *     under `slock`, calls `slock.unlock()`, and only then invokes `on_ime_utf8` / `on_uplink_mic*`
 *     so callbacks may safely call back into `VspServerRuntime` (even `stop()`) without deadlock.
 *  3. **Exact `vibe_server_active_client_ed25519_hex` Parity (`rc == 1` vs `rc == 0`)**:
 *     Preserves Rust's 64-hex `last_client_ed25519_hex` on `rc == 0` alongside
 *     `last_disconnect_was_graceful`, and exposes single-implementation Rust gateway port mapping.
 */
#include "vibe_quic_runtime.h"

#include <algorithm>
#include <array>
#include <cstring>
#include <mutex>
#include <utility>

#include "../easytier/easytier_ffi.h"
#include "../easytier/easytier_runtime.h"
#include "vibe_quic_ffi_loader.h"

#if defined(VIBE_WITH_VSP_QUIC_FFI) || defined(VIBE_WITH_EASYTIER_FFI)
  #define VIBE_QUIC_FFI_AVAILABLE 1
#endif

namespace vibe::quic {

  VspServerRuntime::VspServerRuntime(VspServerConfig cfg) :
      cfg_(std::move(cfg)),
      abr_coordinator_(
        cfg_.default_target_max_bitrate_kbps,
        cfg_.default_min_floor_bitrate_kbps,
        cfg_.default_fps_x100
      ) {}

  VspServerRuntime::~VspServerRuntime() {
    stop();
  }

#if defined(VIBE_QUIC_FFI_AVAILABLE)

  bool VspServerRuntime::start_gateway_port_mapper(uint16_t udp_port, uint32_t lease_secs) noexcept {
    if (udp_port == 0U) {
      return false;
    }
    const auto fn = detail::Phase2ExtFfiTable::instance().start_gateway_port_mapper;
    if (fn == nullptr) {
      return false;
    }
    return fn(udp_port, policy::clamp_gateway_port_map_lease_sec(lease_secs)) == 0;
  }

  bool VspServerRuntime::stop_gateway_port_mapper() noexcept {
    const auto fn = detail::Phase2ExtFfiTable::instance().stop_gateway_port_mapper;
    if (fn == nullptr) {
      return false;
    }
    return fn() == 0;
  }

  bool VspServerRuntime::set_manual_wan_endpoint(
    const std::string &host,
    uint16_t external_port,
    uint16_t fallback_internal_port
  ) noexcept {
    const auto fn = detail::Phase2ExtFfiTable::instance().set_manual_wan_endpoint;
    if (fn == nullptr) {
      return false;
    }
    const char *raw_host = host.empty() ? nullptr : host.c_str();
    return fn(raw_host, policy::clamp_vsp_external_wan_port(external_port), fallback_internal_port) == 0;
  }

  std::string VspServerRuntime::query_mapped_wan_endpoint() noexcept {
    const auto fn = detail::Phase2ExtFfiTable::instance().query_mapped_wan_endpoint;
    if (fn == nullptr) {
      return {};
    }
    std::array<char, policy::kGatewayMappedEndpointBufCap> buf {};
    const int rc = fn(buf.data(), buf.size());
    if (rc <= 0 || buf[0] == '\0') {
      return {};
    }
    buf.back() = '\0';
    return std::string(buf.data(), std::strlen(buf.data()));
  }

  bool VspServerRuntime::start(bool encoder_manages_ltr_slots) {
    std::unique_lock<std::shared_mutex> ulock(ffi_rw_mutex_);
    if (server_handle_.load(std::memory_order_relaxed) != 0) return true;

    std::string saved_pkcs8 = cfg_.identity_pkcs8_hex;
    if (saved_pkcs8.empty() && !detail::load_trimmed_hex_file(cfg_.identity_pkcs8_path, saved_pkcs8))
      return false;
    char *raw_pub_hex = nullptr;
    char *raw_pkcs8_hex = nullptr;
    identity_handle_ = vibe_identity_generate_or_load(
      cfg_.host_name.c_str(),
      saved_pkcs8.empty() ? nullptr : saved_pkcs8.c_str(),
      &raw_pub_hex,
      &raw_pkcs8_hex
    );
    if (identity_handle_ == 0) return false;
    if (raw_pub_hex != nullptr) {
      host_ed25519_hex_.assign(raw_pub_hex);
      vibe_free_string(raw_pub_hex);
    }
#if defined(_WIN32)
    bool persisted = cfg_.identity_pkcs8_path.empty();
#endif
    if (raw_pkcs8_hex != nullptr) {
      const std::string active_pkcs8(raw_pkcs8_hex);
      vibe_free_string(raw_pkcs8_hex);
#if defined(_WIN32)
      persisted = persisted || active_pkcs8 == saved_pkcs8 ||
        (saved_pkcs8.empty() && detail::persist_pkcs8_hex_atomically(cfg_.identity_pkcs8_path, active_pkcs8));
#else
      if (!cfg_.identity_pkcs8_path.empty() && active_pkcs8 != saved_pkcs8)
        (void) detail::persist_pkcs8_hex_atomically(cfg_.identity_pkcs8_path, active_pkcs8);
#endif
    }
#if defined(_WIN32)
    if (!persisted) {
      vibe_identity_destroy(identity_handle_);
      identity_handle_ = 0;
      host_ed25519_hex_.clear();
      return false;
    }
#endif

    uint16_t actual_port = 0;
    const auto start_server = encoder_manages_ltr_slots ? vibe_server_start : vibe_server_start_desktop;
    const uint64_t srv = start_server(
      cfg_.bind_address.c_str(), identity_handle_, cfg_.host_name.c_str(), &actual_port
    );
    if (srv == 0) {
      vibe_identity_destroy(identity_handle_);
      identity_handle_ = 0;
      return false;
    }
    bound_pipe_handle_.store(0, std::memory_order_relaxed);
    last_easytier_sync_us_.store(0, std::memory_order_relaxed);
    bound_port_.store(actual_port, std::memory_order_release);
    server_handle_.store(srv, std::memory_order_release);
    vibe::telemetry::HostObservabilityGate::instance().configure(
      policy::kDefaultVspWireE2eTimestamps,
      static_cast<uint32_t>(policy::kDefaultObservabilityInterval)
    );

    for (const auto &line : cfg_.authorized_ed25519_keys) {
      if (!line.empty() && line[0] != '#') {
        (void) vibe_server_authorize_ed25519(srv, line.c_str(), VSP_PERM_ALL_DEFAULT);
      }
    }
    return true;
  }

  void VspServerRuntime::stop() noexcept {
    std::unique_lock<std::shared_mutex> ulock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.exchange(0, std::memory_order_acq_rel);
    if (srv != 0) {
      vibe_server_stop(srv);
    }
    if (identity_handle_ != 0) {
      vibe_identity_destroy(identity_handle_);
      identity_handle_ = 0;
    }
    bound_pipe_handle_.store(0, std::memory_order_relaxed);
    last_easytier_sync_us_.store(0, std::memory_order_relaxed);
    if (srv != 0) {
      bound_port_.store(0, std::memory_order_release);
      vibe::abr::set_session_dynamic_fec_active(false, 0);
      vibe::telemetry::HostObservabilityGate::instance().configure(
        policy::kDefaultVspWireE2eTimestamps,
        static_cast<uint32_t>(policy::kDefaultObservabilityInterval)
      );
    }
  }

  bool VspServerRuntime::authorize_ed25519_key(const std::string &key_line, uint32_t permissions_mask) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    return srv != 0 && vibe_server_authorize_ed25519(srv, key_line.c_str(), permissions_mask) == 0;
  }

  bool VspServerRuntime::clear_authorized_ed25519_keys() noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    return srv != 0 && vibe_server_clear_authorized_ed25519(srv) == 0;
  }

  bool VspServerRuntime::arm_enrollment_token(const std::string &token_or_pin) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    return srv != 0 && vibe_server_set_pin(srv, token_or_pin.empty() ? nullptr : token_or_pin.c_str()) == 0;
  }

  std::optional<std::string> VspServerRuntime::arm_one_time_enrollment_uri(const std::string &host_override) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    if (srv == 0) return std::nullopt;
    char *raw_uri = nullptr;
    const int rc = vibe_server_arm_enrollment_uri(
      srv, host_override.empty() ? nullptr : host_override.c_str(), &raw_uri
    );
    if (rc != 0 || raw_uri == nullptr) {
      if (raw_uri != nullptr) vibe_free_string(raw_uri);
      return std::nullopt;
    }
    std::string uri(raw_uri);
    vibe_free_string(raw_uri);
    return uri;
  }

  void VspServerRuntime::update_peer_route_cost(uint8_t route_cost) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    if (const uint64_t srv = server_handle_.load(std::memory_order_acquire); srv != 0) {
      vibe_server_update_route_cost(srv, route_cost);
    }
  }

  void VspServerRuntime::set_desktop_idle(bool is_idle) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    if (const uint64_t srv = server_handle_.load(std::memory_order_acquire); srv != 0) {
      vibe_server_set_desktop_idle(srv, is_idle ? 1U : 0U);
    }
  }

  uint32_t VspServerRuntime::relay_dropped_video_shards() const noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    return srv != 0 ? vibe_server_get_relay_dropped_shards(srv) : 0U;
  }

  uint32_t VspServerRuntime::active_client_permissions() const noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    const auto fn = detail::Phase2ExtFfiTable::instance().active_client_perms;
    if (srv == 0 || fn == nullptr) return 0U;
    uint32_t mask = 0U;
    return (fn(srv, &mask) >= 0) ? mask : 0U;
  }

  ActiveClientEd25519Status VspServerRuntime::query_active_client_ed25519() const noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    const auto fn = detail::Phase2ExtFfiTable::instance().active_client_ed25519_hex;
    if (srv == 0 || fn == nullptr) {
      return {};
    }
    std::array<char, 65> hex_buf {};
    uint8_t graceful = 0U;
    const int rc = fn(srv, hex_buf.data(), &graceful);
    if (rc < 0) {
      return {};
    }
    hex_buf[64] = '\0';
    ActiveClientEd25519Status st {};
    st.ffi_supported = true;
    st.connected = (rc > 0);
    st.last_disconnect_was_graceful = (graceful != 0U);
    if (hex_buf[0] != '\0') {
      st.ed25519_pubkey_hex.assign(hex_buf.data(), std::strlen(hex_buf.data()));
    }
    return st;
  }

  std::pair<int32_t, int32_t> VspServerRuntime::latest_pointer_delta() const noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    if (srv == 0) return {0, 0};
    int32_t dx = 0, dy = 0;
    vibe_server_latest_pointer_delta(srv, &dx, &dy);
    return {dx, dy};
  }

  std::pair<int32_t, int32_t> VspServerRuntime::take_pointer_delta_track(uint8_t track_id) const noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    if (srv == 0) return {0, 0};
    int32_t dx = 0, dy = 0;
    return (vibe_server_take_pointer_delta_track(srv, track_id, &dx, &dy) == 0) ? std::pair {dx, dy} : std::pair {0, 0};
  }

  std::optional<VibeCServerInputEvent> VspServerRuntime::pop_input_event() noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    if (srv == 0) return std::nullopt;
    VibeCServerInputEvent ev {};
    return (vibe_server_pop_input_event(srv, &ev) > 0) ? std::optional {ev} : std::nullopt;
  }

  std::optional<VibeCServerGamepadEvent> VspServerRuntime::pop_gamepad_event() noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    const auto fn = detail::Phase2ExtFfiTable::instance().pop_gamepad;
    if (srv == 0 || fn == nullptr) return std::nullopt;
    VibeCServerGamepadEvent ev {};
    return (fn(srv, &ev) > 0) ? std::optional {ev} : std::nullopt;
  }

  std::optional<VibeCReconfigureEvent> VspServerRuntime::pop_reconfigure_event() noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    const auto fn = detail::Phase2ExtFfiTable::instance().pop_reconfigure;
    if (srv == 0 || fn == nullptr) return std::nullopt;
    VibeCReconfigureEvent ev {};
    return (fn(srv, &ev) > 0) ? std::optional {ev} : std::nullopt;
  }

  std::optional<bool> VspServerRuntime::pop_privacy_curtain_event() noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    const auto fn = detail::Phase2ExtFfiTable::instance().pop_privacy_curtain;
    if (srv == 0 || fn == nullptr) return std::nullopt;
    uint8_t enabled = 0U;
    return (fn(srv, &enabled) > 0) ? std::optional<bool>(enabled != 0U) : std::nullopt;
  }

  bool VspServerRuntime::is_privacy_screen_locked() const noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    const auto fn = detail::Phase2ExtFfiTable::instance().is_privacy_screen_locked;
    return (srv != 0 && fn != nullptr) && (fn(srv) > 0);
  }

  void VspServerRuntime::clear_privacy_screen_lock() noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    const auto fn = detail::Phase2ExtFfiTable::instance().clear_privacy_screen_lock;
    if (srv != 0 && fn != nullptr) {
      (void) fn(srv);
    }
  }

  bool VspServerRuntime::push_cursor_shape(
    uint64_t shape_hash, uint32_t standard_kind, bool visible,
    uint32_t width, uint32_t height, int32_t hotspot_x, int32_t hotspot_y,
    const uint8_t *rgba_ptr, std::size_t rgba_len
  ) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    const auto fn = detail::Phase2ExtFfiTable::instance().push_cursor_shape;
    if (srv == 0 || fn == nullptr) return false;
    return fn(srv, shape_hash, standard_kind, visible, width, height, hotspot_x, hotspot_y, rgba_ptr, rgba_len) == 0;
  }

  std::optional<KeyStateSyncPacket> VspServerRuntime::pop_key_sync() noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    if (srv == 0) return std::nullopt;
    VibeCKeyStateSync meta {};
    std::array<uint32_t, 64> stack_vks {};
    int rc = vibe_server_pop_key_sync(srv, &meta, stack_vks.data(), stack_vks.size());
    if (rc > 0) {
      const std::size_t count = (std::min)(static_cast<std::size_t>(meta.pressed_vk_count), stack_vks.size());
      KeyStateSyncPacket pkt {meta, {}};
      pkt.meta.pressed_vk_count = static_cast<uint32_t>(count);
      pkt.pressed_vk_codes.assign(stack_vks.data(), stack_vks.data() + count);
      return pkt;
    }
    if (rc == VIBE_ERR_ENOSPC) {
      std::vector<uint32_t> heap_vks(512U, 0U);
      if (vibe_server_pop_key_sync(srv, &meta, heap_vks.data(), heap_vks.size()) > 0) {
        const std::size_t count = (std::min)(static_cast<std::size_t>(meta.pressed_vk_count), heap_vks.size());
        heap_vks.resize(count);
        KeyStateSyncPacket pkt {meta, std::move(heap_vks)};
        pkt.meta.pressed_vk_count = static_cast<uint32_t>(count);
        return pkt;
      }
    }
    return std::nullopt;
  }

  std::optional<TouchFramePacket> VspServerRuntime::pop_touch_frame() noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    if (srv == 0) return std::nullopt;
    VibeCTouchFrameInfo info {};
    std::array<VibeCTouchContact, VSP_MAX_TOUCH_CONTACTS_PER_FRAME> stack_contacts {};
    if (vibe_server_pop_touch_frame(srv, &info, stack_contacts.data(), stack_contacts.size()) > 0) {
      const std::size_t count = (std::min)(static_cast<std::size_t>(info.contact_count), stack_contacts.size());
      TouchFramePacket pkt {info, {}};
      pkt.info.contact_count = static_cast<uint32_t>(count);
      pkt.contacts.assign(stack_contacts.data(), stack_contacts.data() + count);
      return pkt;
    }
    return std::nullopt;
  }

  std::optional<ImeEventPacket> VspServerRuntime::pop_ime_event_unlocked(uint64_t srv) noexcept {
    if (srv == 0) return std::nullopt;
    VibeCImeEvent meta {};
    char *raw_utf8 = nullptr;
    if (vibe_server_pop_ime_event(srv, &meta, &raw_utf8) <= 0) {
      if (raw_utf8 != nullptr) vibe_free_string(raw_utf8);
      return std::nullopt;
    }
    ImeEventPacket pkt {meta, {}};
    if (raw_utf8 != nullptr) {
      pkt.text_utf8.assign(raw_utf8);
      vibe_free_string(raw_utf8);
    }
    return pkt;
  }

  std::optional<ImeEventPacket> VspServerRuntime::pop_ime_event() noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    return pop_ime_event_unlocked(server_handle_.load(std::memory_order_acquire));
  }

  void VspServerRuntime::publish_presence_change(uint32_t event_kind) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    if (const uint64_t srv = server_handle_.load(std::memory_order_acquire); srv != 0) {
      vibe_server_publish_presence(srv, event_kind);
    }
  }

  bool VspServerRuntime::is_wire_observability_enabled() const noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    return srv != 0 && vibe_server_is_wire_observability_enabled(srv) != 0;
  }

  bool VspServerRuntime::set_observability(bool enable_wire_timestamps, uint32_t sample_interval_frames) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    if (srv == 0) return false;
    const bool ok =
      vibe_server_set_observability(srv, enable_wire_timestamps ? 1 : 0, sample_interval_frames) == 0;
    if (ok) {
      vibe::telemetry::HostObservabilityGate::instance().configure(enable_wire_timestamps, sample_interval_frames);
    }
    return ok;
  }

  bool VspServerRuntime::set_encoder_ltr_slots(uint8_t max_ltr_slots) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    return srv != 0 && vibe_server_set_encoder_ltr_slots(srv, max_ltr_slots) == 0;
  }

  int VspServerRuntime::send_video_frame_packetized(
    uint8_t track_id, uint32_t frame_id, uint8_t frame_flags, uint8_t fec_pct,
    const uint8_t *frame_ptr, std::size_t frame_len
  ) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    return srv != 0
             ? vibe_server_send_video_frame_packetized(srv, track_id, frame_id, frame_flags, fec_pct, frame_ptr, frame_len)
             : -1;
  }

  int VspServerRuntime::send_video_frame_packetized_ex(
    uint8_t track_id, uint32_t frame_id, uint8_t frame_flags, std::optional<uint8_t> explicit_ref_slot,
    uint8_t fec_pct, uint8_t min_parity_shards, const uint8_t *frame_ptr, std::size_t frame_len,
    const vibe::telemetry::HostFrameStageTimings *stage_timings
  ) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    if (srv == 0) return -1;
    const bool sampled = stage_timings != nullptr && stage_timings->sampled;
    return vibe_server_send_video_frame_packetized_ex(
      srv, track_id, frame_id, frame_flags,
      explicit_ref_slot.has_value() ? 1U : 0U, explicit_ref_slot.value_or(0U),
      fec_pct, min_parity_shards,
      sampled ? stage_timings->capture_dur_us : 0U,
      sampled ? stage_timings->encode_queue_us : 0U,
      sampled ? stage_timings->encode_dur_us : 0U,
      sampled ? stage_timings->pacer_hold_us : 0U,
      frame_ptr, frame_len
    );
  }

  int VspServerRuntime::send_video_frame_packetized_ltr(
    uint8_t track_id, uint32_t frame_id, uint8_t frame_flags,
    std::optional<uint8_t> explicit_mark_slot, std::optional<uint8_t> explicit_ref_slot,
    uint8_t fec_pct, uint8_t min_parity_shards, const uint8_t *frame_ptr, std::size_t frame_len,
    const vibe::telemetry::HostFrameStageTimings *stage_timings
  ) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    if (srv == 0) return -1;
    const bool sampled = stage_timings != nullptr && stage_timings->sampled;
    return vibe_server_send_video_frame_packetized_ltr(
      srv, track_id, frame_id, frame_flags,
      explicit_mark_slot.has_value() ? 1U : 0U, explicit_mark_slot.value_or(0U),
      explicit_ref_slot.has_value() ? 1U : 0U, explicit_ref_slot.value_or(0U),
      fec_pct, min_parity_shards,
      sampled ? stage_timings->capture_dur_us : 0U,
      sampled ? stage_timings->encode_queue_us : 0U,
      sampled ? stage_timings->encode_dur_us : 0U,
      sampled ? stage_timings->pacer_hold_us : 0U,
      frame_ptr, frame_len
    );
  }

  int VspServerRuntime::send_video_datagram_shard(
    uint32_t frame_id, uint16_t shard_idx, uint16_t data_shards, uint8_t flags, bool mark_as_ltr,
    const uint8_t *payload, std::size_t len, const vibe::telemetry::HostFrameStageTimings *stage_timings
  ) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    if (srv == 0) return -1;
    if (stage_timings != nullptr && stage_timings->sampled) {
      return vibe_server_send_video_shard_timed(
        srv, frame_id, shard_idx, data_shards, flags, mark_as_ltr ? 1 : 0,
        stage_timings->capture_dur_us, stage_timings->encode_queue_us,
        stage_timings->encode_dur_us, stage_timings->pacer_hold_us, payload, len
      );
    }
    return vibe_server_send_video_shard(
      srv, frame_id, shard_idx, data_shards, flags, mark_as_ltr ? 1 : 0, payload, len
    );
  }

  int64_t VspServerRuntime::send_spatial_audio_frame(
    uint16_t channels_mask, uint16_t rms_energy_q15, uint32_t frame_duration_us,
    int16_t azimuth_cdeg, int16_t elevation_cdeg, bool has_spatial_object,
    const uint8_t *opus_payload, std::size_t opus_len
  ) noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    return srv != 0 ? vibe_server_send_audio_spatial(
                        srv, channels_mask, rms_energy_q15, frame_duration_us,
                        azimuth_cdeg, elevation_cdeg, has_spatial_object ? 1 : 0, opus_payload, opus_len
                      )
                    : -1;
  }

  std::optional<UplinkMicPacket> VspServerRuntime::pop_uplink_mic_unlocked(uint64_t srv) noexcept {
    if (srv == 0) return std::nullopt;
    const auto session = vibe_server_mic_uplink_session(srv);
    if (!session) return std::nullopt;
    VibeCUplinkMicInfo info {};
    std::array<uint8_t, 2048> stack_opus {};
    int rc = vibe_server_pop_uplink_mic(srv, &info, stack_opus.data(), stack_opus.size());
    if (rc > 0) {
      const std::size_t actual_len = (std::min)(static_cast<std::size_t>(info.opus_len), stack_opus.size());
      if (session != vibe_server_mic_uplink_session(srv)) return std::nullopt;
      UplinkMicPacket out {info, {}, session};
      out.info.opus_len = static_cast<uint32_t>(actual_len);
      out.opus_payload.assign(stack_opus.data(), stack_opus.data() + actual_len);
      return out;
    }
    if (rc == VIBE_ERR_ENOSPC) {
      std::vector<uint8_t> large_buf(65536U, 0U);
      if (vibe_server_pop_uplink_mic(srv, &info, large_buf.data(), large_buf.size()) > 0) {
        const std::size_t actual_len = (std::min)(static_cast<std::size_t>(info.opus_len), large_buf.size());
        large_buf.resize(actual_len);
        if (session != vibe_server_mic_uplink_session(srv)) return std::nullopt;
        UplinkMicPacket out {info, std::move(large_buf), session};
        out.info.opus_len = static_cast<uint32_t>(actual_len);
        return out;
      }
    }
    return std::nullopt;
  }

  std::optional<UplinkMicPacket> VspServerRuntime::pop_uplink_mic() noexcept {
    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    return pop_uplink_mic_unlocked(server_handle_.load(std::memory_order_acquire));
  }

  std::optional<VibeCUplinkMicInfo> VspServerRuntime::pop_uplink_mic_info() noexcept {
    auto pkt = pop_uplink_mic();
    return pkt.has_value() ? std::optional<VibeCUplinkMicInfo>(pkt->info) : std::nullopt;
  }

  vibe::abr::EncoderReconfigureDirective VspServerRuntime::tick(
    uint64_t now_us,
    const UnicodeInjectCallback &on_ime_utf8,
    const UplinkMicCallback &on_uplink_mic,
    const UplinkMicPacketCallback &on_uplink_mic_packet
  ) {
    std::array<std::string, 8> pending_ime_commits {};
    std::size_t pending_ime_count = 0;
    std::vector<UplinkMicPacket> pending_mic_packets;
    vibe::abr::EncoderReconfigureDirective directive {};

    std::shared_lock<std::shared_mutex> slock(ffi_rw_mutex_);
    const uint64_t srv = server_handle_.load(std::memory_order_acquire);
    if (srv == 0) return {};

    uint64_t prev_sync = last_easytier_sync_us_.load(std::memory_order_relaxed);
    const uint64_t stamp = (now_us == 0) ? 1ULL : now_us;
    if (prev_sync == 0 || stamp < prev_sync ||
        (stamp - prev_sync) >= policy::kEasyTierSnapshotSyncIntervalUs) {
      if (last_easytier_sync_us_.compare_exchange_strong(prev_sync, stamp, std::memory_order_relaxed)) {
      #ifdef VIBE_WITH_EASYTIER_FFI
        const uint64_t pipe_h = vibe::easytier::EasyTierHostRuntime::instance().active_pipe_handle();
        const uint64_t prev_pipe = bound_pipe_handle_.exchange(pipe_h, std::memory_order_acq_rel);
        if (pipe_h != prev_pipe) {
          easytier_pipe_bind_vsp_server(srv, pipe_h);
        }
      #endif
        const int route = vibe_server_active_route_cost(srv);
        // Only update when an active streaming session exists (`route >= 0`) or tunnel classification
        // is pending (`route == -2 -> 2`). Never overwrite `relay_breaker` to `0` while idle (`-1`).
        if (route == -2 || route >= 0) {
          vibe_server_update_route_cost(srv, static_cast<uint8_t>(route == -2 ? 2 : route));
        }
      }
    }

    const int raw_stride = vibe_server_is_wire_observability_enabled(srv);
    const bool wire_obs = raw_stride > 0;
    const uint32_t stride = wire_obs ? static_cast<uint32_t>(raw_stride) : 1U;
    auto &gate = vibe::telemetry::HostObservabilityGate::instance();
    if (wire_obs != gate.is_enabled() || (wire_obs && stride != gate.sample_interval())) {
      gate.configure(wire_obs, stride);
    }

    if (on_ime_utf8) {
      for (std::size_t i = 0; i < pending_ime_commits.size(); ++i) {
        auto ime_opt = pop_ime_event_unlocked(srv);
        if (!ime_opt.has_value()) break;
        if (ime_opt->meta.action == VSP_IME_ACTION_COMMIT_UTF8 && !ime_opt->text_utf8.empty()) {
          pending_ime_commits[pending_ime_count++] = std::move(ime_opt->text_utf8);
        }
      }
    }

    if (on_uplink_mic || on_uplink_mic_packet) {
      for (int i = 0; i < 16; ++i) {
        auto mic_opt = pop_uplink_mic_unlocked(srv);
        if (!mic_opt.has_value()) break;
        pending_mic_packets.push_back(std::move(*mic_opt));
      }
    }

    VibeCAbrDecision raw_dec {};
    if (vibe_server_poll_abr_decision(srv, &raw_dec) == 0) {
      latest_fec_pct_.store(raw_dec.recommended_fec_pct, std::memory_order_relaxed);
      abr_coordinator_.set_target_max_bitrate(raw_dec.target_max_bitrate_kbps);
      directive = abr_coordinator_.evaluate(raw_dec, now_us);
    }

    slock.unlock();

    for (std::size_t i = 0; i < pending_ime_count; ++i) {
      on_ime_utf8(pending_ime_commits[i]);
    }
    for (const auto &mic_pkt : pending_mic_packets) {
      if (on_uplink_mic_packet) on_uplink_mic_packet(mic_pkt);
      if (on_uplink_mic) on_uplink_mic(mic_pkt.info);
    }
    return directive;
  }

#else  // !VIBE_QUIC_FFI_AVAILABLE

  bool VspServerRuntime::start_gateway_port_mapper(uint16_t, uint32_t) noexcept { return false; }
  bool VspServerRuntime::stop_gateway_port_mapper() noexcept { return false; }
  bool VspServerRuntime::set_manual_wan_endpoint(const std::string &, uint16_t, uint16_t) noexcept { return false; }
  std::string VspServerRuntime::query_mapped_wan_endpoint() noexcept { return {}; }
  bool VspServerRuntime::start(bool) { return false; }
  void VspServerRuntime::stop() noexcept {
    server_handle_.store(0, std::memory_order_release);
    identity_handle_ = 0;
  }
  bool VspServerRuntime::authorize_ed25519_key(const std::string &, uint32_t) noexcept { return false; }
  bool VspServerRuntime::clear_authorized_ed25519_keys() noexcept { return false; }
  bool VspServerRuntime::arm_enrollment_token(const std::string &) noexcept { return false; }
  std::optional<std::string> VspServerRuntime::arm_one_time_enrollment_uri(const std::string &) noexcept { return std::nullopt; }
  void VspServerRuntime::update_peer_route_cost(uint8_t) noexcept {}
  void VspServerRuntime::set_desktop_idle(bool) noexcept {}
  uint32_t VspServerRuntime::relay_dropped_video_shards() const noexcept { return 0; }
  uint32_t VspServerRuntime::active_client_permissions() const noexcept { return 0; }
  ActiveClientEd25519Status VspServerRuntime::query_active_client_ed25519() const noexcept { return {}; }
  std::pair<int32_t, int32_t> VspServerRuntime::latest_pointer_delta() const noexcept { return {0, 0}; }
  std::pair<int32_t, int32_t> VspServerRuntime::take_pointer_delta_track(uint8_t) const noexcept { return {0, 0}; }
  std::optional<VibeCServerInputEvent> VspServerRuntime::pop_input_event() noexcept { return std::nullopt; }
  std::optional<VibeCServerGamepadEvent> VspServerRuntime::pop_gamepad_event() noexcept { return std::nullopt; }
  std::optional<VibeCReconfigureEvent> VspServerRuntime::pop_reconfigure_event() noexcept { return std::nullopt; }
  std::optional<bool> VspServerRuntime::pop_privacy_curtain_event() noexcept { return std::nullopt; }
  bool VspServerRuntime::push_cursor_shape(
    uint64_t, uint32_t, bool, uint32_t, uint32_t, int32_t, int32_t, const uint8_t *, std::size_t
  ) noexcept { return false; }
  std::optional<KeyStateSyncPacket> VspServerRuntime::pop_key_sync() noexcept { return std::nullopt; }
  std::optional<TouchFramePacket> VspServerRuntime::pop_touch_frame() noexcept { return std::nullopt; }
  std::optional<ImeEventPacket> VspServerRuntime::pop_ime_event_unlocked(uint64_t) noexcept { return std::nullopt; }
  std::optional<ImeEventPacket> VspServerRuntime::pop_ime_event() noexcept { return std::nullopt; }
  void VspServerRuntime::publish_presence_change(uint32_t) noexcept {}
  bool VspServerRuntime::is_wire_observability_enabled() const noexcept { return false; }
  bool VspServerRuntime::set_observability(bool, uint32_t) noexcept { return false; }
  bool VspServerRuntime::set_encoder_ltr_slots(uint8_t) noexcept { return false; }
  int VspServerRuntime::send_video_frame_packetized(uint8_t, uint32_t, uint8_t, uint8_t, const uint8_t *, std::size_t) noexcept { return -1; }
  int VspServerRuntime::send_video_frame_packetized_ex(
    uint8_t, uint32_t, uint8_t, std::optional<uint8_t>, uint8_t, uint8_t, const uint8_t *, std::size_t,
    const vibe::telemetry::HostFrameStageTimings *
  ) noexcept { return -1; }
  int VspServerRuntime::send_video_frame_packetized_ltr(
    uint8_t, uint32_t, uint8_t, std::optional<uint8_t>, std::optional<uint8_t>, uint8_t, uint8_t,
    const uint8_t *, std::size_t, const vibe::telemetry::HostFrameStageTimings *
  ) noexcept { return -1; }
  int VspServerRuntime::send_video_datagram_shard(
    uint32_t, uint16_t, uint16_t, uint8_t, bool, const uint8_t *, std::size_t, const vibe::telemetry::HostFrameStageTimings *
  ) noexcept { return -1; }
  int64_t VspServerRuntime::send_spatial_audio_frame(
    uint16_t, uint16_t, uint32_t, int16_t, int16_t, bool, const uint8_t *, std::size_t
  ) noexcept { return -1; }
  std::optional<UplinkMicPacket> VspServerRuntime::pop_uplink_mic_unlocked(uint64_t) noexcept { return std::nullopt; }
  std::optional<UplinkMicPacket> VspServerRuntime::pop_uplink_mic() noexcept { return std::nullopt; }
  std::optional<VibeCUplinkMicInfo> VspServerRuntime::pop_uplink_mic_info() noexcept { return std::nullopt; }
  vibe::abr::EncoderReconfigureDirective VspServerRuntime::tick(
    uint64_t, const UnicodeInjectCallback &, const UplinkMicCallback &, const UplinkMicPacketCallback &
  ) { return {}; }

#endif  // VIBE_QUIC_FFI_AVAILABLE

}  // namespace vibe::quic
