// Exercise the actual file lifetime with a fake sink and no audio server.
#include "host_pulse_recovery.h"
#include <sys/wait.h>
#include <cstdlib>
#include <iostream>

using namespace vibe::host_daemon::pulse;
namespace fs = std::filesystem;

#define CHECK(c) do { if (!(c)) { std::cerr << "Pulse check failed at " << __LINE__ << ": " #c "\n"; return 1; } } while (false)

int main() {
  char root[] = "/tmp/vv-pulse-test-XXXXXX";
  CHECK(mkdtemp(root) != nullptr);
  struct Cleanup {
    fs::path path;
    ~Cleanup() { std::error_code ec; fs::remove_all(path, ec); }
  } cleanup{root};
  const auto dir = fs::path(root) / "pulse-recovery";
  const auto file = dir / "muted";
  const Sink speakers{37, 4, "qa_sink", "qa_sink.monitor"};
  {
    MuteRecovery audio(root);
    CHECK(!audio.pending());
    CHECK(!audio.arm(speakers, true)); // The user had muted it.
    CHECK(!audio.arm({37, 6, "vv_remote_mic", "vv_remote_mic.monitor"}, false));
    CHECK(!audio.arm({37, 7, "../sink", "monitor"}, false));
    CHECK(!fs::exists(file));
  }
  auto pid = fork();
  CHECK(pid >= 0);
  if (!pid) {
    MuteRecovery audio(root);
    // Simulate termination without application cleanup.
    _exit(audio.arm(speakers, false) ? 0 : 1);
  }
  int status = 0;
  CHECK(waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0);
  struct stat st {};
  CHECK(stat(dir.c_str(), &st) == 0 && (st.st_mode & 0777) == 0700);
  CHECK(stat(file.c_str(), &st) == 0 && (st.st_mode & 0777) == 0600);
  unsigned calls = 0;
  auto unmute = [&] { ++calls; return true; };
  {
    MuteRecovery audio(root);
    CHECK(audio.pending() == speakers);
    MuteRecovery concurrent(root);
    CHECK(concurrent.busy() && !concurrent.pending() && !concurrent.arm(speakers, false));
    CHECK(!audio.restore({38, 4, "qa_sink", "qa_sink.monitor"}, true, unmute));
    CHECK(!audio.restore({37, 5, "qa_sink", "qa_sink.monitor"}, true, unmute));
    CHECK(!audio.restore({37, 4, "other", "qa_sink.monitor"}, true, unmute));
    CHECK(!audio.restore({37, 4, "qa_sink", "wrong.monitor"}, true, unmute));
    CHECK(!audio.restore(speakers, true, [] { return false; }));
    CHECK(calls == 0 && fs::exists(file));
  }
  {
    MuteRecovery retried(root);
    CHECK(retried.restore(speakers, true, unmute));
    CHECK(calls == 1 && !fs::exists(file));
    CHECK(!retried.restore(speakers, true, unmute));
    CHECK(retried.arm(speakers, false));
    CHECK(retried.restore(speakers, false, unmute)); // Already restored outside the daemon.
    CHECK(calls == 1 && !fs::exists(file));
    CHECK(retried.arm(speakers, false));
    CHECK(chmod(file.c_str(), 0640) == 0);
    CHECK(!retried.restore(speakers, true, unmute));
  }
  CHECK(!MuteRecovery(root).pending());
  CHECK(chmod(file.c_str(), 0600) == 0);
  const auto other = dir / "other";
  CHECK(link(file.c_str(), other.c_str()) == 0);
  CHECK(!MuteRecovery(root).pending());
  CHECK(unlink(file.c_str()) == 0 && symlink("other", file.c_str()) == 0);
  CHECK(!MuteRecovery(root).pending());
  CHECK(unlink(file.c_str()) == 0 && rename(other.c_str(), file.c_str()) == 0);
  CHECK(chmod(dir.c_str(), 0755) == 0 && !MuteRecovery(root).pending());
  CHECK(chmod(dir.c_str(), 0700) == 0 && MuteRecovery(root).pending() == speakers);
  CHECK(truncate(file.c_str(), 9) == 0 && !MuteRecovery(root).pending());
  CHECK(calls == 1);
  std::cout << "[PASS] Pulse mute crash recovery, identity, ownership, permissions and retry\n";
}
