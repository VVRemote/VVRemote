#include "host_input_x11.h"
#include "host_pulse_audio.h"

#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <string>
#include <thread>
#include <vector>

#if defined(__linux__) && defined(VIBE_HAS_PULSE)
  #include <signal.h>
  #include <sys/wait.h>
  #include <unistd.h>
#endif

namespace {

  void require_true(bool cond, const char *msg) {
    if (!cond) {
      std::fprintf(stderr, "test_host_linux_guards FAIL: %s\n", msg);
      std::exit(1);
    }
  }

  void test_utf8_decoding() {
    using vibe::host_daemon::x11_input::decode_utf8_codepoints;

    {
      const auto cps = decode_utf8_codepoints("Hi! \xC3\xA9\xE4\xB8\xAD\xE6\x96\x87\xF0\x9F\x98\x80");
      const std::vector<uint32_t> expected {
        'H', 'i', '!', ' ', 0x00E9U, 0x4E2DU, 0x6587U, 0x1F600U
      };
      require_true(cps == expected, "mixed ASCII/Latin-1/CJK/emoji UTF-8 must decode cleanly");
    }

    {
      const auto cps = decode_utf8_codepoints("a\r\nb\nc\rd\te");
      const std::vector<uint32_t> expected {'a', '\n', 'b', '\n', 'c', '\r', 'd', '\t', 'e'};
      require_true(cps == expected, "CRLF must normalize to single LF while preserving LF/CR/TAB");
    }

    {
      // Embedded NUL, overlong 2-byte '/', UTF-16 surrogate U+D800, out-of-range > U+10FFFF, truncated tail.
      const std::string malformed = std::string("A\0", 2) +
                                    "\xC0\xAF" +
                                    "\xED\xA0\x80" +
                                    "\xF4\x90\x80\x80" +
                                    "Z" +
                                    "\xE4\xB8";
      const auto cps = decode_utf8_codepoints(malformed);
      const std::vector<uint32_t> expected {'A', 'Z'};
      require_true(cps == expected, "malformed/overlong/surrogate/truncated UTF-8 must be skipped safely");
    }
  }

  void test_unicode_keysym_and_buttons() {
    using vibe::host_daemon::x11_input::unicode_to_x11_keysym;
    using vibe::host_daemon::x11_input::map_mouse_button;

    require_true(unicode_to_x11_keysym('A') == 0x0041U, "ASCII 'A' must map directly");
    require_true(unicode_to_x11_keysym('~') == 0x007EU, "ASCII '~' must map directly");
    require_true(unicode_to_x11_keysym(0x00E9U) == 0x00E9U, "Latin-1 'é' must map directly");
    require_true(unicode_to_x11_keysym(0x00FFU) == 0x00FFU, "Latin-1 0xFF must map directly");
    require_true(unicode_to_x11_keysym(0x4E2DU) == 0x01004E2DU, "CJK '中' must use 0x01000000 | cp");
    require_true(unicode_to_x11_keysym(0x1F600U) == 0x0101F600U, "Emoji '😀' must use 0x01000000 | cp");
    require_true(unicode_to_x11_keysym('\n') == 0xFF0DU, "LF must map to XK_Return");
    require_true(unicode_to_x11_keysym('\r') == 0xFF0DU, "CR must map to XK_Return");
    require_true(unicode_to_x11_keysym('\t') == 0xFF09U, "TAB must map to XK_Tab");
    require_true(unicode_to_x11_keysym(0x00U) == 0U, "NUL must map to NoSymbol");
    require_true(unicode_to_x11_keysym(0x1FU) == 0U, "C0 control must map to NoSymbol");
    require_true(unicode_to_x11_keysym(0x7FU) == 0U, "DEL must map to NoSymbol");
    require_true(unicode_to_x11_keysym(0xD800U) == 0U, "surrogate must map to NoSymbol");
    require_true(unicode_to_x11_keysym(0x110000U) == 0U, "out-of-range codepoint must map to NoSymbol");

    require_true(map_mouse_button(1) == 1U, "left button -> 1");
    require_true(map_mouse_button(2) == 2U, "middle button -> 2");
    require_true(map_mouse_button(3) == 3U, "right button -> 3");
    require_true(map_mouse_button(4) == 8U, "x1 button -> 8");
    require_true(map_mouse_button(5) == 9U, "x2 button -> 9");
    require_true(map_mouse_button(0) == 0U && map_mouse_button(6) == 0U, "out-of-range buttons -> 0");
  }

  void test_pulse_journal_file_operations() {
    namespace pj = vibe::host_daemon::pulse_journal;
    const auto base = std::filesystem::temp_directory_path() /
        ("vv_pulse_journal_test_" + std::to_string(
            std::chrono::steady_clock::now().time_since_epoch().count()));
    std::error_code ec;
    std::filesystem::remove_all(base, ec);

    require_true(pj::recovery_path({}).empty(), "empty config_dir must yield empty journal path");
    const auto path = pj::recovery_path(base);
    require_true(path == base / "host_audio_recovery.txt", "journal filename must be host_audio_recovery.txt");
    require_true(!pj::exists(path), "journal must not exist initially");

    require_true(pj::write_sink(path, "alsa_output.pci-0000_00_1f.3.analog-stereo"), "atomic journal write must succeed");
    require_true(pj::exists(path), "journal must exist after write");
    require_true(!std::filesystem::exists(path.string() + ".tmp", ec), "temp file must be renamed atomically");

    const auto sinks = pj::read_sinks(path);
    require_true(sinks.size() == 1U && sinks[0] == "alsa_output.pci-0000_00_1f.3.analog-stereo",
                 "journal read must return exact persisted sink name");

    pj::remove(path);
    require_true(!pj::exists(path), "journal must be deleted after remove");
    std::filesystem::remove_all(base, ec);
  }

#if defined(__linux__) && defined(VIBE_HAS_PULSE)
  bool query_pulse_default_sink(std::string &out_name, bool &out_muted) {
    pa_mainloop *loop = pa_mainloop_new();
    if (!loop) return false;
    pa_context *ctx = pa_context_new(pa_mainloop_get_api(loop), "VVTestProbe");
    if (!ctx || pa_context_connect(ctx, nullptr, PA_CONTEXT_NOAUTOSPAWN, nullptr) < 0) {
      if (ctx) pa_context_unref(ctx);
      pa_mainloop_free(loop);
      return false;
    }
    auto wait_until = [&](auto pred) {
      const auto end = std::chrono::steady_clock::now() + std::chrono::milliseconds(1000);
      while (!pred()) {
        if (std::chrono::steady_clock::now() >= end) return false;
        if (pa_mainloop_prepare(loop, 15) < 0 || pa_mainloop_poll(loop) < 0 || pa_mainloop_dispatch(loop) < 0) {
          return false;
        }
        if (!PA_CONTEXT_IS_GOOD(pa_context_get_state(ctx))) return false;
      }
      return true;
    };
    bool ok = wait_until([&] { return pa_context_get_state(ctx) == PA_CONTEXT_READY; });
    if (ok) {
      std::string sink_name;
      pa_operation *op = pa_context_get_server_info(
          ctx,
          [](pa_context *, const pa_server_info *info, void *ud) {
            if (info && info->default_sink_name) *static_cast<std::string *>(ud) = info->default_sink_name;
          },
          &sink_name);
      ok = op && wait_until([&] { return pa_operation_get_state(op) != PA_OPERATION_RUNNING; }) && !sink_name.empty();
      if (op) pa_operation_unref(op);
      if (ok) {
        struct Res { std::string name; bool muted = false; bool found = false; } res;
        pa_operation *op2 = pa_context_get_sink_info_by_name(
            ctx, sink_name.c_str(),
            [](pa_context *, const pa_sink_info *info, int eol, void *ud) {
              if (eol || !info) return;
              auto *r = static_cast<Res *>(ud);
              r->name = info->name ? info->name : "";
              r->muted = info->mute != 0;
              r->found = true;
            },
            &res);
        ok = op2 && wait_until([&] { return pa_operation_get_state(op2) != PA_OPERATION_RUNNING; }) && res.found;
        if (op2) pa_operation_unref(op2);
        if (ok) {
          out_name = res.name.empty() ? sink_name : res.name;
          out_muted = res.muted;
        }
      }
    }
    pa_context_disconnect(ctx);
    pa_context_unref(ctx);
    pa_mainloop_free(loop);
    return ok;
  }

  void test_pulse_live_crash_recovery(const char *self_exe) {
    std::string sink_name;
    bool muted = false;
    if (!query_pulse_default_sink(sink_name, muted)) {
      std::puts("test_host_linux_guards: PulseAudio server not running, skipping live PulseAudio recovery check");
      return;
    }
    require_true(!muted, "live PulseAudio test requires an initially unmuted default sink");

    const auto cfg = std::filesystem::temp_directory_path() /
        ("vv_pulse_live_test_" + std::to_string(
            std::chrono::steady_clock::now().time_since_epoch().count()));
    const auto journal = cfg / "host_audio_recovery.txt";
    std::error_code ec;
    std::filesystem::create_directories(cfg, ec);

    // Spawn a fresh child process via fork+exec (libpulse rejects fork-without-exec via pa_detect_fork).
    const pid_t pid = ::fork();
    require_true(pid >= 0, "fork must succeed for SIGKILL recovery test");
    if (pid == 0) {
      const std::string cfg_str = cfg.string();
      ::execl(self_exe, self_exe, "--pulse-child", cfg_str.c_str(), static_cast<char *>(nullptr));
      _exit(127);
    }

    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(5);
    bool journal_written = false;
    while (std::chrono::steady_clock::now() < deadline) {
      if (vibe::host_daemon::pulse_journal::exists(journal)) {
        journal_written = true;
        break;
      }
      std::this_thread::sleep_for(std::chrono::milliseconds(20));
    }
    ::kill(pid, SIGKILL);
    int status = 0;
    ::waitpid(pid, &status, 0);

    require_true(journal_written, "child PulseMonitor must persist host_audio_recovery.txt while muted");
    require_true(vibe::host_daemon::pulse_journal::exists(journal), "SIGKILL must leave journal on disk");
    const auto recorded = vibe::host_daemon::pulse_journal::read_sinks(journal);
    require_true(recorded.size() == 1U && recorded[0] == sink_name,
                 "journal must record the canonical PulseAudio sink name");
    require_true(query_pulse_default_sink(sink_name, muted) && muted,
                 "sink must remain muted immediately after SIGKILL");

    // Restarting PulseMonitor in StandbyRestore must recover, unmute the sink, and remove the journal.
    {
      vibe::host_daemon::EncodedAudioPacketCallback noop =
          [](uint16_t, uint16_t, uint32_t, const uint8_t *, std::size_t) {};
      vibe::host_daemon::PulseMonitor recovered(cfg, noop);
      std::atomic<bool> stop {false};
      std::atomic<uint8_t> route {static_cast<uint8_t>(vibe::host_daemon::HostAudioRoutingTarget::StandbyRestore)};
      std::thread worker([&] { recovered.run(stop, route); });
      const auto rec_deadline = std::chrono::steady_clock::now() + std::chrono::seconds(5);
      while (std::chrono::steady_clock::now() < rec_deadline &&
             vibe::host_daemon::pulse_journal::exists(journal)) {
        std::this_thread::sleep_for(std::chrono::milliseconds(20));
      }
      stop.store(true, std::memory_order_release);
      worker.join();
    }

    require_true(!vibe::host_daemon::pulse_journal::exists(journal),
                 "restarted PulseMonitor must delete host_audio_recovery.txt after recovery");
    require_true(query_pulse_default_sink(sink_name, muted) && !muted,
                 "restarted PulseMonitor must unmute default sink via pa_context_set_sink_mute_by_name");

    // Verify Constraint 5: if the sink was already muted by the user (original_mute_ == true),
    // PulseMonitor must neither write host_audio_recovery.txt nor unmute it on close.
    {
      pa_mainloop *loop = pa_mainloop_new();
      pa_context *ctx = pa_context_new(pa_mainloop_get_api(loop), "VVTestMuteUser");
      require_true(loop && ctx && pa_context_connect(ctx, nullptr, PA_CONTEXT_NOAUTOSPAWN, nullptr) == 0,
                   "user mute setup must connect");
      while (pa_context_get_state(ctx) != PA_CONTEXT_READY) {
        pa_mainloop_iterate(loop, 1, nullptr);
      }
      int ok_mute = 0;
      pa_operation *op = pa_context_set_sink_mute_by_name(
          ctx, sink_name.c_str(), 1,
          [](pa_context *, int res, void *ud) { *static_cast<int *>(ud) = res; },
          &ok_mute);
      while (pa_operation_get_state(op) == PA_OPERATION_RUNNING) {
        pa_mainloop_iterate(loop, 1, nullptr);
      }
      pa_operation_unref(op);
      require_true(ok_mute != 0, "user pre-mute must succeed");

      {
        vibe::host_daemon::EncodedAudioPacketCallback noop =
            [](uint16_t, uint16_t, uint32_t, const uint8_t *, std::size_t) {};
        vibe::host_daemon::PulseMonitor mon(cfg, noop);
        std::atomic<bool> stop {false};
        std::atomic<uint8_t> route {
          static_cast<uint8_t>(vibe::host_daemon::HostAudioRoutingTarget::HoldHostMuteOnly)
        };
        std::thread worker([&] { mon.run(stop, route); });
        std::this_thread::sleep_for(std::chrono::milliseconds(150));
        require_true(!vibe::host_daemon::pulse_journal::exists(journal),
                     "PulseMonitor must not create host_audio_recovery.txt when original_mute_ is true");
        stop.store(true, std::memory_order_release);
        worker.join();
      }
      require_true(query_pulse_default_sink(sink_name, muted) && muted,
                   "PulseMonitor must preserve user-initiated mute on close");

      // Restore unmuted state for cleanliness.
      int ok_unmute = 0;
      pa_operation *op2 = pa_context_set_sink_mute_by_name(
          ctx, sink_name.c_str(), 0,
          [](pa_context *, int res, void *ud) { *static_cast<int *>(ud) = res; },
          &ok_unmute);
      while (pa_operation_get_state(op2) == PA_OPERATION_RUNNING) {
        pa_mainloop_iterate(loop, 1, nullptr);
      }
      pa_operation_unref(op2);
      pa_context_disconnect(ctx);
      pa_context_unref(ctx);
      pa_mainloop_free(loop);
    }

    std::filesystem::remove_all(cfg, ec);
    std::puts("test_host_linux_guards: live PulseAudio SIGKILL crash-recovery and original_mute preservation OK");
  }
#endif

}  // namespace

int main(int argc, char **argv) {
#if defined(__linux__) && defined(VIBE_HAS_PULSE)
  if (argc >= 3 && std::string_view(argv[1]) == "--pulse-child") {
    vibe::host_daemon::EncodedAudioPacketCallback noop =
        [](uint16_t, uint16_t, uint32_t, const uint8_t *, std::size_t) {};
    vibe::host_daemon::PulseMonitor monitor(std::filesystem::path(argv[2]), noop);
    std::atomic<bool> stop {false};
    std::atomic<uint8_t> route {static_cast<uint8_t>(vibe::host_daemon::HostAudioRoutingTarget::HoldHostMuteOnly)};
    monitor.run(stop, route);
    return 0;
  }
#else
  (void)argc;
  (void)argv;
#endif
  test_utf8_decoding();
  test_unicode_keysym_and_buttons();
  test_pulse_journal_file_operations();
#if defined(__linux__) && defined(VIBE_HAS_PULSE)
  test_pulse_live_crash_recovery(argv[0]);
#endif
  std::puts("test_host_linux_guards: OK");
  return 0;
}
