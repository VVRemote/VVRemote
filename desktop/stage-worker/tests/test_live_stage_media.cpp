// Real QUIC, padded FFmpeg arena, decoder, VDP1 and hidden SDL/ImGui output.
// This test uses synthetic frames and a private loopback socket only.
#include "host_video_encoder.h"
#include "host_session_display.h"
#include "stage_display_pixels.h"
#include "stage_controls.h"
#include "stage_hud_style.h"
#include "desktop_patch.h"
#include "performance_features.h"
#include "fixed_center.h"
#include "synthetic_desktop.h"
#include "stage_video_output.h"
#include "vsp_stream_transport.h"
#include <imgui.h>
#include <cstdio>
#include <thread>

using namespace vibe;
using namespace std::chrono_literals;

namespace {
  struct Session {
    uint64_t server = 0, host = 0, id = 0;
    char *host_pub = nullptr, *client_pub = nullptr, *client_pkcs = nullptr;
    stage::VspStreamTransport transport;
    stage::StageFfmpegVideoDecoder decoder;
    stage::StageLaunchConfig cfg;

    ~Session() {
      transport.teardown();
      if (server) vibe_server_stop(server);
      if (host) vibe_identity_destroy(host);
      if (id) vibe_identity_destroy(id);
      if (host_pub) vibe_free_string(host_pub);
      if (client_pub) vibe_free_string(client_pub);
      if (client_pkcs) vibe_free_string(client_pkcs);
    }

    bool start(uint32_t capabilities=0, const char *resolution=nullptr) {
      uint16_t port = 0;
      host = vibe_identity_generate("loopback", &host_pub);
      id = vibe_identity_generate_or_load("test-viewer", nullptr, &client_pub, &client_pkcs);
      if (!host || !id || !client_pkcs || !host_pub || !client_pub) return false;
      server = vibe_server_start("127.0.0.1:0", host, "live-stage", &port);
      if (!server || vibe_server_set_avc_sdr_only(server) != 0 ||
          vibe_server_authorize_ed25519(server, client_pub, VSP_PERM_ALL_DEFAULT) < 0 ||
          vibe_server_enable_desktop_patches(server, 1) != 0 ||
          vibe_server_set_performance_options(server, capabilities ?
              video::experiment::all | (capabilities<<16) : video::experiment::multi_rect |
              video::experiment::move_rect | video::experiment::detail_refine) != 0) return false;
      cfg.preferences.experiments = capabilities ? 255 : (8 | 32 | 64);
      cfg.target_endpoint = "127.0.0.1:" + std::to_string(port);
      cfg.client_ed25519_pubkey_hex = client_pub;
      cfg.client_pkcs8_hex = client_pkcs;
      cfg.pinned_server_ed25519_hex = host_pub;
      cfg.width = capabilities ? width : 1280;
      cfg.height = capabilities ? height : 720;
      cfg.fps_x100 = capabilities ? requested*100 : 6000;
      cfg.target_max_bitrate_kbps = capabilities ? rate : 30000;
      cfg.preferences.lan_bitrate_kbps = int(cfg.target_max_bitrate_kbps);
      cfg.preferences.lan_fps = int(cfg.fps_x100 / 100);
      if (resolution) {
        // A 4K host and a 1440p client. Only the loopback server metadata
        // changes, never the user's Windows display configuration.
        vibe_server_set_desktop_mode(server,3840,2160,12000);
        vibe_server_set_virtual_display_capable(server,1);
        cfg.preferences.display = "virtual";
        cfg.preferences.resolution = resolution;
        cfg.preferences.experiments = 0;
        cfg.width = 3840;
        cfg.height = 2160;
        cfg.set_monitor({2560,1440});
      }
      transport.set_video_sinks([this](const stage::VibeCSliceView &view) {
        if (!view.buffer) return -1;
        for (unsigned i = 0; i < 64; ++i) if (view.data[view.len + i]) return -1;
        return decoder.decode_annex_b_slice(view);
      }, {});
      return transport.connect_preflight_and_start(cfg, true) == 0;
    }
  };

  int check_display_negotiation() {
    stage::StagePreferences profiles;
    profiles.resolution = "native";
    profiles.lan_fps = 144;
    profiles.p2p_resolution = "1920x1080";
    profiles.p2p_fps = 90;
    profiles.p2p_bitrate_kbps = 32000;
    profiles.relay_resolution = "1280x720";
    profiles.relay_fps = 60;
    profiles.relay_bitrate_kbps = 10000;
    uint32_t w=0, h=0, fps=0, kbps=0;
    for (int cost : {-2,1,2,3,0}) {
      profiles.resolve_launch_profile(cost,0,2560,1440,0,w,h,fps,kbps);
      if (cost==0 && (w!=2560 || h!=1440 || fps!=14400 || kbps!=80000)) return 67;
      if (cost>=2 && (w!=1280 || h!=720 || fps!=6000 || kbps!=10000)) return 68;
      if ((cost==-2 || cost==1) && (w!=1920 || h!=1080 || fps!=9000 || kbps!=32000)) return 69;
    }
    // The negotiated size is authoritative even if the path has just changed.
    profiles.resolve_launch_profile(0,0,2560,1440,(1920ULL<<16)|(1080ULL<<32),w,h,fps,kbps);
    if (w!=1920 || h!=1080) return 70;
    for (bool native : {false,true}) {
      Session s;
      if (!s.start(0,native ? "native" : "3840x2160")) return 60;
      s.cfg.target_max_bitrate_kbps = s.transport.active_target_bitrate_kbps();
      stage::StageControls controls(s.transport,s.cfg);
      stage::HudTelemetryModel hud;
      hud.width = s.transport.active_width();
      hud.height = s.transport.active_height();
      hud.fps_x100 = s.transport.active_fps_x100();
      hud.bitrate_kbps = s.transport.active_target_bitrate_kbps();
      if (controls.sync_route_tier_profile(hud,2560,1440) || s.cfg.target_max_bitrate_kbps!=30000) {
        std::fprintf(stderr,"Spurious startup reconfigure: target=30000, cached=%u\n",s.cfg.target_max_bitrate_kbps);
        return 66;
      }
      const auto id = vibe_server_active_media_session_id(s.server);
      const auto mode = static_cast<host_daemon::DisplayMode>(vibe_server_display_mode(s.server,id) & 255);
      for (int pass=0; pass<(native ? 1 : 2); ++pass) {
        if (pass && s.transport.reconfigure_live_video(2560,1440,6000,30000,false)!=0) return 61;
        VibeCReconfigureEvent event {};
        if (vibe_server_pop_reconfigure_event(s.server,&event)<=0) return 62;
        if (event.target_max_bitrate_kbps!=s.transport.active_target_bitrate_kbps()) return 71;
        const auto display = host_daemon::choose_display_mode(mode,3840,2160,int(event.width),int(event.height));
        if (s.transport.active_width()!=event.width || s.transport.active_height()!=event.height) return 63;
        if (native || pass) {
          if (event.width!=2560 || event.height!=1440 || display!=host_daemon::DisplayMode::Exclusive) return 64;
        } else if (event.width!=3840 || event.height!=2160 || display!=host_daemon::DisplayMode::Exclusive) return 65;
      }
      VibeCReconfigureEvent extra {};
      if (vibe_server_pop_reconfigure_event(s.server,&extra)>0) return 72;
      if (native) {
        s.transport.drop_client_for_reconnect();
        const auto retry=s.transport.start_async_reconnect(s.cfg,s.cfg.preferences,s.cfg.monitor).get();
        if (!retry.client_handle) return 73;
        s.transport.adopt_reconnected_client(retry);
        if (vibe_server_pop_reconfigure_event(s.server,&extra)<=0 ||
            extra.target_max_bitrate_kbps!=30000 || s.transport.active_target_bitrate_kbps()!=30000 ||
            extra.width!=2560 || extra.height!=1440) return 74;
      }
    }
    return 0;
  }

  // Test the real display-scale control stream, with a simulated monitor.
  // No display changes or clipboard subscriptions reach the test machine.
  int check_scale_session() {
    Session s;
    if (!s.start(0,"native")) return 81;
    s.cfg.preferences.virtual_scale=150;
    s.cfg.preferences.physical_scale=0;
    s.cfg.preferences.auto_clipboard=false;
    stage::StageControls controls(s.transport,s.cfg);
    const auto id=vibe_server_active_media_session_id(s.server);
    struct Monitor {
      int queries=0, writes=0;
      uint32_t current=125, output=8;
    } mock;
    const auto apply=[](void *opaque,int32_t value,uint32_t target,VibeDisplayScaleInfo *state)->int32_t {
      auto &m=*static_cast<Monitor*>(opaque);
      if (value) {
        if (target!=m.output || value!=150) return 0;
        ++m.writes;
        m.current=uint32_t(value);
      } else ++m.queries;
      // First response after switching still describes the previous desktop.
      *state={m.current,125,250,1,m.output, m.queries==3 ? 1280u : 2560u, m.queries==3 ? 720u : 1440u};
      return 1;
    };
    VibeCE2eDiagnostic diag{};
    auto poll=[&](int queries,int writes) {
      const auto end=Clock::now()+3s;
      int settled=0;
      while (Clock::now()<end) {
        controls.tick(0,0,diag,true);
        vibe_server_pump_display_scale(s.server,id,&mock,apply);
        if (mock.queries>queries || mock.writes>writes) return false;
        if (mock.queries==queries && mock.writes==writes && ++settled>12) return true;
        std::this_thread::sleep_for(3ms);
      }
      return false;
    };
    if (!poll(1,1) || mock.current!=150) return 82;
    controls.tick(0,0,diag,false);
    mock.current=175; // The user changed the scale in Windows.
    if (!poll(2,1) || mock.current!=175) return 83;
    controls.output_changed();
    if (!poll(4,1) || mock.current!=175) return 84;
    ++mock.output;
    controls.output_changed();
    if (!poll(5,2) || mock.current!=150) return 85;
    return 0;
  }

  int projected_session(SDL_Window *window) {
    const auto mask=host_daemon::HostVideoEncoder::probe_hardware_codecs();
    Scene picture;
    if (!mask || !picture.create(false)) return 77;
    Session s;
    if (!s.start(mask)) return 40;
    const auto cli=s.transport.raw_client_handle();
    const auto session=vibe_server_active_media_session_id(s.server);
    const auto agreed=vibe_client_performance_plan(cli);
    const auto codec=uint32_t(agreed>>8)&255;
    if (!(agreed&video::experiment::fixed_center)) return 77;
    if ((agreed&(video::experiment::multi_rect|video::experiment::move_rect|video::experiment::detail_refine))
        || vibe_server_desktop_patch_limit(s.server,session)!=0) return 41;
    stage::StageVideoOutput out;
    if (!out.open(window,s.decoder,width,height)) return 42;
    auto &source=picture.frame;
    source.experiments=uint32_t(agreed&255);
    unsigned id=0;
    for(auto dims : {std::pair{width,height},std::pair{1920u,1080u},std::pair{width,height}}) {
      auto [w,h]=dims;
      if(id && s.transport.reconfigure_live_video(w,h,requested*100,rate,false)!=0) return 43;
      const auto plan=vibe_client_performance_plan(cli);
      if (vibe_server_performance_plan(s.server,session)!=plan || (plan&65535)!=(agreed&65535) ||
          ((plan>>16)&65535)!=w || ((plan>>32)&65535)!=h) return 44;
      picture.context->CopyResource(picture.snapshot.Get(),picture.images[id].Get());
      if (!picture.encoder.configure(w,h,requested,rate,false,&source,codec)) return 45;
      picture.encoder.request_idr();
      host_daemon::EncodedAccessUnit unit;
      if(!picture.encoder.encode_bgra_frame(source,unit) || !unit.is_keyframe) return 46;
      if(vibe_server_send_video_frame_packetized(s.server,0,++id,VSP_VIDEO_FLAG_KEYFRAME,
          0,unit.annex_b_bytes.data(),unit.annex_b_bytes.size())<=0) return 47;
      for(unsigned attempt=0;attempt<100 && !s.decoder.has_new_frame();++attempt) {
        (void)vibe_client_wait_video(cli,10);
        if(s.transport.pump_live_video_and_telemetry_once()<0) return 48;
      }
      if(!s.decoder.has_new_frame()) return 49;
      const auto &frame=s.decoder.consume_latest_surface();
      if(frame.frame_id!=id || frame.logical_width!=w || frame.logical_height!=h ||
          frame.width!=video::FixedAxis{w}.coded() || frame.height!=video::FixedAxis{h}.coded()) return 50;
      if(out.draw(s.decoder,&frame,true,{0,0,1280,720})!=stage::StageVideoOutput::Result::Ready) return 51;
      auto now=Clock::now();
      if(out.present(nullptr,now)!=stage::StageVideoOutput::Result::Ready) return 52;
      std::printf("Negotiated codec %u: %ux%u -> %ux%u, presented by %s\n",codec,w,h,frame.width,frame.height,
                  out.native()?"D3D11":"SDL");
      if(s.transport.reconfigure_live_video(w-1,h,requested*100,rate,false)>=0 ||
          vibe_client_performance_plan(cli)!=plan) return 53;
    }
    return 0;
  }

  int run(SDL_Window *win) {
    Session s;
    if (!s.start()) return 1;
    stage::StageVideoOutput output;
    if (!output.open(win, s.decoder, 1280, 720)) return 77;
    host_daemon::HostVideoEncoder enc;
    if (!enc.configure(1280,720,60,30000,false)) return 77;
    host_daemon::CapturedDesktopFrame frame {};
    frame.width = 1280;
    frame.height = 720;
    frame.stride_bytes = 5120;
    frame.bgra_pixels.resize(5120*720, 96);
    host_daemon::EncodedAccessUnit au;
    for (int tries=0; tries<30 && !au.is_keyframe; ++tries) {
      (void)enc.encode_bgra_frame(frame, au);
    }
    if (!au.is_keyframe || vibe_server_send_video_frame_packetized(s.server, 0, 1, VSP_VIDEO_FLAG_KEYFRAME,
          0, au.annex_b_bytes.data(), au.annex_b_bytes.size()) <= 0) return 2;

    const auto cli = s.transport.raw_client_handle();
    for (int i=0; i<80 && !s.decoder.has_new_frame(); ++i) {
      (void)vibe_client_wait_video(cli, 10);
      if (s.transport.pump_live_video_and_telemetry_once() < 0) return 3;
    }
    if (!s.decoder.has_new_frame()) return 4;
    const auto &surface = s.decoder.consume_latest_surface();
    if (surface.frame_id != 1 || surface.width != 1280 || surface.height != 720) return 5;
    // PTS-matched output already reported DECODED before the first Present.
    if (surface.queue_us < 0 || vibe_client_video_stage(cli, 0, 1, 1, 1) >= 0) return 78;
    const SDL_Rect dst {0,0,1280,720};
    if (output.draw(s.decoder, &surface, true, dst) != stage::StageVideoOutput::Result::Ready) return 6;
    auto now = video::FrameDeadline::Clock::now();
    if (output.present(nullptr, now) == stage::StageVideoOutput::Result::Failed) return 7;

    const auto session = vibe_server_active_media_session_id(s.server);
    for (int i=0; i<120 && !vibe_server_desktop_patch_limit(s.server, session); ++i)
      std::this_thread::sleep_for(10ms);
    std::vector<uint8_t> pixels(160*32*4, 200);
    const uint16_t bounds[] = {160,32,0,0,8192,2913};
    if (!vibe_server_try_desktop_patch(s.server, session, 1, bounds, pixels.data(), pixels.size(), 30000)) return 8;
    for (int i=0; i<30 && !output.has_patch(); ++i) {
      (void)vibe_client_wait_video(cli,10);
      if (output.poll_patch(cli, surface.frame_id)) break;
    }
    if (!output.has_patch() || output.draw(s.decoder, &surface, false, dst) !=
          stage::StageVideoOutput::Result::Ready) return 9;
    output.new_hud_frame();
    ImGui::NewFrame();
    output.draw_patch(dst);
    ImGui::Render();
    if (!ImGui::GetDrawData() || ImGui::GetDrawData()->TotalVtxCount < 4) return 10;
    output.draw_hud();
    if (output.present(nullptr, now) == stage::StageVideoOutput::Result::Failed) return 11;
    output.clear_patch();
#if defined(_WIN32)
    // Exercise the between-frame DPI switch against a real renderer.
    output.invalidate_hud_fonts();
    ImGui::GetIO().Fonts->Clear();
    stage::load_system_cjk_font_if_present(ImGui::GetIO(),27.f);
#endif
    if (!(vibe_client_performance_plan(cli) & video::experiment::multi_rect) ||
        !(vibe_server_performance_plan(s.server,session) & video::experiment::multi_rect)) return 13;
    host_daemon::DesktopPatch batch;
    batch.commit_base(1);
    frame.changed_permille = 2;
    frame.changed_bounds = {10, 15, 30, 28};
    batch.observe(frame);
    frame.changed_bounds = {1240,675,1260,697};
    batch.observe(frame);
    host_daemon::StreamViewport v {0,0,1280,720};
    v.fit(1280,720);
    if (batch.eligible() || !batch.prepare(frame,v,video::experiment::multi_rect) || !batch.multiple()) return 14;
    if (!vibe_server_try_desktop_patch(s.server,session,1,batch.geometry().data(),batch.bgra().data(),
                                       batch.bgra().size(),30000)) return 15;
    for (int i=0; i<30 && !output.has_patch(); ++i) {
      (void)vibe_client_wait_video(cli,10);
      if (output.poll_patch(cli,surface.frame_id)) break;
    }
    if (!output.has_patch()) return 16;
    output.new_hud_frame();
    ImGui::NewFrame();
#if defined(_WIN32)
    if (ImGui::GetFontSize()!=27.f || !stage::stage_ui_font_complete(*ImGui::GetFont())) return 31;
#endif
    output.draw_patch(dst);
    ImGui::Render();
    if (!ImGui::GetDrawData() || ImGui::GetDrawData()->TotalVtxCount < 8) return 17;
    output.clear_patch();
    if (!(vibe_client_performance_plan(cli) & video::experiment::move_rect)) return 18;
    batch.commit_base(1);
    frame.experiments=video::experiment::move_rect;
    frame.changed_bounds={0,0,1280,720};
    if (!frame.moves.add({0,1,1280,720},{0,0,1280,719},frame.changed_bounds)) return 19;
    frame.moves.pixels.add({0,719,1280,720});
    batch.observe(frame);
    if (!batch.prepare(frame,v,frame.experiments) || !batch.moved() ||
        !vibe_server_try_desktop_patch(s.server,session,1,batch.geometry().data(),batch.bgra().data(),
                                       batch.bgra().size(),30000)) return 20;
    for (int i=0; i<30 && !output.has_patch(); ++i) {
      (void)vibe_client_wait_video(cli,10);
      if (output.poll_patch(cli,surface.frame_id)) break;
    }
    if (!output.has_patch() || output.draw(s.decoder,&surface,false,dst) !=
        stage::StageVideoOutput::Result::Ready) return 21;
    output.new_hud_frame();
    ImGui::NewFrame();
    output.draw_patch(dst);
    ImGui::Render();
    output.draw_hud();
    if (output.present(nullptr,now)==stage::StageVideoOutput::Result::Failed) return 22;
    output.clear_patch();
    if (!(vibe_client_performance_plan(cli) & video::experiment::detail_refine)) return 23;
    for (int i=0; i<50 && !vibe_server_patch_presented(s.server,session,1); ++i) std::this_thread::sleep_for(2ms);
    if (!vibe_server_patch_presented(s.server,session,1) ||
         vibe_server_patch_presented(s.server,session,2) || vibe_server_patch_presented(s.server,session+1,1)) return 24;
    // Simulate a local edit encoded into a complete frame while the LAN was
    // settling. Its single detail pass must require a new receipt.
    batch.commit_base(1);
    frame.moves.clear();
    frame.changed_bounds={48,48,120,60};
    batch.observe(frame);
    batch.commit_base(1);
    frame.changed_permille=0;
    if (batch.prepare_detail(frame,v,0) ||
        !batch.prepare_detail(frame,v,video::experiment::detail_refine) || !batch.geometry()[3]) return 25;
    if (!vibe_server_try_desktop_patch(s.server,session,1,batch.geometry().data(),batch.bgra().data(),
                                       batch.bgra().size(),30000)) return 26;
    if (vibe_server_patch_presented(s.server,session,1)) return 27;
    for (int i=0; i<30 && !output.has_patch(); ++i) {
      (void)vibe_client_wait_video(cli,10);
      if (output.poll_patch(cli,surface.frame_id)) break;
    }
    if (!output.has_patch() || output.draw(s.decoder,&surface,false,dst) !=
        stage::StageVideoOutput::Result::Ready || vibe_server_patch_presented(s.server,session,1)) return 28;
    output.new_hud_frame();
    ImGui::NewFrame();
    output.draw_patch(dst);
    ImGui::Render();
    output.draw_hud();
    if (output.present(nullptr,now)!=stage::StageVideoOutput::Result::Ready) return 29;
    for (int i=0; i<50 && !vibe_server_patch_presented(s.server,session,1); ++i) std::this_thread::sleep_for(2ms);
    if (!vibe_server_patch_presented(s.server,session,1)) return 30;
    output.clear_patch();
    std::printf("QUIC full frame + VDP1 + two regions + scroll + confirmed detail, native D3D11=%d, decoded frames=%llu\n",
      int(output.native()), static_cast<unsigned long long>(s.decoder.frames_decoded()));
    if (output.has_patch() || s.decoder.frames_decoded() != 1) return 12;

    // A broken prediction and its replacement travel over the same live
    // connection. Only a real transport failure should reach reconnect.
    const auto pump = [&] {
      for (int i = 0; i < 100; ++i) {
        (void)vibe_client_wait_video(cli, 10);
        const int result = s.transport.pump_live_video_and_telemetry_once();
        if (result) return result;
      }
      return 0;
    };
    const uint8_t damaged[8] {};
    if (vibe_server_send_video_frame_packetized(s.server, 0, 2, 0, 0, damaged, sizeof(damaged)) <= 0 ||
        pump() != stage::VspStreamTransport::VideoRepairNeeded || s.decoder.has_new_frame()) return 32;
    if (vibe_client_video_stage(cli, 0, 2, 1, 1) >= 0 || vibe_client_request_video_repair(cli) != 0) return 33;
    if (vibe_server_send_video_frame_packetized(s.server, 0, 3, VSP_VIDEO_FLAG_KEYFRAME,
        0, au.annex_b_bytes.data(), au.annex_b_bytes.size()) <= 0 || pump() != 1) return 34;
    if (!s.decoder.has_new_frame() || s.decoder.consume_latest_surface().frame_id != 3 ||
        s.transport.raw_client_handle() != cli || vibe_server_active_media_session_id(s.server) != session) return 35;
    s.transport.drop_client_for_reconnect();
    if (vibe_client_wait_video(cli, 0) >= 0) return 36;
    const auto retry = s.transport.start_async_reconnect(s.cfg, s.cfg.preferences).get();
    if (!retry.client_handle || retry.client_handle == cli) return 37;
    s.transport.adopt_reconnected_client(retry);
    return 0;
  }
}

int main(int argc,char **argv) {
  if (argc>1 && std::string_view(argv[1])=="--display") return check_display_negotiation();
  if (argc>1 && std::string_view(argv[1])=="--scale") return check_scale_session();
  SDL_SetMainReady();
  stage::configure_stage_display();
  if (SDL_Init(SDL_INIT_VIDEO) < 0) return 77;
  auto *win = SDL_CreateWindow("media test", 0, 0, 1280, 720, SDL_WINDOW_HIDDEN);
  if (!win) { SDL_Quit(); return 77; }
  ImGui::CreateContext();
  ImGui::GetIO().IniFilename = nullptr;
  const int rc = argc>1 && std::string_view(argv[1])=="--center" ? projected_session(win) : run(win);
  ImGui::DestroyContext();
  SDL_DestroyWindow(win);
  SDL_Quit();
  if (rc) std::fprintf(stderr, "Live stage media test failed at %d\n",rc);
  return rc;
}
