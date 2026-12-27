// No process creation or actual monitor writes. Drivers are substituted here.
#include "host_unix_display.h"
#include "host_unix_launch.h"
#if !defined(_WIN32)
#include "host_unix_recovery.h"
#endif
#include <cstdio>

using namespace vibe::host_daemon;
using unix_display::Mode;
using unix_display::Output;
using unix_display::Override;
#define CHECK(c) do { if (!(c)) { std::fprintf(stderr, "%d: %s\n", __LINE__, #c); return 1; } } while (false)

namespace {
  Output monitor;
  int writes = 0;
  bool report_only = false;
  Output observe(const std::string &name, bool) {
    return monitor.name == name ? monitor : Output {};
  }
  bool change(const Output &before, const Output &after) {
    if (!monitor.matches(before)) return false;
    ++writes;
    if (!report_only) monitor = after;
    return true;
  }
}

int main() {
  using unix_launch::parse;
  const auto linux_uri = parse("steam://open/bigpicture", "", false);
  CHECK(linux_uri.opener && linux_uri.arguments.size() == 2);
  CHECK(linux_uri.arguments[0] == "/usr/bin/xdg-open" && linux_uri.arguments[1] == "steam://open/bigpicture");
  const auto mac_uri = parse("steam://rungameid/123", "", true);
  CHECK(mac_uri.opener && mac_uri.arguments[0] == "/usr/bin/open");
  const auto link = parse("sample+game://host/game?id=3&mode=2", "", false);
  CHECK(link.opener && link.arguments[1] == "sample+game://host/game?id=3&mode=2");
  CHECK(parse("/Applications/Game Name.app", "", true).opener);
  const auto game = parse("\"./game folder/game\" --label 'A & B' ''", "/tmp/local cwd", false);
  CHECK(!game.opener && game.arguments.size() == 4);
  CHECK(game.arguments[0] == "./game folder/game" && game.arguments[1] == "--label");
  CHECK(game.arguments[2] == "A & B" && game.arguments[3].empty());
  CHECK(parse("/tmp/space in name", "", false, true).arguments.size() == 1);
  for (const auto text : {"program; second", "program | program", "steam://open/now && program",
                          "program\nprogram", "x $(foo)", "'unclosed", "command\\", "  ", "-option"})
    CHECK(parse(text, "", false).arguments.empty());
  CHECK(parse(std::string("x\0x", 3), "", false).arguments.empty());
  CHECK(parse("program", std::string("x\0x", 3), false).arguments.empty());

  const Mode native {7, 1920, 1080, 6000, 100};
  const Mode hd {8, 1280, 720, 6000, 100};
  const Mode fast {9, 1280, 720, 11988, 100};
  const Mode scaled {7, 1280, 720, 6000, 150};
  const Mode retina {10, 1920, 1080, 6000, 200};
  Output base;
  base.name = "selected";
  base.id = 81;
  base.crtc = 22;
  base.mode = native;
  base.choices = {native, hd, fast, scaled, retina};
  base.scalable = base.single = true;
  base.root_w = native.width;
  base.root_h = native.height;
  CHECK(!base.resolution(1300, 700, 60));
  CHECK(base.resolution(1280, 720, 60) == hd);
  CHECK(base.resolution(1280, 720, 120) == fast);
  auto same_size = base;
  same_size.mode = hd;
  CHECK(same_size.resolution(1280, 720, 120) == fast);
  CHECK(same_size.resolution(1280, 720, 0) == hd);
  auto transformed_only = base;
  transformed_only.choices = {native, scaled};
  CHECK(!transformed_only.resolution(1280, 720, 60));
  CHECK(base.limit() == 200 && base.scaled(150) == scaled && base.scaled(200) == retina);
  CHECK(!base.scaled(125) && !base.scaled(101) && !base.scaled(500));
  monitor = base;
  {
    Override session(monitor, observe, change);
    auto observed = monitor;
    CHECK(session.set(observed, fast) && observed.mode == fast);
    CHECK(monitor.root_w == 1280 && monitor.root_h == 720);
    CHECK(session.set(observed, hd) && observed.mode == hd);
  }
  CHECK(writes == 3 && monitor.matches(base));
  {
    Override session(monitor, observe, change);
    auto observed = monitor;
    CHECK(session.set(observed, scaled));
    monitor.mode = fast; // The local user selected a different mode.
  }
  CHECK(writes == 4 && monitor.mode == fast);
  monitor = base;
  {
    Override session(monitor, observe, change);
    auto observed = monitor;
    CHECK(session.set(observed, retina));
    ++monitor.id; // A replacement monitor reused the same name.
    CHECK(!session.set(observed, native));
  }
  CHECK(writes == 5 && monitor.mode == retina);
  monitor = base;
  {
    Override session(monitor, observe, change);
    auto observed = monitor;
    report_only = true;
    CHECK(!session.set(observed, fast) && observed.mode == native);
  }
  CHECK(writes == 6 && monitor.matches(base));
#if !defined(_WIN32)
  // A restart is simulated by dropping the directory lock before the
  // in-memory override has run its normal cleanup. No native display access.
  using unix_display::Recovery;
  char root[] = "/tmp/vv-mode-XXXXXX";
  CHECK(mkdtemp(root));
  const auto folder = std::filesystem::path(root) / "display-recovery";
  const auto file = folder / "monitor";
  report_only = false;
  auto changed = base;
  changed.mode = hd;
  changed.root_w = hd.width;
  changed.root_h = hd.height;
  auto further = changed;
  further.mode = fast;
  {
    Recovery journal(root);
    CHECK(journal.start(observe, change));
    CHECK(journal.prepare(base, changed));
    monitor = changed;
    CHECK(journal.prepare(changed, further));
    CHECK(std::filesystem::exists(file));
  }
  {
    Recovery restart(root);
    CHECK(restart.start(observe, change));
    CHECK(writes == 7 && monitor.matches(base) && !std::filesystem::exists(file));
    {
      Override session(monitor, observe, change);
      auto observed = monitor;
      CHECK(session.set(observed, fast) && std::filesystem::exists(file));
    }
    CHECK(writes == 9 && monitor.matches(base) && !std::filesystem::exists(file));
    CHECK(restart.prepare(base, changed));
  }
  // Manual adjustments and a monitor that reused the port win over recovery.
  for (bool replaced : {false, true}) {
    monitor = replaced ? changed : further;
    if (replaced) ++monitor.id;
    Recovery restart(root);
    CHECK(restart.start(observe, change));
    CHECK(writes == 9 && !std::filesystem::exists(file));
    if (!replaced) CHECK(restart.prepare(base, changed));
  }
  CHECK(symlink("missing", file.c_str()) == 0);
  {
    Recovery bad(root);
    CHECK(!bad.start(observe, change) && !bad.prepare(base, changed));
  }
  CHECK(unlink(file.c_str()) == 0 && rmdir(folder.c_str()) == 0 && rmdir(root) == 0);
#endif
  return 0;
}
