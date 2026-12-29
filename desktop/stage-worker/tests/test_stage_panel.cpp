#include "stage_display_pixels.h"
#include "stage_preferences.h"
#include "stage_media_catalog.h"
#include "stage_session_panel.h"
#include "stage_minimap.h"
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

static void check_chroma_preferences() {
  const auto offers444 = [](const nlohmann::json &catalog) {
    for (const auto &profile : catalog.at("videoProfiles"))
      if (profile.value("codec", 0) == 1 && profile.value("bitDepth", 0) == 8 &&
          profile.value("chromaSubsampling", 0) == 3) return true;
    return false;
  };
  auto prefs = StagePreferences::parse(nlohmann::json::object());
  auto offer = desktop_session_catalog(prefs, 1280, 720, false, false, {});
  CHECK(offer["requestYuv444"] == false && !offers444(offer));
  prefs = StagePreferences::parse({{"requestYuv444", true}, {"experimentRequests", 7}});
  offer = desktop_session_catalog(prefs, 1280, 720, false, false, {});
  CHECK(offer["requestYuv444"] == true && offers444(offer) == desktop_yuv444_supported());
  CHECK(!offers444(desktop_session_catalog(prefs, 1280, 720, true, false, {})));
  CHECK(!StagePreferences::parse({{"requestYuv444", true}, {"enableHdr10", true}}).wants_yuv444(false));
  CHECK(StagePreferences::parse({{"requestYuv444", true}, {"enableHdr10", true}, {"codec", "h264"}}).wants_yuv444(false));
  for (const auto *codec : {"auto", "h264", "hevc", "av1"}) {
    prefs.codec = codec;
    prefs.apply(offer, false, false);
    const bool compatible = prefs.codec == "auto" || prefs.codec == "h264";
    CHECK(offer["requestYuv444"] == compatible);
    CHECK(offer["preferredCodec"] == codec && offer["experimentRequests"] == 7);
    prefs.apply(offer, true, false);
    CHECK(offer["requestYuv444"] == false && offer["requestHdr10"] == true);
    CHECK(prefs.request_yuv444);
  }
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

static void check_scale_model() {
  CHECK(panel::sheet_bounds(2560,1440,1.f).w==378);
  CHECK(panel::sheet_bounds(3840,2160,1.5f).w==567);
  CHECK(panel::sheet_bounds(720,720,2.f).w<=720*.86f+1);
  const uint64_t flags=(1ULL<<31)|(1ULL<<30)|(225ULL<<20)|(125ULL<<10);
  StageScaleSession session;
  CHECK(!StageScale::unpack(0).output);
  const uint64_t packed=(42ULL<<32)|flags|125;
  const auto resized=StageScale::unpack(packed,2560,1600);
  CHECK(resized.output==42 && resized.width==2560 && resized.height==1600);
  CHECK(resized.awaiting_virtual(1920,1080) && !resized.awaiting_virtual(2560,1600));
  CHECK(!StageScale::unpack(packed).width && !StageScale::unpack(packed,0,1600).height);
  CHECK(!StageScale::unpack(packed,65536,1600).width && !StageScale::unpack(0,1280,720).height);
  CHECK(!StageScale::unpack((1ULL<<32)|flags|250).output);
  session.value=StageScale::unpack((1ULL<<32)|flags|100);
  CHECK(session.value.adjacent(-1)==100 && session.value.adjacent(1)==125);
  CHECK(session.restore_once(175)==175);
  CHECK(session.restore_once(175)==0);
  const auto previous=session.value;
  session.invalidate();
  session.value=StageScale::unpack((1ULL<<32)|flags|125);
  CHECK(session.value.confirms(-1,previous));
  CHECK(!session.value.confirms(150,previous));
  CHECK(session.restore_once(175)==0);
  const auto new_output=StageScale::unpack((2ULL<<32)|flags|225);
  CHECK(new_output.adjacent(1)==225 && new_output.adjacent(-1)==200);
  CHECK(!new_output.confirms(225,previous));
  session.value=new_output;
  CHECK(session.restore_once(250)==0);
  session.invalidate(true);
  session.value=previous;
  CHECK(session.restore_once(0)==0);
}

// Exercise the same screenshot/record controls used by the floating bar and
// the drawer. Use the measured item rectangles at the current font scale.
static void check_capture_buttons(ImGuiStageHud &hud) {
  auto &io=ImGui::GetIO();
  for (bool toolbar : {false,true}) {
    panel::CaptureActions state;
    ImVec2 shot{}, record{};
    auto draw=[&](ImVec2 at, bool down=false) {
      io.AddMousePosEvent(at.x,at.y);
      io.AddMouseButtonEvent(0,down);
      ImGui::NewFrame();
      const auto pass=hud.begin_and_record_same_swapchain_pass(uint32_t(io.DisplaySize.x));
      ImGui::SetNextWindowPos({0,0});
      ImGui::SetNextWindowSize(io.DisplaySize);
      ImGui::Begin("##test-capture",nullptr,ImGuiWindowFlags_NoDecoration);
      const auto start=ImGui::GetCursorScreenPos();
      const auto f=ImGui::GetFontSize();
      const float width=toolbar ? 2.4f*f : (ImGui::GetContentRegionAvail().x-ImGui::GetStyle().ItemSpacing.x)*.5f;
      shot={start.x+width*.5f,start.y+(toolbar ? f : ImGui::GetFrameHeight()*.5f)};
      record={shot.x+width+ImGui::GetStyle().ItemSpacing.x,shot.y};
      panel::Changes result;
      panel::capture_buttons(pass.calibrated_theme,state,toolbar,result);
      ImGui::End();
      ImGui::Render();
      return result;
    };
    auto click=[&](ImVec2 at) {
      draw(at); draw(at,true); return draw(at);
    };
    draw({-1,-1});
    const auto png=click(shot);
    CHECK(png.screenshot && !png.record);
    const auto start=click(record);
    CHECK(start.record && !start.screenshot);
    state.requested=true;
    CHECK(click(record).record);
    state.recording=true;
    CHECK(click(record).record);
    state={};
    state.screenshot_disabled="disabled";
    state.record_disabled="disabled";
    CHECK(!click(shot).screenshot && !click(record).record);
  }
}

static void check_menu(bool compact, const char *language) {
  vv::ui::set_language(language);
  panel::Picture picture;
  CHECK(std::string(picture.chroma_label()) == "—" && !picture.chroma_hint(true));
  picture.chroma = panel::Chroma::Yuv420;
  CHECK(std::string(picture.chroma_label()) == "4:2:0" && !picture.chroma_hint(false));
  CHECK(std::string(picture.chroma_hint(true)) == vv::ui::session_chroma_fallback());
  picture.chroma = panel::Chroma::Yuv444;
  CHECK(std::string(picture.chroma_label()) == "4:4:4");
  CHECK(std::string(picture.chroma_hint(true)) == vv::ui::session_chroma_experiments());
  ImGui::CreateContext();
  auto &io = ImGui::GetIO();
  io.IniFilename = nullptr;
  io.DisplaySize = compact ? ImVec2{430,560} : ImVec2{740,870};
  ImGuiStageHud hud;
  hud.set_expanded(true,false);
  hud.set_theme_mode(compact ? HudThemeMode::Light : HudThemeMode::Dark);
  StageSessionPanel pane;
  ViewportState view {ViewportMode::Custom, 150};
  auto page = panel::Page::Controls;
  auto draw = [&](int x=-1, int y=-1, bool down=false) {
    io.AddMousePosEvent(float(x),float(y));
    io.AddMouseButtonEvent(0,down);
    apply_stitch_hud_style(hud,uint32_t(io.DisplaySize.x));
    ImGui::NewFrame();
    pane.draw(hud,{vv::ui::direct(),true},false,false,true,[](uint16_t,bool){},
              [&](panel::Page value) {
                page=value;
                if (page==panel::Page::Controls)
                  panel::scale_card({125,100,225,5,true,true},125,false);
              },false,&view);
    ImGui::Render();
    CHECK(ImGui::GetDrawData()->TotalVtxCount > 0);
  };
  // Exercise the embedded subset without relying on CI system fonts, and
  // switch densities on the same context to catch stale font pointers.
  for (float px : {24.f,32.f,16.f}) {
    io.Fonts->Clear();
    auto *font = load_stage_ui_font(io,px);
    CHECK(font && io.Fonts->Build() && stage_ui_font_complete(*font));
    hud.set_dpi_scale(px/16.f);
    draw();
  }
  // A press inside the minimap owns its release outside the map. Moving
  // over the map during a remote drag must not take ownership.
  StageMinimap map;
  const int width=int(io.DisplaySize.x), height=int(io.DisplaySize.y);
  const auto rect = compute_viewport_rect(width, height, 1920, 1080, view);
  const auto box = compute_minimap_layout(width, height, rect);
  ImGui::NewFrame();
  map.draw(width, height, rect, view, hud.calibrated_active_theme(), 1.f, true);
  ImGui::Render();
  SDL_Event e {};
  e.type = SDL_MOUSEBUTTONDOWN;
  e.button.button = SDL_BUTTON_LEFT;
  e.button.x = int(box.box_x + 2);
  e.button.y = int(box.box_y + 2);
  CHECK(!map.handle(e, width, height, view, false));
  CHECK(map.handle(e, width, height, view, true));
  CHECK(view.pan_x == 0.f && view.pan_y == 0.f);
  e.type = SDL_MOUSEMOTION;
  e.motion.x = width;
  e.motion.y = height;
  CHECK(map.handle(e, width, height, view, true));
  CHECK(view.pan_x == 1.f && view.pan_y == 1.f);
  e.type = SDL_MOUSEBUTTONUP;
  e.button.button = SDL_BUTTON_LEFT;
  e.button.x = e.button.y = 0;
  CHECK(map.handle(e, width, height, view, true));
  CHECK(!map.handle(e, width, height, view, true));
  const int right=int(io.DisplaySize.x);
  CHECK(!pane.contains(0,0) && pane.contains(right-120,150));
  auto click = [&](int x,int y) {
    draw(x,y);
    draw(x,y,true);
    draw(x,y);
    draw();
  };
  CHECK(page == panel::Page::Controls);
  click(right-32,104);
  CHECK(page == panel::Page::Network);
  click(right-32,168);
  CHECK(page == panel::Page::Shortcuts);
  // The route sits beside Close on the right and opens the network page.
  click(right-140,25);
  CHECK(page == panel::Page::Network);
  pane.close(hud);
  CHECK(!hud.is_expanded() && !pane.contains(right-120,150));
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
  const auto tb = pane.toolbar_bounds();
  const int first_btn_x = int(std::lround(tb.x + 22.f));
  const int last_btn_x = int(std::lround(tb.x + tb.w - 22.f));
  auto press = [&](int x) { toolbar(x); toolbar(x,true); toolbar(x); };
  press(first_btn_x);
  CHECK(hud.is_expanded() && !hud.teardown_requested());
  draw();
  CHECK(page==panel::Page::Controls);
  pane.close(hud);
  for (int i=0;i<3;++i) toolbar();
  press(last_btn_x);
  CHECK(hud.is_expanded() && !hud.teardown_requested());
  draw();
  CHECK(page==panel::Page::Controls);
  check_capture_buttons(hud);
  ImGui::DestroyContext();
}

int main() {
  check_display_profiles();
  check_chroma_preferences();
  check_toolbar_hover();
  check_scale_model();
  std::vector<int> events;
  panel::chord([&](uint16_t key,bool pressed) { events.push_back(pressed ? key : -int(key)); },{0xa2,0xa0,27});
  CHECK(events == std::vector<int>{0xa2,0xa0,27,-27,-0xa0,-0xa2});
  for (const char *language : {"zh-CN","en"}) {
    check_menu(false,language);
    check_menu(true,language);
  }
}
