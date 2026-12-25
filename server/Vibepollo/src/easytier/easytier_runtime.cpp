/**
 * @file src/easytier/easytier_runtime.cpp
 * @brief Thread-safe EasyTier v2.7.2 Route A+ Raw-Frame Capability Pipe runtime implementation (< 225 lines).
 *
 * Concurrency & Ownership Invariants:
 *  - All mutations of `pipe_handle_`, `active_pipe_json_`, and `active_digest_` serialize under `mutex_`.
 *  - Make-before-break reload: on a config change, `easytier_pipe_validate_json` and
 *    `easytier_pipe_start_json` bring up the replacement pipe handle before stopping the previous
 *    handle, and `VspServerRuntime::tick()` atomically swaps the bound pipe handle via
 *    `easytier_pipe_bind_vsp_server(srv, new_pipe_handle)` on its next `250 ms` sync cycle.
 *  - Every Rust-allocated C string returned by `get_error_msg` or `easytier_pipe_status_json` is
 *    copied into `std::string` and immediately freed via `free_string()` before releasing `mutex_`.
 */
#include "easytier_runtime.h"

#include <iomanip>
#include <sstream>

#include "../vibe_quic/vibe_quic_ffi.h"
#include "easytier_ffi.h"

namespace vibe::easytier {

  EasyTierHostRuntime &EasyTierHostRuntime::instance() {
    static EasyTierHostRuntime inst;
    return inst;
  }

  std::string EasyTierHostRuntime::fnv1a_64_hex(std::string_view data) noexcept {
    uint64_t hash = 14695981039346656037ULL;
    for (unsigned char b : data) {
      hash ^= static_cast<uint64_t>(b);
      hash *= 1099511628211ULL;
    }
    std::ostringstream os;
    os << std::hex << std::setw(16) << std::setfill('0') << hash;
    return os.str();
  }

  std::string EasyTierHostRuntime::pull_ffi_last_error() noexcept {
#ifdef VIBE_WITH_EASYTIER_FFI
    const char *raw_err = nullptr;
    get_error_msg(&raw_err);
    if (raw_err != nullptr) {
      std::string msg(raw_err);
      free_string(raw_err);
      return msg;
    }
#endif
    return {};
  }

  bool EasyTierHostRuntime::apply_or_reload(const EasyTierHostConfig &cfg) {
    std::scoped_lock lk(mutex_);
    active_cfg_ = cfg;
    const std::string_view trimmed_inst = policy::trim_ascii_sv(active_cfg_.instance_name);
    active_cfg_.instance_name =
      std::string(trimmed_inst.empty() ? policy::kDefaultEasyTierInstanceName : trimmed_inst);
    enabled_ = active_cfg_.enabled;

    if (!cfg.enabled) {
#ifdef VIBE_WITH_EASYTIER_FFI
      if (pipe_handle_ != 0) {
        easytier_pipe_stop(pipe_handle_);
      }
      if (running_) {
        retain_network_instance(nullptr, 0);
      }
#endif
      pipe_handle_ = 0;
      running_ = false;
      active_pipe_json_.clear();
      active_digest_.clear();
      last_error_.clear();
      return true;
    }

    std::string compile_err;
    auto compiled = EasyTierPipeSpecCompiler::compile_pipe_json(active_cfg_, &compile_err);
    if (!compiled.has_value()) {
      last_error_ = std::move(compile_err);
      return false;
    }

    const std::string new_digest = fnv1a_64_hex(*compiled);
    if (running_ && new_digest == active_digest_ && *compiled == active_pipe_json_) {
      return true;  // Idempotent hot-reload: zero P2P tunnel interruption.
    }

#ifdef VIBE_WITH_EASYTIER_FFI
    if (!diagnostics_initialized_) {
      init_native_diagnostics(1);
      diagnostics_initialized_ = true;
    }
    if (easytier_pipe_validate_json(compiled->c_str()) != 0) {
      last_error_ = pull_ffi_last_error();
      if (last_error_.empty()) {
        last_error_ = "EasyTier FFI easytier_pipe_validate_json rejected PeerPipeConfig JSON";
      }
      return false;
    }
    const int64_t new_handle = easytier_pipe_start_json(compiled->c_str());
    if (new_handle <= 0) {
      last_error_ = pull_ffi_last_error();
      if (last_error_.empty()) {
        last_error_ = "EasyTier FFI easytier_pipe_start_json failed";
      }
      running_ = false;
      pipe_handle_ = 0;
      return false;
    }
    if (pipe_handle_ != 0 && pipe_handle_ != static_cast<uint64_t>(new_handle)) {
      easytier_pipe_stop(pipe_handle_);
    }
    pipe_handle_ = static_cast<uint64_t>(new_handle);
    running_ = true;
    active_pipe_json_ = std::move(*compiled);
    active_digest_ = new_digest;
    last_error_.clear();
    return true;
#else
    active_pipe_json_ = std::move(*compiled);
    active_digest_ = new_digest;
    running_ = false;
    pipe_handle_ = 0;
    last_error_ = "Built without VIBE_WITH_EASYTIER_FFI static linkage";
    return true;
#endif
  }

  void EasyTierHostRuntime::stop() noexcept {
    std::scoped_lock lk(mutex_);
#ifdef VIBE_WITH_EASYTIER_FFI
    if (pipe_handle_ != 0) {
      easytier_pipe_stop(pipe_handle_);
    }
    if (running_) {
      retain_network_instance(nullptr, 0);
    }
#endif
    pipe_handle_ = 0;
    running_ = false;
    active_pipe_json_.clear();
    active_digest_.clear();
  }

  bool EasyTierHostRuntime::refresh_routes() noexcept {
    std::scoped_lock lk(mutex_);
    if (!running_) {
      return false;
    }
#ifdef VIBE_WITH_EASYTIER_FFI
    return refresh_network_routes() >= 0;
#else
    return false;
#endif
  }

  uint64_t EasyTierHostRuntime::active_pipe_handle() const noexcept {
    std::scoped_lock lk(mutex_);
    return pipe_handle_;
  }

  EasyTierRuntimeSnapshot EasyTierHostRuntime::snapshot() const {
    std::scoped_lock lk(mutex_);
    EasyTierRuntimeSnapshot snap;
#ifdef VIBE_WITH_EASYTIER_FFI
    snap.ffi_compiled_in = true;
#else
    snap.ffi_compiled_in = false;
#endif
    snap.enabled = enabled_;
    snap.running = running_;
    snap.pipe_handle = pipe_handle_;
    snap.instance_name = active_cfg_.instance_name;
    snap.mode = std::string(policy::kDefaultEasyTierDataPlaneMode);
    snap.need_p2p = active_cfg_.need_p2p;
    snap.enable_upnp = active_cfg_.enable_upnp;
    snap.sym_hole_punching = active_cfg_.sym_hole_punching;
    snap.listener_port = active_cfg_.listener_port;
    snap.vsp_quic_udp_port = active_cfg_.vsp_quic_udp_port;
    snap.active_pipe_digest = active_digest_;
    snap.last_error = last_error_;

#ifdef VIBE_WITH_EASYTIER_FFI
    if (running_ && pipe_handle_ != 0) {
      const char *status_raw = nullptr;
      if (easytier_pipe_status_json(pipe_handle_, &status_raw) == 0 && status_raw != nullptr) {
        snap.raw_network_info_json.assign(status_raw);
        free_string(status_raw);
      } else if (status_raw != nullptr) {
        free_string(status_raw);
      }
    }
#endif
    if (!snap.raw_network_info_json.empty()) {
      snap.min_peer_route_cost = parse_min_route_cost_from_json(snap.raw_network_info_json);
    }
    return snap;
  }

  uint8_t EasyTierHostRuntime::parse_min_route_cost_from_json(const std::string &raw_json) noexcept {
    if (raw_json.empty()) {
      return 0;
    }
    const int cost = vibe_parse_easytier_min_route_cost(raw_json.c_str());
    return cost > 0 ? static_cast<uint8_t>(cost) : 0U;
  }

}  // namespace vibe::easytier
