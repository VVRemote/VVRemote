// Native I/O for VspLocalIpcServer. Each worker owns one connection, including
// its in-flight buffers. Only the shutdown signal is shared across workers.
#pragma once

#include "vsp_local_ipc_server.h"

#include <array>
#include <chrono>
#include <cstring>
#include <filesystem>

#if defined(_WIN32)
  #include <sddl.h>
#else
  #include <cerrno>
  #include <fcntl.h>
  #include <poll.h>
  #include <sys/socket.h>
  #include <sys/stat.h>
  #include <sys/un.h>
  #include <unistd.h>
#endif

namespace vibe::local_ipc {

  struct VspLocalIpcServer::Io {
    using Clock = std::chrono::steady_clock;
    using Deadline = Clock::time_point;
    // Bound frame transfer time independently of potentially slow backend work.
    static constexpr auto frame_timeout = std::chrono::seconds(5);

    struct Slot {
      std::thread worker;
#if defined(_WIN32)
      HANDLE client = INVALID_HANDLE_VALUE;
      HANDLE ready = nullptr;
#else
      int client = -1;
#endif
    };

    std::array<Slot, 4> slots {};

    static int remaining_ms(Deadline deadline) noexcept {
      if (deadline == Deadline::max()) {
        return -1;
      }
      const auto left = std::chrono::ceil<std::chrono::milliseconds>(deadline - Clock::now()).count();
      return left > 0 ? static_cast<int>(left) : 0;
    }

#if defined(_WIN32)
    HANDLE stopping = nullptr;

    ~Io() {
      for (auto &slot : slots) {
        if (slot.client != INVALID_HANDLE_VALUE) {
          CloseHandle(slot.client);
        }
        if (slot.ready) {
          CloseHandle(slot.ready);
        }
      }
      if (stopping) {
        CloseHandle(stopping);
      }
    }

    bool open(const std::string &path) {
      stopping = CreateEventW(nullptr, TRUE, FALSE, nullptr);
      if (!stopping) {
        return false;
      }
      const std::wstring wpath(path.begin(), path.end());
      std::wstring sddl = L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";
      HANDLE tok = nullptr;
      if (OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &tok)) {
        DWORD need = 0;
        GetTokenInformation(tok, TokenUser, nullptr, 0, &need);
        if (need > 0) {
          std::vector<uint8_t> buf(need);
          if (GetTokenInformation(tok, TokenUser, buf.data(), need, &need)) {
            LPWSTR sid_str = nullptr;
            const auto *tu = reinterpret_cast<const TOKEN_USER *>(buf.data());
            if (ConvertSidToStringSidW(tu->User.Sid, &sid_str) && sid_str != nullptr) {
              sddl += L"(A;;GA;;;" + std::wstring(sid_str) + L")";
              LocalFree(sid_str);
            }
          }
        }
        CloseHandle(tok);
      }

      PSECURITY_DESCRIPTOR sd = nullptr;
      if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.c_str(), SDDL_REVISION_1, &sd, nullptr)) {
        return false;
      }
      SECURITY_ATTRIBUTES sa {};
      sa.nLength = sizeof(sa);
      sa.lpSecurityDescriptor = sd;
      sa.bInheritHandle = FALSE;
      bool ok = true;
      for (auto &slot : slots) {
        slot.ready = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        DWORD mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if (&slot == &slots.front()) {
          mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        slot.client = CreateNamedPipeW(wpath.c_str(), mode, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, static_cast<DWORD>(slots.size()), 65536, 65536, 0, &sa);
        if (!slot.ready || slot.client == INVALID_HANDLE_VALUE) {
          ok = false;
          break;
        }
      }
      LocalFree(sd);
      return ok;
    }

    void interrupt() noexcept {
      SetEvent(stopping);
    }

    bool finish_pending(Slot &slot, OVERLAPPED &op, DWORD &n, Deadline deadline) noexcept {
      const HANDLE events[] {slot.ready, stopping};
      const auto timeout = static_cast<DWORD>(remaining_ms(deadline));
      if (WaitForMultipleObjects(2, events, FALSE, timeout) != WAIT_OBJECT_0) {
        // Cancellation is asynchronous. Retire the operation before reusing
        // this pipe or allowing OVERLAPPED and its buffer to leave scope.
        CancelIoEx(slot.client, &op);
        (void) GetOverlappedResult(slot.client, &op, &n, TRUE);
        return false;
      }
      return GetOverlappedResult(slot.client, &op, &n, FALSE) != FALSE;
    }

    bool connect(Slot &slot) noexcept {
      OVERLAPPED op {};
      op.hEvent = slot.ready;
      ResetEvent(slot.ready);
      if (ConnectNamedPipe(slot.client, &op)) {
        return true;
      }
      const DWORD err = GetLastError();
      DWORD n = 0;
      return err == ERROR_PIPE_CONNECTED ||
             (err == ERROR_IO_PENDING && finish_pending(slot, op, n, Deadline::max()));
    }

    void disconnect(Slot &slot, bool reuse) noexcept {
      // Disconnect discards unread bytes. During shutdown let CloseHandle
      // retire the pipe after join so a queued host.shutdown reply survives.
      if (reuse) {
        DisconnectNamedPipe(slot.client);
      }
    }

    bool transfer(Slot &slot, void *buffer, std::size_t len, bool writing, Deadline deadline) noexcept {
      auto *p = static_cast<uint8_t *>(buffer);
      while (len) {
        if (!remaining_ms(deadline)) {
          return false;
        }
        OVERLAPPED op {};
        op.hEvent = slot.ready;
        ResetEvent(slot.ready);
        DWORD n = 0;
        const auto size = static_cast<DWORD>(len);
        const BOOL done = writing ? WriteFile(slot.client, p, size, &n, &op) : ReadFile(slot.client, p, size, &n, &op);
        if (!done && (GetLastError() != ERROR_IO_PENDING || !finish_pending(slot, op, n, deadline))) {
          return false;
        }
        if (!n) {
          return false;
        }
        p += n;
        len -= n;
      }
      return true;
    }
#else
    int listener = -1;
    int wake[2] {-1, -1};
    std::mutex accept_mutex;
    std::string socket_path;

    ~Io() {
      if (wake[0] >= 0) {
        ::close(wake[0]);
      }
      if (wake[1] >= 0) {
        ::close(wake[1]);
      }
      if (listener >= 0) {
        ::close(listener);
      }
      if (!socket_path.empty()) {
        ::unlink(socket_path.c_str());
      }
    }

    bool open(const std::string &path) {
      sockaddr_un addr {};
      if (path.empty() || path.size() >= sizeof(addr.sun_path)) {
        return false;
      }
      const auto parent = std::filesystem::path(path).parent_path();
      std::error_code ec;
      std::filesystem::create_directories(parent, ec);

      struct stat st {};

      if (ec || ::lstat(parent.c_str(), &st) != 0 || !S_ISDIR(st.st_mode) ||
          st.st_uid != ::geteuid() || ::chmod(parent.c_str(), 0700) != 0) {
        return false;
      }

      if (::pipe(wake) != 0) {
        return false;
      }
      listener = ::socket(AF_UNIX, SOCK_STREAM, 0);
      if (listener < 0 || ::fcntl(listener, F_SETFL, O_NONBLOCK) == -1) {
        return false;
      }
      for (int fd : {listener, wake[0], wake[1]}) {
        if (::fcntl(fd, F_SETFD, FD_CLOEXEC) == -1) {
          return false;
        }
      }
      (void) ::fchmod(listener, 0600);
      addr.sun_family = AF_UNIX;
      std::memcpy(addr.sun_path, path.c_str(), path.size() + 1U);
      ::unlink(path.c_str());
      if (::bind(listener, reinterpret_cast<const sockaddr *>(&addr), sizeof(addr)) != 0) {
        return false;
      }
      socket_path = path;
      return ::chmod(path.c_str(), 0600) == 0 && ::listen(listener, 16) == 0;
    }

    void interrupt() noexcept {
      // All pollers observe the same EOF. No other thread closes a worker's
      // socket, so it cannot accidentally operate on a reused descriptor.
      ::close(wake[1]);
      wake[1] = -1;
    }

    bool wait_ready(int fd, short events, Deadline deadline) noexcept {
      pollfd fds[] {{wake[0], POLLIN, 0}, {fd, events, 0}};
      int result;
      do {
        result = ::poll(fds, 2, remaining_ms(deadline));
      } while (result < 0 && errno == EINTR);
      return result > 0 && !fds[0].revents && (fds[1].revents & events);
    }

    bool connect(Slot &slot) noexcept {
      // One accept waiter avoids waking all workers for a single connection.
      std::lock_guard lock(accept_mutex);
      if (!wait_ready(listener, POLLIN, Deadline::max())) {
        return false;
      }
      slot.client = ::accept(listener, nullptr, nullptr);
      if (slot.client < 0 || ::fcntl(slot.client, F_SETFD, FD_CLOEXEC) == -1) {
        return false;
      }
  #if defined(SO_NOSIGPIPE)
      int enabled = 1;
      if (::setsockopt(slot.client, SOL_SOCKET, SO_NOSIGPIPE, &enabled, sizeof(enabled)) != 0) {
        return false;
      }
  #endif
      return true;
    }

    void disconnect(Slot &slot, bool /*reuse*/) noexcept {
      if (slot.client >= 0) {
        ::close(slot.client);
      }
      slot.client = -1;
    }

    bool transfer(Slot &slot, void *buffer, std::size_t len, bool writing, Deadline deadline) noexcept {
      auto *p = static_cast<uint8_t *>(buffer);
      int flags = MSG_DONTWAIT;
  #if defined(MSG_NOSIGNAL)
      flags |= MSG_NOSIGNAL;
  #endif
      while (len) {
        if (!remaining_ms(deadline)) {
          return false;
        }
        const auto n = writing ? ::send(slot.client, p, len, flags) : ::recv(slot.client, p, len, MSG_DONTWAIT);
        if (n < 0) {
          if (errno == EINTR) {
            continue;
          }
          if ((errno == EAGAIN || errno == EWOULDBLOCK) &&
              wait_ready(slot.client, writing ? POLLOUT : POLLIN, deadline)) {
            continue;
          }
          return false;
        }
        if (!n) {
          return false;
        }
        p += n;
        len -= static_cast<std::size_t>(n);
      }
      return true;
    }
#endif
  };

}  // namespace vibe::local_ipc
