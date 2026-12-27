#include "stage_display_pixels.h"
#include "stage_preferences.h"
#include "stage_session_panel.h"
#include "vsp_stream_transport.h"
#include <cstdio>
#include <cstdlib>
#include <vector>

using namespace vibe::stage;
#define CHECK(...) do { if (!(__VA_ARGS__)) { std::fprintf(stderr, "line %d: %s\n", __LINE__, #__VA_ARGS__); std::abort(); } } while (0)

static void check_display_profiles() {
  const DisplayPixels screen{3840,2160};
  const auto fit = initial_video_window(screen,screen);
  CHECK(fit.width == 3456 && fit.height == 1944);
  const auto smaller = initial_video_window({2560,1440},screen);
  CHECK(smaller.width == 2560 && smaller.height == 1440);
  const auto wide = DisplayPixels{5120,1440}.stream_size();
  CHECK(wide.width == 4096 && wide.height == 1152);
  CHECK(!DisplayPixels{}.stream_size().valid());
  StageLaunchConfig launch;
  launch.preferences.resolution = "native";
  launch.width = 3840;
  launch.height = 2160;
  launch.set_monitor({2560,1440});
  CHECK(launch.width == 2560 && launch.height == 1440);
  auto dest = compute_letterbox_rect(2560,1440,launch.width,launch.height);
  CHECK(dest.x==0 && dest.y==0 && dest.w==int(launch.width) && dest.h==int(launch.height));
  launch.preferences.resolution = "2560x1440";
  launch.set_monitor(screen);
  CHECK(launch.width == 2560 && launch.height == 1440);
  StagePreferences prefs;
  prefs.resolution = "1920x1080";
  prefs.p2p_resolution = "native";
  nlohmann::json catalog;
  prefs.apply(catalog,false,false,screen.width,screen.height);
  CHECK(catalog["lanProfile"]["width"] == 1920);
  CHECK(catalog["p2pProfile"]["width"] == 3840 && catalog["p2pProfile"]["height"] == 2160);
  uint32_t w = 1920, h = 1080, fps = 6000;
  prefs.resolve_post_connect_mode(1,0,screen.width,screen.height,w,h,fps);
  CHECK(w == 3840 && h == 2160);
  prefs.resolve_post_connect_mode(0,0,screen.width,screen.height,w,h,fps);
  CHECK(w == 1920 && h == 1080);
}

static void check_toolbar_hover() {
  const panel::Bounds bar{1050,8,460,54};
  panel::ToolbarHover hover;
  SDL_Event e {};
  auto motion = [&](int x,int y,bool dragging=false,bool lock=false) {
    e.type=SDL_MOUSEMOTION;
    e.motion.x=x;
    e.motion.y=y;
    e.motion.state=dragging ? SDL_BUTTON_LMASK : 0;
    return hover.handle(e,bar,2560,1.f,!lock,false,dragging);
  };
  motion(50,0); CHECK(!hover.shown());
  motion(2510,0); CHECK(!hover.shown());
  motion(1280,3,true); CHECK(!hover.shown());
  motion(1280,3,false,true); CHECK(!hover.shown());
  motion(1280,3); CHECK(hover.shown());
  CHECK(motion(1060,48) && hover.shown());
  CHECK(motion(1500,48) && hover.shown());
  e.type=SDL_MOUSEBUTTONDOWN;
  e.button.button=SDL_BUTTON_LEFT;
  e.button.x=1500; e.button.y=48;
  CHECK(hover.handle(e,bar,2560,1.f,true,false,false));
  CHECK(motion(1560,130));
  e.type=SDL_MOUSEBUTTONUP;
  e.button.button=SDL_BUTTON_LEFT;
  e.button.x=1560; e.button.y=130;
  CHECK(hover.handle(e,bar,2560,1.f,true,false,false));
  CHECK(!motion(1280,120) && !hover.shown());
  motion(1280,3);
  e.type=SDL_WINDOWEVENT;
  e.window.event=SDL_WINDOWEVENT_LEAVE;
  hover.handle(e,bar,2560,1.f,true,false,false);
  CHECK(!hover.shown());
}

static void check_menu(bool compact, const char *language) {
  vv::ui::set_language(language);
  ImGui::CreateContext();
  auto &io = ImGui::GetIO();
  io.IniFilename = nullptr;
  io.DisplaySize = compact ? ImVec2{430,560} : ImVec2{740,870};
  ImGuiStageHud hud;
  hud.set_expanded(true,false);
  hud.set_theme_mode(compact ? HudThemeMode::Light : HudThemeMode::Dark);
  StageSessionPanel pane;
  auto page = panel::Page::Controls;
  auto draw = [&](int x=-1, int y=-1, bool down=false) {
    io.AddMousePosEvent(float(x),float(y));
    io.AddMouseButtonEvent(0,down);
    apply_stitch_hud_style(hud,uint32_t(io.DisplaySize.x));
    ImGui::NewFrame();
    pane.draw(hud,{vv::ui::direct(),true},false,false,true,[](uint16_t,bool){},
              [&](panel::Page value) { page=value; });
    ImGui::Render();
    CHECK(ImGui::GetDrawData()->TotalVtxCount > 0);
  };
  // Exercise the embedded subset without relying on CI system fonts, and
  // switch densities on the same context to catch stale font pointers.
  for (float px : {27.f,36.f,18.f}) {
    io.Fonts->Clear();
    auto *font = load_stage_ui_font(io,px);
    CHECK(font && io.Fonts->Build() && stage_ui_font_complete(*font));
    hud.set_dpi_scale(px/18.f);
    draw();
  }
  CHECK(!pane.contains(0,0) && pane.contains(310,150));
  auto click = [&](int x,int y) {
    draw(x,y);
    draw(x,y,true);
    draw(x,y);
    draw();
  };
  CHECK(page == panel::Page::Controls);
  if (compact) click(100,109); else click(656,215);
  CHECK(page == panel::Page::Network);
  if (compact) click(156,109); else click(656,296);
  CHECK(page == panel::Page::Shortcuts);
  // The route sits beside Close on the right and opens the network page.
  if (compact) click(318,44); else click(613,52);
  CHECK(page == panel::Page::Network);
  pane.close(hud);
  CHECK(!hud.is_expanded() && !pane.contains(310,150));
  // Exercise the rendered first and last buttons. Disconnect must open
  // the confirmation inside Controls and never close the session on press.
  auto toolbar = [&](int x=-1, bool down=false) {
    io.AddMousePosEvent(float(x),33.f);
    io.AddMouseButtonEvent(0,down);
    ImGui::NewFrame();
    panel::Changes changes;
    const auto pass = hud.begin_and_record_same_swapchain_pass(uint32_t(io.DisplaySize.x));
    pane.toolbar(hud,pass,{vv::ui::direct(),true},2560,1440,false,changes,false);
    ImGui::Render();
  };
  for (int i=0;i<3;++i) toolbar();
  auto press = [&](int x) { toolbar(x); toolbar(x,true); toolbar(x); };
  press(compact ? 140 : 183);
  CHECK(hud.is_expanded() && !hud.teardown_requested());
  draw();
  CHECK(page==panel::Page::Controls);
  pane.close(hud);
  for (int i=0;i<3;++i) toolbar();
  press(compact ? 294 : 558);
  CHECK(hud.is_expanded() && !hud.teardown_requested());
  draw();
  CHECK(page==panel::Page::Controls);
  ImGui::DestroyContext();
}

int main() {
  check_display_profiles();
  check_toolbar_hover();
  std::vector<int> events;
  panel::chord([&](uint16_t key,bool pressed) { events.push_back(pressed ? key : -int(key)); },{0xa2,0xa0,27});
  CHECK(events == std::vector<int>{0xa2,0xa0,27,-27,-0xa0,-0xa2});
  for (const char *language : {"zh-CN","en"}) {
    check_menu(false,language);
    check_menu(true,language);
  }
}
