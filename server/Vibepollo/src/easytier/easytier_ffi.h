/**
 * @file src/easytier/easytier_ffi.h
 * @brief Minimal C-ABI FFI declarations for EasyTier v2.6.4 Route A+ Zero-NIC Raw-Frame
 *        Capability Pipe (`easytier-ffi`) (< 70 lines).
 *
 * Security & Data-Plane Contract:
 *  - **Zero Virtual NIC**: Legacy OS TUN/TAP (`set_tun_fd`), TOML network daemon (`run_network_instance`),
 *    and system DNS mutation (`set_system_dns_servers`) interfaces are intentionally excluded from
 *    Vibepollo's active FFI surface so the host daemon never creates virtual adapters or mutates OS routes.
 *  - **Sealed Port-Forward Side Doors**: `patch_port_forwards` is retained solely so unit/E2E audits can
 *    continuously assert that `easytier-ffi` rejects TCP/UDP port-forward side doors with `-2` (sealed).
 *  - **Stateless Synthetic ULA <-> `PeerId` Multiplexing**: `easytier_pipe_bind_vsp_server` attaches
 *    the Route A+ `PeerPacketPipe` directly to `vibe-quic-core`'s `QuinnAsyncUdpSocket` mux, mapping
 *    `fd56:5350:0100::/48` synthetic endpoints to authenticated 32-bit `PeerId` tunnels in user space.
 */
#pragma once

#include <cstddef>
#include <cstdint>

extern "C" {

#ifdef VIBE_WITH_EASYTIER_FFI
  // Diagnostics & FFI string ownership (`free_string` must release any non-null `out` buffer).
  int init_native_diagnostics(int min_level);
  void get_error_msg(const char **out);
  void free_string(const char *s);

  // Lifecycle & host NIC transition hooks.
  int retain_network_instance(const char *const *inst_names, std::size_t length);
  int refresh_network_routes();

  // Sealed port-forward guard (always returns `-2` under Route A+ capability isolation; tested in E2E).
  int patch_port_forwards(const char *inst_name, const char *rules_json);

  // Route A+ Zero-NIC Raw-Frame Capability Pipe C-ABI.
  int easytier_pipe_validate_json(const char *cfg_json);
  int64_t easytier_pipe_start_json(const char *cfg_json);
  int easytier_pipe_stop(uint64_t pipe_handle);
  int easytier_pipe_status_json(uint64_t pipe_handle, const char **out_json);
  int easytier_pipe_bind_vsp_server(uint64_t server_handle, uint64_t pipe_handle);
#endif

}  // extern "C"
