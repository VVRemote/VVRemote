/**
 * @file desktop/stage-worker/tests/test_posix_host_parity.cpp
 * @brief Unit tests for POSIX app launch (URI scheme & working_dir without shell),
 *        POSIX display mode selection & crash-recovery persistence, and POSIX file
 *        transfer desktop notifications.
 */
#include "posix_app_launcher.h"
#include "posix_display_recovery.h"
#include "win32_file_transfer_toast.h"

#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <string>
#include <thread>
#include <vector>

#if !defined(_WIN32)
  #include <sys/stat.h>
  #include <unistd.h>
#endif

using namespace vibe::host_daemon;

#define CHECK(cond)                                                               \
  do {                                                                            \
    if (!(cond)) {                                                                \
      std::fprintf(stderr, "[FAIL] %s:%d: %s\n", __FILE__, __LINE__, #cond);     \
      return 1;                                                                   \
    }                                                                             \
  } while (false)

namespace {

  bool wait_for_file(const std::filesystem::path &path, int timeout_ms = 2000) {
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeout_ms);
    while (std::chrono::steady_clock::now() < deadline) {
      std::error_code ec;
      if (std::filesystem::exists(path, ec) && std::filesystem::file_size(path, ec) > 0) {
        return true;
      }
      std::this_thread::sleep_for(std::chrono::milliseconds(15));
    }
    return false;
  }

  std::string read_file_trimmed(const std::filesystem::path &path) {
    std::ifstream in(path);
    std::string content((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
    while (!content.empty() && (content.back() == '\n' || content.back() == '\r')) {
      content.pop_back();
    }
    return content;
  }

}  // namespace

int main() {
  // 1. URI detection & launch argv construction (Linux & macOS)
  CHECK(is_posix_uri_scheme("steam://open/bigpicture"));
  CHECK(is_posix_uri_scheme("  https://example.com/path?a=1  "));
  CHECK(is_posix_uri_scheme("my-app+1.0://launch"));
  CHECK(!is_posix_uri_scheme("/usr/bin/steam"));
  CHECK(!is_posix_uri_scheme("steam://"));
  CHECK(!is_posix_uri_scheme("123://invalid"));
  CHECK(!is_posix_uri_scheme("echo steam://open/bigpicture"));

  std::vector<std::string> argv;
  CHECK(build_posix_launch_argv("steam://open/bigpicture", false, argv));
  CHECK(argv.size() == 2 && argv[0] == "xdg-open" && argv[1] == "steam://open/bigpicture");

  CHECK(build_posix_launch_argv("steam://open/bigpicture", true, argv));
  CHECK(argv.size() == 2 && argv[0] == "open" && argv[1] == "steam://open/bigpicture");

  // 2. Argument tokenization without shell expansion
  CHECK(split_posix_command("/usr/bin/game --title \"My Game\" --arg 'a b; rm -rf /' foo\\ bar", argv));
  CHECK(argv.size() == 6);
  CHECK(argv[0] == "/usr/bin/game");
  CHECK(argv[1] == "--title");
  CHECK(argv[2] == "My Game");
  CHECK(argv[3] == "--arg");
  CHECK(argv[4] == "a b; rm -rf /");
  CHECK(argv[5] == "foo bar");
  CHECK(!split_posix_command("/usr/bin/game \"unterminated", argv));
  CHECK(!split_posix_command("   ", argv));

  // 3. Exact display mode selection (never falls back to non-exact dimensions)
  const std::vector<PosixDisplayModeCandidate> modes {
    {10, 1920, 1080, 6000},
    {11, 1920, 1080, 14400},
    {12, 1280, 720, 6000},
    {13, 1280, 720, 12000},
  };
  CHECK(select_exact_posix_display_mode(modes, 1920, 1080, 144) == 1);
  CHECK(select_exact_posix_display_mode(modes, 1920, 1080, 60) == 0);
  CHECK(select_exact_posix_display_mode(modes, 1280, 720, 0) == 3);
  CHECK(select_exact_posix_display_mode(modes, 2560, 1440, 60) == modes.size());

#if !defined(_WIN32)
  const std::filesystem::path tmp_root =
    std::filesystem::temp_directory_path() / ("vv_posix_parity_" + std::to_string(::getpid()));
  std::error_code ec;
  std::filesystem::remove_all(tmp_root, ec);
  std::filesystem::create_directories(tmp_root / "bin", ec);
  std::filesystem::create_directories(tmp_root / "workdir", ec);

  // 4. Recovery record persistence & dead-PID check
  const auto recovery_file = tmp_root / "recovery.state";
  PosixDisplayRecoveryRecord rec {};
  rec.pid = 99999999;
  rec.crtc = 42;
  rec.mode_id = 77;
  rec.x = 0;
  rec.y = 0;
  rec.rotation = 1;
  rec.screen_w = 1920;
  rec.screen_h = 1080;
  rec.screen_mm_w = 508;
  rec.screen_mm_h = 286;
  rec.outputs = {101, 102};
  CHECK(save_posix_display_recovery(rec, recovery_file));
  PosixDisplayRecoveryRecord loaded {};
  CHECK(load_posix_display_recovery(loaded, recovery_file));
  CHECK(loaded.pid == 99999999 && loaded.crtc == 42 && loaded.mode_id == 77);
  CHECK(loaded.outputs.size() == 2 && loaded.outputs[0] == 101 && loaded.outputs[1] == 102);
  CHECK(posix_recovery_owner_exited(loaded.pid));
  CHECK(!posix_recovery_owner_exited(static_cast<int64_t>(::getpid())));
  clear_posix_display_recovery(recovery_file);
  CHECK(!std::filesystem::exists(recovery_file, ec));

  // 5. Real detached fork/execvp tests with mock xdg-open / open & working_dir
  const char *orig_path_env = std::getenv("PATH");
  const std::string orig_path = orig_path_env ? orig_path_env : "/usr/bin:/bin";
  const std::string new_path = (tmp_root / "bin").string() + ":" + orig_path;
  ::setenv("PATH", new_path.c_str(), 1);

#if defined(__APPLE__)
  const std::string uri_launcher_name = "open";
#else
  const std::string uri_launcher_name = "xdg-open";
#endif
  const auto uri_out = tmp_root / "uri_launched.txt";
  const auto uri_script = tmp_root / "bin" / uri_launcher_name;
  {
    std::ofstream f(uri_script);
    f << "#!/bin/sh\nprintf '%s' \"$1\" > \"" << uri_out.string() << "\"\n";
  }
  ::chmod(uri_script.c_str(), 0755);

  CHECK(launch_posix_app_command("steam://open/bigpicture", ""));
  CHECK(wait_for_file(uri_out));
  CHECK(read_file_trimmed(uri_out) == "steam://open/bigpicture");

  // Binary command with working_dir and shell metacharacters (must NOT invoke shell)
  const auto pwd_out = tmp_root / "pwd_out.txt";
  const auto pwn_out = tmp_root / "should_not_exist.txt";
  const auto probe_script = tmp_root / "bin" / "vv_probe_app";
  {
    std::ofstream f(probe_script);
    f << "#!/bin/sh\nprintf '%s|%s|%s' \"$(pwd)\" \"$1\" \"$2\" > \"" << pwd_out.string() << "\"\n";
  }
  ::chmod(probe_script.c_str(), 0755);

  const std::string cmd_with_metachars =
    probe_script.string() + " arg1;touch " + pwn_out.string();
  CHECK(launch_posix_app_command(cmd_with_metachars, (tmp_root / "workdir").string()));
  CHECK(wait_for_file(pwd_out));
  const std::string expected_wd = std::filesystem::canonical(tmp_root / "workdir").string();
  const std::string actual_probe = read_file_trimmed(pwd_out);
  CHECK(actual_probe == expected_wd + "|arg1;touch|" + pwn_out.string());
  CHECK(!std::filesystem::exists(pwn_out, ec));

  // Non-existent working_dir or binary must fail cleanly
  CHECK(!launch_posix_app_command(probe_script.string(), (tmp_root / "does_not_exist").string()));
  CHECK(!launch_posix_app_command("/nonexistent/vv_binary_xyz", ""));

  // 6. POSIX file transfer notifications (callback verification + progress suppression + self-test silence)
  struct CapturedAlert {
    std::string summary;
    std::string body;
    bool is_error = false;
  };
  std::vector<CapturedAlert> alerts;
  {
    Win32FileTransferToast toast(true, [&](const std::string &s, const std::string &b, bool err) {
      alerts.push_back({s, b, err});
      return true;
    });
    // Progress (kind == 1) must be suppressed
    toast.notify_from_json(R"({"transfer_id":1,"kind":1,"title":"big.iso","done_bytes":1024,"total_bytes":4096})");
    CHECK(alerts.empty());

    // Completion (kind == 2) must dispatch
    toast.notify_from_json(
      R"({"transfer_id":1,"kind":2,"is_folder":false,"title":"report.pdf","saved_path":"/tmp/report.pdf","total_bytes":2048})"
    );
    CHECK(alerts.size() == 1);
    CHECK(!alerts[0].is_error);
    CHECK(alerts[0].body.find("report.pdf") != std::string::npos);
    CHECK(alerts[0].body.find("/tmp/report.pdf") != std::string::npos);

    // Failure (kind == 3) must dispatch as error
    toast.notify_from_json(
      R"({"transfer_id":2,"kind":3,"is_folder":false,"title":"broken.zip","saved_path":"/tmp/broken.zip","total_bytes":512})"
    );
    CHECK(alerts.size() == 2);
    CHECK(alerts[1].is_error);
    CHECK(alerts[1].body.find("broken.zip") != std::string::npos);
  }
  // Disabled toast (self-test mode) must stay silent
  {
    int disabled_count = 0;
    Win32FileTransferToast silent_toast(false, [&](const std::string &, const std::string &, bool) {
      ++disabled_count;
      return true;
    });
    silent_toast.notify_from_json(
      R"({"transfer_id":3,"kind":2,"is_folder":false,"title":"secret.txt","saved_path":"/tmp/secret.txt"})"
    );
    silent_toast.notify_from_json(
      R"({"transfer_id":4,"kind":3,"is_folder":false,"title":"fail.txt"})"
    );
    CHECK(disabled_count == 0);
  }

  // Real platform execvp notification dispatch with mock notify-send (Linux)
#if !defined(__APPLE__)
  const auto notify_out = tmp_root / "notify_sent.txt";
  const auto notify_script = tmp_root / "bin" / "notify-send";
  {
    std::ofstream f(notify_script);
    f << "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"" << notify_out.string() << "\"\n";
  }
  ::chmod(notify_script.c_str(), 0755);

  Win32FileTransferToast live_toast(true);
  live_toast.notify_from_json(
    R"({"transfer_id":5,"kind":2,"is_folder":false,"title":"notes.txt","saved_path":"/home/user/Downloads/notes.txt","total_bytes":4096})"
  );
  CHECK(wait_for_file(notify_out));
  const std::string notify_args = read_file_trimmed(notify_out);
  CHECK(notify_args.find("--app-name=VV Remote") != std::string::npos);
  CHECK(notify_args.find("notes.txt") != std::string::npos);
  CHECK(notify_args.find("/home/user/Downloads/notes.txt") != std::string::npos);
#endif

  ::setenv("PATH", orig_path.c_str(), 1);
  std::filesystem::remove_all(tmp_root, ec);
#endif

  std::puts("[PASS] POSIX host parity (app launcher, URI handling, working_dir, mode selection, recovery, file toast)");
  return 0;
}
