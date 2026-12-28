#pragma once

#include <string>
#include "performance_features.h"
#include "stage_chroma.h"
#include "stage_display_pixels.h"
#include "stage_preferences.h"
#include "stage_videotoolbox.h"
#if defined(__APPLE__) && defined(VIBE_HAS_SDL2) && defined(VIBE_HAS_FFMPEG)
#include "stage_metal_presenter.h"
#include <string_view>
#endif

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
#include <d3d11.h>
#include <wrl/client.h>
extern "C" {
#include <libavcodec/avcodec.h>
}
#endif

namespace vibe::stage {
#if defined(__APPLE__) && defined(VIBE_HAS_SDL2) && defined(VIBE_HAS_FFMPEG)
  inline bool mac_hdr10_supported(uint32_t display_index, std::string_view codec) {
    if (codec == "h264" || !mac_edr_capable(display_index)) return false;
    if ((codec == "auto" || codec == "hevc") &&
        videotoolbox_supported(avcodec_find_decoder(AV_CODEC_ID_HEVC))) return true;
    return (codec == "auto" || codec == "av1") &&
           videotoolbox_supported(avcodec_find_decoder_by_name("av1"));
  }
#endif
  // Session setup only. Codec profiles must be available on the same
  // hardware adapter and pixel format used by the live presenter.
  inline std::string desktop_media_catalog(uint32_t width, uint32_t height, bool hdr = false,
                                           bool request_yuv444 = false) {
    uint32_t offer =
        video::experiment::multi_rect | video::experiment::move_rect | video::experiment::detail_refine;
    std::string profiles = R"({"codec":1,"bitDepth":8})";
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    Microsoft::WRL::ComPtr<ID3D11Device> device;
    Microsoft::WRL::ComPtr<ID3D11VideoDevice> video_device;
    if (SUCCEEDED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
                                    D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                                    nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, nullptr)) &&
        SUCCEEDED(device.As(&video_device))) {
      const auto supports = [&](const GUID &format, const char *name, DXGI_FORMAT pixels = DXGI_FORMAT_NV12) {
        if (!avcodec_find_decoder_by_name(name)) return false;
        D3D11_VIDEO_DECODER_DESC desc {format, width, height, pixels};
        UINT count = 0;
        return SUCCEEDED(video_device->GetVideoDecoderConfigCount(&desc, &count)) && count;
      };
      const bool avc = supports(D3D11_DECODER_PROFILE_H264_VLD_NOFGT, "h264");
      if (supports(D3D11_DECODER_PROFILE_HEVC_VLD_MAIN, "hevc")) profiles += R"(,{"codec":2,"bitDepth":8})";
      if (supports(D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0, "av1"))
        profiles += R"(,{"codec":3,"bitDepth":8})";
      if (hdr && supports(D3D11_DECODER_PROFILE_HEVC_VLD_MAIN10, "hevc", DXGI_FORMAT_P010))
        profiles += R"(,{"codec":2,"bitDepth":10})";
      if (hdr && supports(D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0, "av1", DXGI_FORMAT_P010))
        profiles += R"(,{"codec":3,"bitDepth":10})";
      if (avc) offer |= video::experiment::codec_auto;
      if (device->GetFeatureLevel() >= D3D_FEATURE_LEVEL_11_0) offer |= video::experiment::fixed_center;
    }
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    (void)width; (void)height;
    const bool hevc = videotoolbox_supported(avcodec_find_decoder(AV_CODEC_ID_HEVC));
    const bool av1 = videotoolbox_supported(avcodec_find_decoder_by_name("av1"));
    if (videotoolbox_supported(avcodec_find_decoder(AV_CODEC_ID_H264)))
      offer |= video::experiment::codec_auto;
    if (hevc) profiles += R"(,{"codec":2,"bitDepth":8})";
    if (av1) profiles += R"(,{"codec":3,"bitDepth":8})";
#if defined(VIBE_HAS_SDL2)
    // The launch thread already checked the selected display. The
    // reconnect worker must not call NSScreen or block on the UI thread.
    if (hdr) {
      if (hevc) profiles += R"(,{"codec":2,"bitDepth":10})";
      if (av1) profiles += R"(,{"codec":3,"bitDepth":10})";
    }
#else
    (void)hdr;
#endif
    offer |= video::experiment::fixed_center;
#else
    (void)width;
    (void)height;
    (void)hdr;
#endif
    if (request_yuv444 && !hdr && desktop_yuv444_supported()) {
      profiles += R"(,{"codec":1,"bitDepth":8,"chromaSubsampling":3,"hardwareAccelerated":false})";
    }
    return R"({"supportsDesktopPatches":true,"desktopOptions":)" + std::to_string(offer) +
           R"(,"maxWidth":8192,"maxHeight":8192,"maxFps":240,"videoProfiles":[)" + profiles + "]}";
  }

  // Initial connections and retries must advertise the same decoder capabilities
  // for the same preferences. Rebuild the offer when the monitor or HDR changes.
  inline nlohmann::json desktop_session_catalog(const StagePreferences &prefs, uint32_t width, uint32_t height,
                                                bool hdr, bool mic, DisplayPixels monitor) {
    auto catalog = nlohmann::json::parse(desktop_media_catalog(width, height, hdr, prefs.wants_yuv444(hdr)));
    if (!monitor.valid()) monitor = {width, height};
    prefs.apply(catalog, hdr, mic, monitor.width, monitor.height);
    return catalog;
  }
} // namespace vibe::stage
