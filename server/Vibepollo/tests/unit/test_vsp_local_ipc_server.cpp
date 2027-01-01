/**
 * @file tests/unit/test_vsp_local_ipc_server.cpp
 * @brief Live cross-platform unit & integration test for `L4` `VspLocalIpcServer`
 *        (`unified-desktop-ui-fusion-architecture.md` §5.1).
 *        Uses an `NDEBUG`-safe `VIBE_IPC_CHECK` macro so `-DCMAKE_BUILD_TYPE=Release` never strips
 *        socket/pipe I/O or assertion checks.
 */
#include <array>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <future>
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

  class Peer {
  public:
    explicit Peer(const std::string &endpoint) {
#if defined(_WIN32)
      const std::wstring wpath(endpoint.begin(), endpoint.end());
      for (int attempt = 0; attempt < 50; ++attempt) {
        pipe_ = CreateFileW(wpath.c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr, OPEN_EXISTING, 0, nullptr);
        if (pipe_ != INVALID_HANDLE_VALUE) return;
        Sleep(10);
      }
      VIBE_IPC_CHECK(pipe_ != INVALID_HANDLE_VALUE);
#else
      fd_ = ::socket(AF_UNIX, SOCK_STREAM, 0);
      VIBE_IPC_CHECK(fd_ >= 0);
      sockaddr_un addr {};
      addr.sun_family = AF_UNIX;
      VIBE_IPC_CHECK(endpoint.size() < sizeof(addr.sun_path));
      std::memcpy(addr.sun_path, endpoint.c_str(), endpoint.size() + 1U);
      VIBE_IPC_CHECK(::connect(fd_, reinterpret_cast<const sockaddr *>(&addr), sizeof(addr)) == 0);
#endif
    }

    Peer(const Peer &) = delete;
    Peer &operator=(const Peer &) = delete;

    ~Peer() {
#if defined(_WIN32)
      CloseHandle(pipe_);
#else
      ::close(fd_);
#endif
    }

    void send(const void *data, std::size_t left) {
      auto p = static_cast<const char *>(data);
      while (left) {
#if defined(_WIN32)
        DWORD n = 0;
        VIBE_IPC_CHECK(WriteFile(pipe_, p, static_cast<DWORD>(left), &n, nullptr));
#else
        const auto n = ::write(fd_, p, left);
#endif
        VIBE_IPC_CHECK(n > 0);
        p += n;
        left -= static_cast<std::size_t>(n);
      }
    }

    nlohmann::json read_response() {
      std::array<uint8_t, 4> hdr {};
      read(hdr.data(), hdr.size());
      const auto len = vibe::local_ipc::decode_frame_length_le(hdr);
      VIBE_IPC_CHECK(vibe::local_ipc::is_valid_frame_length(len));
      std::string body(len, '\0');
      read(body.data(), body.size());
      return nlohmann::json::parse(body);
    }

    nlohmann::json exchange(const std::string &body) {
      const auto hdr = vibe::local_ipc::encode_frame_length_le(static_cast<uint32_t>(body.size()));
      send(hdr.data(), hdr.size());
      send(body.data(), body.size());
      return read_response();
    }

  private:
    void read(void *data, std::size_t left) {
      auto p = static_cast<char *>(data);
      while (left) {
#if defined(_WIN32)
        DWORD n = 0;
        VIBE_IPC_CHECK(ReadFile(pipe_, p, static_cast<DWORD>(left), &n, nullptr));
#else
        const auto n = ::read(fd_, p, left);
#endif
        VIBE_IPC_CHECK(n > 0);
        p += n;
        left -= static_cast<std::size_t>(n);
      }
    }

#if defined(_WIN32)
    HANDLE pipe_ = INVALID_HANDLE_VALUE;
#else
    int fd_ = -1;
#endif
  };

  nlohmann::json send_ipc_rpc_roundtrip(const std::string &endpoint, const nlohmann::json &req) {
    return Peer(endpoint).exchange(req.dump());
  }

  using namespace vibe::local_ipc;

  // Hold one real RPC inside the backend, independently of transport reads.
  struct BusyBackend final : IVspLocalHostControlBackend {
    std::promise<void> entered, resume;
    std::promise<void> stopping, acknowledge;

    bool request_graceful_shutdown() override {
      stopping.set_value();
      acknowledge.get_future().wait();
      return true;
    }

    nlohmann::json get_telemetry() override {
      entered.set_value();
      resume.get_future().wait();
      return {{"measured", true}};
    }
    nlohmann::json get_status() override { return {{"ready", true}}; }
    nlohmann::json get_config() override { return {}; }
    nlohmann::json set_host_enabled(bool) override { return {}; }
    nlohmann::json save_config(const nlohmann::json &) override { return {}; }
    ArmedPairingTicket arm_pairing(bool, const std::string &, const std::string &) override { return {}; }
    std::vector<PairedClientRecord> list_clients() override { return {}; }
    bool update_client_permissions(const std::string &, uint32_t) override { return false; }
    bool revoke_client(const std::string &) override { return false; }
    bool kick_active_session(const std::string &) override { return false; }
    bool set_pause_remote_input(bool) override { return false; }
    bool set_privacy_curtain(bool) override { return false; }
    std::vector<HostAppEntry> list_apps() override { return {}; }
    HostAppEntry save_app(const HostAppEntry &) override { return {}; }
    bool delete_app(const std::string &) override { return false; }
    nlohmann::json recover_virtual_display(const std::string &) override { return {}; }
  };

  void check_concurrent_rpc_and_stop(const LocalIpcServerOptions &opts) {
    using namespace std::chrono_literals;
    auto backend = std::make_shared<BusyBackend>();
    VspLocalIpcServer server(backend, opts);
    VIBE_IPC_CHECK(server.start() && server.start());
    auto slow = std::async(std::launch::async, [&] {
      return send_ipc_rpc_roundtrip(opts.endpoint_path, {
        {"jsonrpc", "2.0"}, {"id", 100}, {"method", "host.get_telemetry"}
      });
    });
    VIBE_IPC_CHECK(backend->entered.get_future().wait_for(2s) == std::future_status::ready);

    const std::string ping = R"({"jsonrpc":"2.0","id":101,"method":"host.ping"})";
    const auto hdr = encode_frame_length_le(static_cast<uint32_t>(ping.size()));
    {
      Peer half_header(opts.endpoint_path), half_body(opts.endpoint_path);
      half_header.send(hdr.data(), 2);
      half_body.send(hdr.data(), hdr.size());
      half_body.send(ping.data(), 7);
      // The fourth worker must still be able to serve status, then multiple
      // frames in order on the same connection, including one larger than 64 KiB.
      auto independent = std::async(std::launch::async, [&] {
        Peer peer(opts.endpoint_path);
        const auto status = peer.exchange(R"({"jsonrpc":"2.0","id":102,"method":"host.get_status"})");
        VIBE_IPC_CHECK(status["id"] == 102 && status["result"]["ready"] == true);
        VIBE_IPC_CHECK(peer.exchange("{{")["error"]["code"] == kRpcErrParseError);
        const std::string id(96000, 'x');
        const nlohmann::json req {{"jsonrpc", "2.0"}, {"id", id}, {"method", "host.ping"}};
        VIBE_IPC_CHECK(peer.exchange(req.dump())["id"] == id);
        VIBE_IPC_CHECK(peer.exchange(ping)["id"] == 101);
      });
      VIBE_IPC_CHECK(independent.wait_for(2s) == std::future_status::ready);
      independent.get();

      half_header.send(hdr.data() + 2, 2);
      half_header.send(ping.data(), ping.size());
      VIBE_IPC_CHECK(half_header.read_response()["id"] == 101);
      backend->resume.set_value();
      VIBE_IPC_CHECK(slow.wait_for(2s) == std::future_status::ready);
      VIBE_IPC_CHECK(slow.get()["result"]["measured"] == true);

      // One peer is now idle and another still owes its frame body. Stop
      // must join all workers without requiring either peer to disconnect.
      auto stopped = std::async(std::launch::async, [&] { server.stop(); });
      VIBE_IPC_CHECK(stopped.wait_for(2s) == std::future_status::ready);
      stopped.get();
      VIBE_IPC_CHECK(!server.is_running());
    }
    server.stop();
    VIBE_IPC_CHECK(server.start());
    Peer control(opts.endpoint_path);
    VIBE_IPC_CHECK(control.exchange(ping)["result"]["pong"] == true);
    // A shutdown callback may wake the daemon main thread before its reply
    // is written. Read that reply only after the daemon has joined the workers.
    const std::string shutdown = R"({"jsonrpc":"2.0","id":103,"method":"host.shutdown"})";
    const auto size = encode_frame_length_le(static_cast<uint32_t>(shutdown.size()));
    control.send(size.data(), size.size());
    control.send(shutdown.data(), shutdown.size());
    VIBE_IPC_CHECK(backend->stopping.get_future().wait_for(2s) == std::future_status::ready);
    auto stopped = std::async(std::launch::async, [&] { server.stop(); });
    const auto limit = std::chrono::steady_clock::now() + 2s;
    while (server.is_running() && std::chrono::steady_clock::now() < limit) std::this_thread::sleep_for(1ms);
    VIBE_IPC_CHECK(!server.is_running());
    backend->acknowledge.set_value();
    VIBE_IPC_CHECK(stopped.wait_for(2s) == std::future_status::ready);
    stopped.get();
    VIBE_IPC_CHECK(control.read_response()["result"]["shutting_down"] == true);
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
    for (const auto mask : {uint32_t(VSP_PERM_RESERVED), uint32_t(0xFFFFU)}) {
      const auto sanitized = send_ipc_rpc_roundtrip(endpoint, {
        {"jsonrpc", "2.0"}, {"id", 600 + mask}, {"method", "host.update_client_permissions"},
        {"params", {{"ed25519_pubkey_hex", client_fp}, {"permissions_mask", mask}}},
      });
      VIBE_IPC_CHECK(sanitized["result"]["permissions_mask"] == (mask & VSP_PERM_ALL_DEFAULT));
    }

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
    // This coordinator fixture has no OS display driver to verify a restoration.
    VIBE_IPC_CHECK(vdd_rec["result"]["supported"] == false);
    VIBE_IPC_CHECK(vdd_rec["result"]["recovered"] == false);
    VIBE_IPC_CHECK(vdd_rec["result"]["mode"] == "golden_snapshot");

    const auto win_list = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"}, {"id", 13}, {"method", "host.list_windows"}, {"params", nlohmann::json::object()}
    });
    VIBE_IPC_CHECK(win_list["result"]["ok"] == true);
    VIBE_IPC_CHECK(win_list["result"]["windows"].is_array());

    const auto win_cfg = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"},
      {"id", 14},
      {"method", "host.save_config"},
      {"params", {
        {"capture_target_mode", "window"},
        {"capture_window_hwnd", 4660},
        {"capture_window_title", "Visual Studio Code"}
      }},
    });
    VIBE_IPC_CHECK(win_cfg["result"]["capture_target_mode"] == "window");
    VIBE_IPC_CHECK(win_cfg["result"]["capture_window_hwnd"] == 4660);
    VIBE_IPC_CHECK(win_cfg["result"]["capture_window_title"] == "Visual Studio Code");

    const auto bad_mode_cfg = send_ipc_rpc_roundtrip(endpoint, {
      {"jsonrpc", "2.0"},
      {"id", 15},
      {"method", "host.save_config"},
      {"params", {{"capture_target_mode", "invalid_mode"}, {"capture_window_hwnd", -5}}},
    });
    VIBE_IPC_CHECK(bad_mode_cfg["result"]["capture_target_mode"] == "monitor");
    VIBE_IPC_CHECK(bad_mode_cfg["result"]["capture_window_hwnd"] == 0);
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
  check_concurrent_rpc_and_stop(opts);
#if !defined(_WIN32)
  std::error_code ec;
  std::filesystem::remove_all(test_dir, ec);
#endif
  std::cout << "[PASS] test_vsp_local_ipc_server: all non-TCP local IPC security & RPC checks passed.\n";
  return 0;
}
