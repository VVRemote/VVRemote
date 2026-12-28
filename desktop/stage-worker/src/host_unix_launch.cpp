#if !defined(_WIN32)
  #include "host_unix_launch.h"

  #include <cerrno>
  #include <chrono>
  #include <filesystem>
  #include <fcntl.h>
  #include <spawn.h>
  #include <sys/wait.h>
  #include <thread>
  #include <unistd.h>
  #if defined(__APPLE__)
    #include <crt_externs.h>
  #endif

namespace vibe::host_daemon::unix_launch {
  namespace {
    // Neither cwd nor standard streams, signals or the SIGCHLD handler of the
    // multithreaded host may be changed while launching an app.
    struct Actions {
      posix_spawn_file_actions_t value {};
      bool valid = posix_spawn_file_actions_init(&value) == 0;

      ~Actions() {
        if (valid) {
          posix_spawn_file_actions_destroy(&value);
        }
      }
    };

    struct Attributes {
      posix_spawnattr_t value {};
      bool valid = posix_spawnattr_init(&value) == 0;

      ~Attributes() {
        if (valid) {
          posix_spawnattr_destroy(&value);
        }
      }
    };

    bool started(pid_t pid, bool opener) {
      using namespace std::chrono;
      // System openers can start successfully and still reject the URI. Never
      // acknowledge an unconfirmed handoff as a successful application launch.
      const auto deadline = steady_clock::now() + (opener ? milliseconds(1200) : milliseconds(35));
      do {
        int status = 0;
        const auto done = waitpid(pid, &status, WNOHANG);
        if (done == pid) {
          return WIFEXITED(status) && WEXITSTATUS(status) == 0;
        }
        if (done < 0 && errno != EINTR) {
          return false;
        }
        std::this_thread::sleep_for(milliseconds(5));
      } while (steady_clock::now() < deadline);
      std::thread([pid] {
        while (waitpid(pid, nullptr, 0) < 0 && errno == EINTR) {}
      }).detach();
      return !opener;
    }
  }  // namespace

  bool run(const std::string &text, const std::string &directory) {
    if (!printable(text) || !printable(directory) || geteuid() == 0 || geteuid() != getuid()) {
      return false;
    }
    std::error_code error;
    const bool path = text.find('/') != text.npos &&
                      std::filesystem::is_regular_file(std::filesystem::path(directory) / text, error);
  #if defined(__APPLE__)
    constexpr bool macos = true;
    auto *environment = *_NSGetEnviron();
  #else
    constexpr bool macos = false;
    auto *environment = environ;
  #endif
    auto cmd = parse(text, directory, macos, path);
    if (cmd.arguments.empty()) {
      return false;
    }
    std::vector<char *> args;
    for (auto &arg : cmd.arguments) {
      args.push_back(arg.data());
    }
    args.push_back(nullptr);

    Actions actions;
    Attributes attributes;
    if (!actions.valid || !attributes.valid) {
      return false;
    }
    if (!directory.empty() && posix_spawn_file_actions_addchdir_np(&actions.value, directory.c_str())) {
      return false;
    }
    for (int fd = 0; fd <= 2; ++fd) {
      if (posix_spawn_file_actions_addopen(&actions.value, fd, "/dev/null", fd == 0 ? O_RDONLY : O_WRONLY, 0)) {
        return false;
      }
    }
    short flags = POSIX_SPAWN_SETPGROUP;
  #if defined(__APPLE__)
    flags |= POSIX_SPAWN_CLOEXEC_DEFAULT;
  #elif defined(__GLIBC__)
    #if __GLIBC_PREREQ(2, 34)
    if (posix_spawn_file_actions_addclosefrom_np(&actions.value, 3)) {
      return false;
    }
    #endif
  #endif
    if (posix_spawnattr_setflags(&attributes.value, flags) ||
        posix_spawnattr_setpgroup(&attributes.value, 0)) {
      return false;
    }
    pid_t pid = -1;
    return posix_spawnp(&pid, args.front(), &actions.value, &attributes.value, args.data(), environment) == 0 && started(pid, cmd.opener);
  }
}  // namespace vibe::host_daemon::unix_launch
#endif
