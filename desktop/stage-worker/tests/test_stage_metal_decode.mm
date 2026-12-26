#include "stage_keymap.h"
#include "stage_media_catalog.h"
#include "stage_video_output.h"
#include <imgui.h>
#include <cstdio>
#include <string_view>
#import <Metal/Metal.h>

#define CHECK(cond) do { if (!(cond)) { std::fprintf(stderr, "FAIL: %s\n", #cond); return 1; } } while(false)

namespace {
  // One black 320x240 access unit, generated with libx264 -tune zerolatency
  // -threads 1 -bsf:v filter_units=remove_types=6. Preserve FFmpeg padding.
  constexpr size_t payload = 99;
  constexpr uint8_t black[payload + AV_INPUT_BUFFER_PADDING_SIZE] = {
    0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x15, 0xac, 0xb2, 0x02, 0x83,
    0xf6, 0x02, 0x20, 0x00, 0x00, 0x03, 0x00, 0x20, 0x00, 0x00, 0x0f, 0x11,
    0xe2, 0xc5, 0xc9, 0x00, 0x00, 0x00, 0x01, 0x68, 0xeb, 0xc3, 0xcb, 0x22,
    0xc0, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x04, 0xbf, 0xfe, 0xf7, 0xad,
    0xdf, 0x81, 0x4d, 0xc3, 0x2b, 0x35, 0x6b, 0xba, 0x57, 0x38, 0xb4, 0xcb,
    0xab, 0x94, 0x34, 0x3d, 0x51, 0xf6, 0x94, 0xa6, 0x78, 0xb6, 0x48, 0x00,
    0x64, 0x05, 0x8b, 0xd4, 0x41, 0x15, 0x48, 0x6f, 0x1c, 0xf2, 0xa0, 0x49,
    0xc0, 0x00, 0x02, 0xa0, 0x14, 0x9b, 0x2c, 0x04, 0x26, 0x53, 0x5e, 0x2c,
    0x24, 0x9c, 0xcf
  };

  bool compiled_with_vt(AVCodecID id) {
    auto *codec = avcodec_find_decoder(id);
    if (!codec) return false;
    for (int i=0; const auto *cfg = avcodec_get_hw_config(codec,i); ++i)
      if (cfg->device_type == AV_HWDEVICE_TYPE_VIDEOTOOLBOX) return true;
    return false;
  }
}

int main() {
  @autoreleasepool {
    using namespace vibe::stage;
    static_assert(sdl_scancode_to_vsp_vk(SDL_SCANCODE_LGUI) == 0x15B);
    static_assert(sdl_scancode_to_vsp_vk(SDL_SCANCODE_RALT) == 0x1A5);
    static_assert(sdl_scancode_to_vsp_vk(SDL_SCANCODE_KP_4) == 0x64);
    static_assert(wheel_unit(SDL_MOUSEWHEEL_FLIPPED) == 120.f);
    CHECK(compiled_with_vt(AV_CODEC_ID_H264) && compiled_with_vt(AV_CODEC_ID_HEVC));
    CHECK(avcodec_find_decoder(AV_CODEC_ID_OPUS));
    auto profiles = nlohmann::json::parse(desktop_media_catalog(320,240,true)).at("videoProfiles");
    bool hevc = false, av1 = false;
    for (const auto &item : profiles) {
      CHECK(item.at("bitDepth")==8);
      hevc |= item.at("codec")==2;
      av1 |= item.at("codec")==3;
    }
    CHECK(hevc == videotoolbox_supported(avcodec_find_decoder(AV_CODEC_ID_HEVC)));
    CHECK(av1 == videotoolbox_supported(avcodec_find_decoder_by_name("av1")));

    StageFfmpegVideoDecoder decoder;
    decoder.set_metal_output(true);
    const VibeCSliceView unit {black,payload,42,0,VSP_VIDEO_FLAG_KEYFRAME};
    for (int i=0; i<2; ++i) {
      decoder.restart_stream();
      CHECK(decoder.decode_annex_b_slice(unit)==0 && decoder.has_new_frame());
      const auto &frame = decoder.consume_latest_surface();
      CHECK(frame.width==320 && frame.height==240 && frame.frame_id==42);
      if (frame.format==DecodedSurfaceFormat::VideoToolbox) {
        CHECK(frame.pixel_buffer && frame.y_plane.empty());
        CHECK(CVPixelBufferGetWidth(static_cast<CVPixelBufferRef>(frame.pixel_buffer))==320);
        CHECK(decoder.fallback_to_cpu_surfaces());
      }
      CHECK(!frame.y_plane.empty() && frame.y_plane.front() <= 18 && !frame.pixel_buffer);
      std::printf("Decoder %s\n", decoder.active_decoder_label().c_str());
      decoder.set_metal_output(true);
    }
    if (!MTLCreateSystemDefaultDevice()) {
      std::puts("Headless runner without Metal. Hardware rendering not exercised.");
      return 0;
    }
    SDL_SetMainReady();
    if (SDL_Init(SDL_INIT_VIDEO)!=0 || !SDL_GetCurrentVideoDriver() ||
        std::string_view(SDL_GetCurrentVideoDriver())!="cocoa") {
      std::puts("No Cocoa session. Hardware rendering not exercised.");
      SDL_Quit();
      return 0;
    }
    auto *window = SDL_CreateWindow("VV test",0,0,320,240,SDL_WINDOW_SHOWN | SDL_WINDOW_ALLOW_HIGHDPI);
    CHECK(window);
    ImGui::CreateContext();
    StageVideoOutput output;
    CHECK(output.open(window,decoder,320,240) && output.native());
    decoder.restart_stream();
    CHECK(decoder.decode_annex_b_slice(unit)==0);
    const auto &frame = decoder.consume_latest_surface();
    if (frame.format==DecodedSurfaceFormat::VideoToolbox) {
      using Deadline = vibe::video::FrameDeadline;
      using Result = StageVideoOutput::Result;
      const SDL_Rect rect {0,0,320,240};
      const Deadline expired {Deadline::Clock::now()-std::chrono::seconds(1),60};
      Deadline::Time admission {};
      // A rejected submission must release both its drawable and its GPU slot.
      for (int i=0; i<3; ++i) {
        CHECK(output.draw(decoder,&frame,true,rect)==Result::Ready && output.native());
        CHECK(output.present(&expired,admission)==Result::Busy);
      }
      CHECK(output.draw(decoder,&frame,true,rect)==Result::Ready && output.native());
      output.new_hud_frame();
      ImGui::NewFrame();
      constexpr uint8_t cursor[] = {255,255,255,255};
      CHECK(output.upload_cursor(1,1,cursor));
      CHECK(output.draw_cursor(40,40,1.f));
      ImGui::Render();
      output.draw_hud();
      CHECK(output.present(nullptr,admission)==Result::Ready);
      std::puts("Submitted VideoToolbox frame and cursor to Metal.");
    } else {
      std::puts("No VideoToolbox output. Metal pipeline initialized, GPU draw not exercised.");
    }
    output.close();
    ImGui::DestroyContext();
    SDL_DestroyWindow(window);
    SDL_Quit();
  }
}
