#include "cursor_resample.h"
#include "host_cursor_bitmap.h"
#include "stage_display_transition.h"
#include "virtual_display_guard.h"
#include "resize_arrow.h"
#include "ui_messages.h"
#include <chrono>
#include <cstdio>

#define CHECK(condition) do { if (!(condition)) { std::fprintf(stderr,"cursor/display test failed at %d: %s\n",__LINE__,#condition);return 1; } } while(false)

int main() {
  CHECK(vv::ui::chinese_locale("zh-CN") && vv::ui::chinese_locale("zh_Hans"));
  CHECK(!vv::ui::chinese_locale("en-US") && !vv::ui::chinese_locale("fr_FR"));
  vv::ui::set_language("en");
  CHECK(std::string_view(vv::ui::local_cursor()) == "Draw cursor locally");
  CHECK(std::string_view(vv::ui::cancel()) == "Cancel");
  vv::ui::set_language("zh-CN");
  CHECK(std::string_view(vv::ui::local_cursor()) == "控制端绘制光标");
  CHECK(std::string_view(vv::ui::cancel()) == "取消");
  vv::ui::set_language("system");
  using namespace std::chrono_literals;
  using namespace vibe;
  std::vector<uint8_t> result;
  const std::array<uint8_t,8> edge {0,0,255,0,255,37,0,255};
  CHECK(cursor::resize(edge,2,1,1,1,result));
  CHECK(result[0] == 255 && result[1] == 37 && result[2] == 0 && result[3] == 128);
  CHECK(cursor::resize(edge,2,1,5,1,result));
  CHECK(result[3] == 0 && result[11] == 128 && result[19] == 255);
  CHECK(result[8] == 255 && result[10] == 0);
  CHECK(!cursor::resize(edge,2,1,257,1,result));
  CHECK(!cursor::resize(edge,3,1,3,1,result));
  CHECK(!cursor::resize(edge,2,1,0,1,result));
  std::vector<uint8_t> pixels(256*256*4,255);
  CHECK(cursor::resize(pixels,256,256,1,1,result) && result == std::vector<uint8_t>(4,255));
  for (int src=1;src<=256;++src) {
    for (int dst=1;dst<=256;++dst) {
      for (int i=0;i<dst;++i) {
        auto tap = cursor::detail::sample(i,src,dst);
        CHECK(tap.first >= 0 && tap.last >= tap.first && tap.last < src);
        unsigned sum = 0;
        for (int k=tap.first;k<=tap.last;++k) sum += tap.weight(k);
        CHECK(sum == unsigned(src >= dst ? src : 256));
      }
    }
  }
  for (int side=20; side<60; ++side) for (int kind : {7,8}) {
    cursor::draw_resize_rgba(kind,side,result);
    const int c=side/2, y=c+(kind==7 ? -2 : 1);
    const int ink=4*(y*side+c+1);
    CHECK(result[ink]==16 && result[ink+3]==255 && result[ink+7]==128);
  }
  for (int side : {24,32,40,48,56,64,72,80,96,112,128,160,256}) {
    std::array<std::vector<uint8_t>,4> images;
    for (int i = 0; i < 4; ++i) {
      auto &image = images[i];
      cursor::draw_resize_rgba(5+i, side, image);
      CHECK(image.size() == size_t(side*side*4));
      const auto center = ((side/2)*side + side/2)*4;
      CHECK(image[center] == 255 && image[center+3] == 255);
      for (int y = 0; y < side; ++y) for (int x = 0; x < side; ++x) {
        const int at = (y*side+x)*4;
        if (!x || !y || x+1==side || y+1==side) CHECK(image[at+3] == 0);
        for (int c = 0; c < 4; ++c) {
          CHECK(image[at+c] == image[(side*side-1)*4-at+c]);
          if (i == 1) CHECK(image[at+c] == images[0][(x*side+y)*4+c]);
          if (i == 3) CHECK(image[at+c] == images[2][(y*side+side-x-1)*4+c]);
        }
      }
    }
    CHECK(images[2] != images[3]);
    for (auto &image : images) {
      int partial = 0;
      for (size_t p=3; p<image.size(); p+=4) partial += image[p] > 0 && image[p] < 255;
      CHECK(partial >= side/2 && partial <= side*2);
    }
    std::vector<uint8_t> move;
    cursor::draw_resize_rgba(cursor::move_all,side,move);
    for (size_t p = 3; p < move.size(); p += 4)
      CHECK(move[p] == std::max(images[0][p],images[1][p]));
    // The narrow shaft has an opaque white core and solid dark edges.
    int transitions = 0;
    for (int y=0;y<side;++y) {
      const auto at = (y*side+side/2)*4;
      if (images[0][at+3]) {
        CHECK(images[0][at+3] == 255);
        CHECK(images[0][at] == 16 || images[0][at] == 255);
        if (images[0][at] != images[0][at-4*side]) ++transitions;
      }
    }
    CHECK(transitions == 3);
    std::vector<uint8_t> ibeam_img, cross_img;
    cursor::draw_bar_cursor_rgba(true, side, ibeam_img);
    cursor::draw_bar_cursor_rgba(false, side, cross_img);
    CHECK(ibeam_img.size() == size_t(side*side*4) && cross_img.size() == size_t(side*side*4));
    CHECK(cross_img[((side/2)*side + side/2)*4 + 3] == 255);
  }
#ifdef _WIN32
  SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
  // A process started on a different-DPI desktop may see a stretched
  // 32px system image, not the native image in the 48px .cur slot.
  struct StockCase { const wchar_t *file; int kind; };
  for (const auto &[file,kind] : std::array<StockCase,6>{{
      {L"aero_arrow.cur",1}, {L"aero_link.cur",3}, {L"aero_ew.cur",5},
      {L"aero_ns.cur",6}, {L"aero_nwse.cur",7}, {L"aero_nesw.cur",8}}}) {
    using namespace host_daemon;
    auto small = open_system_cursor(file,32);
    if (!small) continue; // Optional Windows theme on Server.
    SystemCursor matcher;
    for (int width : {48,64,72,48}) {
      CursorRaster live, native;
      CHECK(read_cursor_pixels(small,live,width) && load_system_cursor_at(file,width,native));
      live.hot_x = native.hot_x;
      live.hot_y = native.hot_y;
      CHECK(matcher.matches(live,file));
      std::array<int32_t,11> wire {};
      std::vector<uint8_t> payload;
      CHECK(encode_cursor_pixels(small,live,wire,payload,216,CursorTarget::Overlay));
      CHECK(wire[1] == kind && wire[5] == 72 && wire[6] == 72 && payload.empty());
      live.rgba[0] ^= 1;
      CHECK(!matcher.matches(live,file));
      live.rgba[0] ^= 1;
      live.hot_x = width-1;
      CHECK(!matcher.matches(live,file));
      CHECK(encode_cursor_pixels(small,live,wire,payload,216,CursorTarget::Overlay));
      CHECK(wire[1] == 11 && !payload.empty());
    }
    DestroyCursor(small);
    auto system = open_system_cursor(file, GetSystemMetrics(SM_CXCURSOR));
    CHECK(system);
    for (int width : {32,48,64,96}) {
      auto copy = static_cast<HCURSOR>(CopyImage(system,IMAGE_CURSOR,width,width,0));
      CursorRaster live;
      CHECK(copy && read_cursor_pixels(copy,live));
      DestroyCursor(copy);
      CHECK(matcher.matches(live,file));
      live.rgba[0] ^= 1;
      CHECK(!matcher.matches(live,file));
    }
    DestroyCursor(system);
  }
  auto arrow = LoadCursorW(nullptr,MAKEINTRESOURCEW(32512));
  CHECK(arrow);
  std::array<int32_t,11> a {}, b {};
  std::vector<uint8_t> actual, duplicate;
  {
    host_daemon::CursorRaster live_arrow, arrow128;
    if (host_daemon::read_cursor_pixels(arrow, live_arrow) &&
        host_daemon::load_system_cursor_at(L"aero_arrow.cur", 128, arrow128) &&
        host_daemon::SystemCursor{}.matches(live_arrow, L"aero_arrow.cur")) {
      CHECK(host_daemon::custom_cursor(arrow, a, actual, 192, host_daemon::CursorTarget::Overlay));
      CHECK(a[1] == 1 && a[3] == 0 && a[4] == 0 && a[5] == 64 && a[6] == 64 && actual.empty());
      CHECK(host_daemon::custom_cursor(arrow, a, actual, 192, host_daemon::CursorTarget::Bitmap));
      CHECK(a[1] == 11 && a[5] == 64 && a[6] == 64);
      std::vector<uint8_t> expected64;
      CHECK(cursor::resize(arrow128.rgba, 128, 128, 64, 64, expected64));
      CHECK(actual == expected64);
      int partial_aa = 0;
      for (size_t p = 3; p < actual.size(); p += 4) {
        partial_aa += (actual[p] > 0 && actual[p] < 255);
      }
      CHECK(partial_aa >= 100);
    }
  }
  for (unsigned dpi : {96,120,144,192,216,240,288,384,480}) {
    CHECK(host_daemon::custom_cursor(arrow,a,actual,dpi));
    CHECK(a[5] > 0 && a[5] <= 256 && a[6] > 0 && a[6] <= 256);
    CHECK(a[3] >= 0 && a[3] < a[5] && a[4] >= 0 && a[4] < a[6]);
    CHECK(actual.size() == size_t(a[5]*a[6]*4));
    CHECK(host_daemon::custom_cursor(arrow,b,duplicate,dpi));
    CHECK(a == b && duplicate == actual);
  }
  host_daemon::CursorRaster synthetic;
  synthetic.w = synthetic.h = 32;
  synthetic.rgba.resize(32*32*4,0);
  synthetic.hot_x = 10;
  CHECK(!host_daemon::SystemCursor{}.matches(synthetic,L"aero_arrow.cur"));
  const wchar_t *names[] = {L"aero_ew.cur",L"aero_ns.cur",L"aero_nwse.cur",L"aero_nesw.cur"};
  for (int i=0;i<4;++i) {
    host_daemon::CursorRaster ref;
    // Headless Windows Server images may not ship the optional cursor theme.
    if (!host_daemon::load_system_cursor_at(names[i],64,ref)) continue;
    CHECK(host_daemon::stock_resize_kind(ref) == 5+i);
    auto original = ref.rgba;
    ref.rgba[0] ^= 1;
    CHECK(!host_daemon::stock_resize_kind(ref));
    ref.rgba = original;
    ++ref.hot_x;
    CHECK(!host_daemon::stock_resize_kind(ref));
  }
  for (int id : {32644,32645,32642,32643,32512,32513,32649,32515,32514,32646,32648,32650}) {
    auto live = LoadCursorW(nullptr, MAKEINTRESOURCEW(id));
    host_daemon::CursorRaster ref;
    if (!live || !host_daemon::read_cursor_pixels(live,ref)) continue;
    const int axis = host_daemon::stock_resize_kind(ref);
    auto *stock = axis ? nullptr : host_daemon::stock_cursor(live,ref);
    const int kind = axis ? axis : stock ? stock->vector_kind : 0;
    if (id == 32513 && ref.system_resource) CHECK(kind == 2);
    if (stock && stock->file) {
      auto altered = ref;
      altered.rgba[0] ^= 1;
      CHECK(!host_daemon::stock_cursor(live,altered));
      altered = ref;
      ++altered.hot_x;
      CHECK(!host_daemon::stock_cursor(live,altered));
    }
    for (unsigned dpi : {96,120,144,192,216,240,288,384,480}) {
      if (!host_daemon::custom_cursor(live,a,actual,dpi,host_daemon::CursorTarget::Overlay)) {
        CHECK(!kind);
        continue;
      }
      CHECK(a[3] >= 0 && a[3] < a[5] && a[4] >= 0 && a[4] < a[6]);
      if (axis) {
        CHECK(a[1] == axis && actual.empty() && a[5] == MulDiv(32,dpi,96));
        CHECK(a[3] == a[5]/2 && a[4] == a[6]/2);
        CHECK(host_daemon::custom_cursor(live,b,duplicate,dpi));
        CHECK(duplicate.size() == size_t(a[5]*a[6]*4) && b[3] == a[3] && b[4] == a[4]);
      } else if (kind) {
        CHECK(a[1] == kind && actual.empty() && a[7] == ((a[5]<<8) | kind));
        CHECK(host_daemon::custom_cursor(live,b,duplicate,dpi));
        CHECK(duplicate.size() == size_t(b[5]*b[6]*4));
      } else {
        CHECK(a[1] == 11 && actual.size() == size_t(a[5]*a[6]*4));
      }
    }
  }
#endif

  using Guard = host_daemon::VirtualDisplayGuard;
  using O = Guard::Observation;
  using A = Guard::Action;
  const auto start = std::chrono::steady_clock::now();
  Guard uncertain;
  CHECK(!uncertain.expired(O::Reconfiguring, start, true));
  CHECK(!uncertain.expired(O::Reconfiguring, start+4900ms, true));
  CHECK(!uncertain.expired(O::Reconfiguring, start+7s, false)); // secure desktop
  CHECK(!uncertain.expired(O::Reconfiguring, start+12s, true));
  CHECK(uncertain.expired(O::Reconfiguring, start+17s, true));
  CHECK(!uncertain.expired(O::Present, start+18s, true));
  CHECK(!uncertain.expired(O::Reconfiguring, start+19s, true));
  Guard launching;
  launching.created(start);
  for (int i=1;i<=5;++i) CHECK(launching.observe(O::Absent,start+i*500ms)==A::Wait);
  CHECK(launching.observe(O::Present,start+2600ms)==A::Rebind);
  Guard guard;
  for (int i=0;i<5000;++i) {
    auto now = start + 2s*i;
    CHECK(guard.observe(O::Present,now) == A::Keep);
    CHECK(guard.observe(O::Absent,now+500ms) == A::Wait);
    CHECK(guard.suspended());
    CHECK(guard.observe(O::Absent,now+1000ms) == A::Wait);
    CHECK(guard.observe(O::Renamed,now+1500ms) == A::Rebind);
    CHECK(!guard.suspended());
  }
  for (int i=0;i<100;++i) CHECK(guard.observe(O::Unavailable,start+1s*i) == A::Keep);
  for (int i=0;i<3;++i) CHECK(guard.observe(O::Absent,start+i*500ms) == A::Wait);
  CHECK(guard.observe(O::Absent,start+1500ms) == A::Recreate);

  // A failed attempt to isolate a private display after wake suspends capture
  // immediately. Do not churn monitors on temporary CCD errors or a short switch.
  Guard privacy;
  privacy.created(start);
  CHECK(privacy.observe(O::IsolationFailed,start+500ms) == A::Wait);
  CHECK(privacy.suspended());
  for (int i=2;i<12;++i) CHECK(privacy.observe(O::Unavailable,start+i*500ms) == A::Wait);
  CHECK(privacy.observe(O::Reconfiguring,start+6s) == A::Wait);
  CHECK(privacy.observe(O::Present,start+6500ms) == A::Rebind);
  CHECK(!privacy.suspended());
  for (int i=0;i<3;++i) CHECK(privacy.observe(O::IsolationFailed,start+7s+i*500ms) == A::Wait);
  CHECK(privacy.observe(O::IsolationFailed,start+8500ms) == A::Recreate);
  privacy.revalidate(start+10s);
  CHECK(privacy.suspended());
  for (int i=0;i<6;++i) CHECK(privacy.observe(O::Absent,start+10s+i*500ms) == A::Wait);
  CHECK(privacy.observe(O::Present,start+13s) == A::Rebind);
  CHECK(!privacy.suspended());

  // A failed watchdog ping invalidates a stale CCD name. A transient loss
  // must allow one rebind after the driver and output have both recovered.
  Guard offline;
  offline.created(start);
  CHECK(offline.observe(O::DriverOffline, start+4s) == A::Wait);
  CHECK(offline.suspended());
  CHECK(offline.observe(O::Unavailable, start+4500ms) == A::Wait);
  CHECK(offline.observe(O::Renamed, start+5s) == A::Rebind);
  CHECK(!offline.suspended());
  for (int i=0; i<3; ++i) CHECK(offline.observe(O::DriverOffline,start+6s+i*500ms)==A::Wait);
  CHECK(offline.observe(O::DriverOffline,start+7500ms)==A::Recreate);
  CHECK(offline.suspended());

  // Replacement probes share a per-lease budget even across device resets.
  host_daemon::VirtualDisplayRecovery recovery;
  using Probe = host_daemon::VirtualDisplayRecovery::Decision;
  CHECK(recovery.attempt(start)==Probe::Probe);
  CHECK(recovery.attempt(start+499ms)==Probe::Wait);
  CHECK(recovery.attempt(start+500ms)==Probe::Probe);
  CHECK(recovery.attempt(start+1499ms)==Probe::Wait);
  CHECK(recovery.attempt(start+1500ms)==Probe::Probe);
  CHECK(recovery.attempt(start+3499ms)==Probe::Wait);
  CHECK(recovery.attempt(start+3500ms)==Probe::Failed);
  CHECK(recovery.attempt(start+30s)==Probe::Failed);
  CHECK(recovery.attempt(start+31500ms)==Probe::Probe);
  recovery = {};
  CHECK(recovery.attempt(start+31600ms)==Probe::Probe);

  using Stage = stage::StageDisplayTransition;
  Stage status;
  stage::StagePreferences prefs;
  constexpr uint64_t mode = (3840ULL<<32) | (2160ULL<<16) | 12000;
  prefs.display = "mirror";
  status.start(mode, prefs);
  CHECK(status.phase(start)==Stage::Off);
  {
    auto deadline = start + 12s;
    auto retry = start + 900ms;
    unsigned attempts = 2;
    status.update_wait(mode, start + 3s, deadline, retry, attempts);
    CHECK(deadline == start + 12s && attempts == 2);
    status.update_wait(mode | VSP_HOST_DISPLAY_WAIT, start + 4s, deadline, retry, attempts);
    CHECK(status.phase(start + 4s) == Stage::Waiting && attempts == 0);
    CHECK(retry == start + 4900ms && deadline == start + 16s);
    status.update_wait(mode | VSP_HOST_DISPLAY_WAIT, start + 120s, deadline, retry, attempts);
    CHECK(deadline == start + 124s);
    status.update_wait(mode, start + 121s, deadline, retry, attempts);
    CHECK(status.phase(start + 121s) == Stage::Off);
    status.start(mode, prefs);
    status.update_wait(mode | VSP_HOST_DISPLAY_WAIT, start + 130s, deadline, retry, attempts);
    CHECK(deadline == start + 142s);
    status.presented(start + 131s);
    CHECK(status.phase(start + 131s) == Stage::Off);
    status.observe_live_mode(mode | VSP_HOST_DISPLAY_WAIT);
    CHECK(status.phase(start + 132s) == Stage::Waiting);
    status.observe_live_mode(mode);
    CHECK(status.phase(start + 133s) == Stage::Off);
  }
  prefs.secondary = true;
  status.start(mode, prefs);
  CHECK(status.phase(start)==Stage::Creating);
  prefs.secondary = false;
  prefs.display = "physical";
  status.start(mode, prefs);
  CHECK(status.phase(start)==Stage::Off);
  status.start(mode | VSP_HOST_PRIVACY_LOCKED, prefs);
  CHECK(status.phase(start)==Stage::Creating);
  prefs.display = "virtual";
  prefs.resolution = "3840x2160";
  status.start(mode, prefs);
  CHECK(status.phase(start)==Stage::Creating);
  status.presented(start);
  CHECK(status.phase(start+2s)==Stage::Switching);
  CHECK(status.phase(start+2800ms)==Stage::Off);
  prefs.display = "mirror";
  prefs.privacy_screen = true;
  status.start(mode, prefs);
  CHECK(status.phase(start)==Stage::Creating);
  for (int i=0;i<4;i++) status.presented(start+10ms*i);
  CHECK(status.phase(start+400ms)==Stage::Off);
  status.start(mode | VSP_HOST_PRIVACY_UNSUPPORTED, prefs);
  CHECK(status.phase(start)==Stage::Off);
  std::puts("Cursor footprints, transparent edges, 5000 transient display changes and startup phases passed");
}
