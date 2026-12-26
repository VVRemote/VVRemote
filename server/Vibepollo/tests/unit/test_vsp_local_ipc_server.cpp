/**
 * @file tests/unit/test_vsp_local_ipc_server.cpp
 * @brief Live cross-platform unit & integration test for `L4` `VspLocalIpcServer`
 *        (`unified-desktop-ui-fusion-architecture.md` §5.1).
 *        Uses an `NDEBUG`-safe `VIBE_IPC_CHECK` macro so `-DCMAKE_BUILD_TYPE=Release` never strips
 *        socket/pipe I/O or assertion checks.
 */
#include <array>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <string>

#include "../../src/vibe_quic/vibe_quic_ffi.h"
#include "../../src/vsp_local_ipc_server.h"

#if defined(_WIN32)
  #include <windows.h>
#else
  #include <sys/socket.h>
  #include <sys/stat.h>
  #include <sys/un.h>
  #include <unistd.h>
#endif

#define VIBE_IPC_CHECK(cond)                                                                         \
  do {                                                                                               \
    if (!(cond)) {                                                                                   \
      std::cerr << "[FAIL] " << __FILE__ << ":" << __LINE__ << " check failed: " << #cond << "\n";   \
      std::abort();                                                                                  \
    }                                                                                                \
  } while (false)

namespace {

  nlohmann::json send_ipc_rpc_roundtrip(const std::string &endpoint, const nlohmann::json &req) {
    const std::string body = req.dump();
    const auto hdr = vibe::local_ipc::encode_frame_length_le(static_cast<uint32_t>(body.size()));

#if defined(_WIN32)
    const std::wstring wpath(endpoint.begin(), endpoint.end());
    HANDLE pipe = INVALID_HANDLE_VALUE;
    for (int attempt = 0; attempt < 50; ++attempt) {
      pipe = CreateFileW(wpath.c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr, OPEN_EXISTING, 0, nullptr);
      if (pipe != INVALID_HANDLE_VALUE) {
        break;
      }
      Sleep(10);
    }
    VIBE_IPC_CHECK(pipe != INVALID_HANDLE_VALUE);
    DWORD written = 0;
    const BOOL wr_hdr_ok = WriteFile(pipe, hdr.data(), 4, &written, nullptr);
    VIBE_IPC_CHECK(wr_hdr_ok && written == 4);
    const BOOL wr_body_ok =
      WriteFile(pipe, body.data(), static_cast<DWORD>(body.size()), &written, nullptr);
    VIBE_IPC_CHECK(wr_body_ok && written == body.size());

    std::array<uint8_t, 4> resp_hdr {};
    DWORD got = 0;
    const BOOL rd_hdr_ok = ReadFile(pipe, resp_hdr.data(), 4, &got, nullptr);
    VIBE_IPC_CHECK(rd_hdr_ok && got == 4);
    const uint32_t resp_len = vibe::local_ipc::decode_frame_length_le(resp_hdr);
    VIBE_IPC_CHECK(vibe::local_ipc::is_valid_frame_length(resp_len));

    std::string resp_body(resp_len, '\0');
    DWORD off = 0;
    while (off < resp_len) {
      DWORD chunk = 0;
      const BOOL rd_ok = ReadFile(pipe, resp_body.data() + off, resp_len - off, &chunk, nullptr);
      VIBE_IPC_CHECK(rd_ok && chunk > 0);
      off += chunk;
    }
    CloseHandle(pipe);
    return nlohmann::json::parse(resp_body);
#else
    const int fd = ::socket(AF_UNIX, SOCK_STREAM, 0);
    VIBE_IPC_CHECK(fd >= 0);
    sockaddr_un addr {};
    addr.sun_family = AF_UNIX;
    VIBE_IPC_CHECK(endpoint.size() < sizeof(addr.sun_path));
    std::memcpy(addr.sun_path, endpoint.c_str(), endpoint.size() + 1U);

    const int conn_rc = ::connect(fd, reinterpret_cast<const sockaddr *>(&addr), sizeof(addr));
    VIBE_IPC_CHECK(conn_rc == 0);
    const ssize_t wr_hdr = ::write(fd, hdr.data(), 4);
    VIBE_IPC_CHECK(wr_hdr == 4);
    const ssize_t wr_body = ::write(fd, body.data(), body.size());
    VIBE_IPC_CHECK(wr_body == static_cast<ssize_t>(body.size()));

    std::array<uint8_t, 4> resp_hdr {};
    const ssize_t rd_hdr = ::read(fd, resp_hdr.data(), 4);
    VIBE_IPC_CHECK(rd_hdr == 4);
    const uint32_t resp_len = vibe::local_ipc::decode_frame_length_le(resp_hdr);
    VIBE_IPC_CHECK(vibe::local_ipc::is_valid_frame_length(resp_len));

    std::string resp_body(resp_len, '\0');
    std::size_t off = 0;
    while (off < resp_len) {
      const ssize_t n = ::read(fd, resp_body.data() + off, resp_len - off);
      VIBE_IPC_CHECK(n > 0);
      off += static_cast<std::size_t>(n);
    }
    ::close(fd);
    return nlohmann::json::parse(resp_body);
#endif
  }

}  // namespace

int main() {
  using namespace vibe::local_ipc;

#if defined(_WIN32)
  const std::string endpoint =
    "\\\\.\\pipe\\vibepollo_local_ctrl_test_" + std::to_string(GetCurrentProcessId());
#else
  const std::string test_dir = "/tmp/vibepollo-ipc-test-" + std::to_string(::getpid());
  const std::string endpoint = test_dir + "/ctrl.sock";
#endif

  LocalIpcServerOptions opts;
  opts.endpoint_path = endpoint;
  opts.verify_windows_peer_image_name = true;
  opts.allow_same_executable_peer_for_tests = true;

  VspLocalIpcServer server(make_coordinator_local_ipc_backend(), opts);
  const bool started = server.start();
  VIBE_IPC_CHECK(started);
  VIBE_IPC_CHECK(server.is_running());

#if !defined(_WIN32)
  struct stat dir_st {};
  struct stat sock_st {};
  const int lstat_dir_rc = ::lstat(test_dir.c_str(), &dir_st);
  const int lstat_sock_rc = ::lstat(endpoint.c_str(), &sock_st);
  VIBE_IPC_CHECK(lstat_dir_rc == 0 && (dir_st.st_mode & 0777) == 0700);
  VIBE_IPC_CHECK(lstat_sock_rc == 0 && (sock_st.st_mode & 0777) == 0600);
#endif

  // 1. Ping & Initial Host Status
  {
    const auto pong = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"}, {"id", 1}, {"method", "host.ping"}, {"params", nlohmann::json::object()}
    });
    VIBE_IPC_CHECK(pong["result"]["pong"] == true);

    const auto st = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"}, {"id", 2}, {"method", "host.get_status"}
    });
    VIBE_IPC_CHECK(st["result"]["host_enabled"] == true);
    VIBE_IPC_CHECK(st["result"]["quic_bound_port"] == 47999);
    VIBE_IPC_CHECK(st["result"]["host_ed25519_pubkey_hex"].get<std::string>().size() == 64U);
  }

  // 2. Full Config Read + Port Clamping on Save
  {
    const auto saved = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"},
      {"id", 3},
      {"method", "host.save_config"},
      {"params", {
        {"vsp_quic_port", 80},
        {"easytier_listener_port", 65535},
        {"vsp_vdd_disconnect_grace_sec", 99999},
        {"sunshine_name", "Studio-Workstation"}
      }},
    });
    VIBE_IPC_CHECK(saved["result"]["vsp_quic_port"] == 1024);
    VIBE_IPC_CHECK(saved["result"]["easytier_listener_port"] == 65534);
    VIBE_IPC_CHECK(saved["result"]["vsp_vdd_disconnect_grace_sec"] == 3600);
    VIBE_IPC_CHECK(saved["result"]["sunshine_name"] == "Studio-Workstation");
  }

  // 3. CPace Pairing Ticket + Ed25519 Permission Matrix (`0xBF` default vs `0xFF` `+admin`)
  {
    const auto pair_resp = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"},
      {"id", 4},
      {"method", "host.arm_pairing"},
      {"params", {{"high_entropy_qr", true}, {"host_hint", "192.168.1.50:47999"}}},
    });
    VIBE_IPC_CHECK(pair_resp["result"]["short_pin"].get<std::string>().size() == 6U);
    VIBE_IPC_CHECK(pair_resp["result"]["enrollment_uri"].get<std::string>().starts_with("vsp://pair?host=192.168.1.50:47999&fp="));

    const std::string client_fp(64U, 'a');
    const auto perm_default = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"},
      {"id", 5},
      {"method", "host.update_client_permissions"},
      {"params", {{"ed25519_pubkey_hex", client_fp}, {"permissions_mask", VSP_PERM_ALL_DEFAULT}}},
    });
    VIBE_IPC_CHECK(perm_default["result"]["permissions_mask"] == 0xBFU);

    const auto legacy_mask = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"},
      {"id", 6},
      {"method", "host.update_client_permissions"},
      {"params", {{"ed25519_pubkey_hex", client_fp}, {"permissions_mask", VSP_PERM_ALL_DEFAULT | VSP_PERM_RESERVED}}},
    });
    VIBE_IPC_CHECK(legacy_mask["result"]["permissions_mask"] == VSP_PERM_ALL_DEFAULT);

    const auto list_resp = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"}, {"id", 7}, {"method", "host.list_clients"}
    });
    VIBE_IPC_CHECK(list_resp["result"]["clients"].size() == 1U);
  }

  // 4. Active Session Controls
  {
    const auto curtain_on = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"}, {"id", 8}, {"method", "host.set_privacy_curtain"}, {"params", {{"enabled", true}}}
    });
    VIBE_IPC_CHECK(curtain_on["result"]["enabled"] == true);

    const auto pause_on = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"}, {"id", 9}, {"method", "host.set_pause_input"}, {"params", {{"paused", true}}}
    });
    VIBE_IPC_CHECK(pause_on["result"]["paused"] == true);

    const auto kicked = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"}, {"id", 10}, {"method", "host.kick_session"}, {"params", {{"reason", "tray_disconnect"}}}
    });
    VIBE_IPC_CHECK(kicked["result"]["kicked"] == true);

    const auto add_app = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"},
      {"id", 11},
      {"method", "host.save_app"},
      {"params", {{"id", "blender-4"}, {"name", "Blender 4.3"}, {"cmd", "blender"}, {"force_hdr10", true}}},
    });
    VIBE_IPC_CHECK(add_app["result"]["id"] == "blender-4");

    const auto vdd_rec = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"}, {"id", 12}, {"method", "host.recover_virtual_display"}, {"params", {{"mode", "golden_snapshot"}}}
    });
    VIBE_IPC_CHECK(vdd_rec["result"]["recovered"] == true);
  }

#if defined(_WIN32)
  {
    LocalIpcServerOptions strict_opts;
    strict_opts.endpoint_path = endpoint + "_strict";
    strict_opts.verify_windows_peer_image_name = true;
    strict_opts.allow_same_executable_peer_for_tests = false;
    VspLocalIpcServer strict_srv(make_coordinator_local_ipc_backend(), strict_opts);
    const bool strict_started = strict_srv.start();
    VIBE_IPC_CHECK(strict_started);

    const std::wstring wstrict(strict_opts.endpoint_path.begin(), strict_opts.endpoint_path.end());
    HANDLE p = CreateFileW(wstrict.c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr, OPEN_EXISTING, 0, nullptr);
    if (p != INVALID_HANDLE_VALUE) {
      const std::string ping = R"({"jsonrpc":"2.0","id":99,"method":"host.ping"})";
      const auto hdr = encode_frame_length_le(static_cast<uint32_t>(ping.size()));
      DWORD wr = 0;
      WriteFile(p, hdr.data(), 4, &wr, nullptr);
      WriteFile(p, ping.data(), static_cast<DWORD>(ping.size()), &wr, nullptr);
      std::array<uint8_t, 4> rh {};
      DWORD rd = 0;
      const BOOL read_ok = ReadFile(p, rh.data(), 4, &rd, nullptr);
      VIBE_IPC_CHECK(!read_ok || rd == 0);
      CloseHandle(p);
    }
    strict_srv.stop();
  }
#endif

  server.stop();
#if !defined(_WIN32)
  std::error_code ec;
  std::filesystem::remove_all(test_dir, ec);
#endif
  std::cout << "[PASS] test_vsp_local_ipc_server: all non-TCP local IPC security & RPC checks passed.\n";
  return 0;
}
