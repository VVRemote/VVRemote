#include "host_video_encoder.h"
#include "fixed_center.h"
#include "stage_ffmpeg_decoder.h"
#include "performance_features.h"
#include "vsp_stream_transport.h"
#include <d3d11.h>
#include <wrl/client.h>
#include <iostream>
#include <algorithm>
#include <cmath>
#include <chrono>
#include <thread>
#include <vector>
extern "C" {
#include <libavcodec/avcodec.h>
}
using Microsoft::WRL::ComPtr;
using namespace vibe;

struct Sample { int y = -1, cb = -1, cr = -1; };
static Sample center_color(ID3D11Device *dev, ID3D11DeviceContext *ctx, const stage::DecodedVideoSurface &s) {
  if (s.format != stage::DecodedSurfaceFormat::D3d11) {
    const bool nv = s.format == stage::DecodedSurfaceFormat::Nv12;
    if (s.y_plane.empty() || s.u_plane.empty() || (!nv && s.v_plane.empty())) return {};
    const auto uv = s.u_stride * (s.height / 4) + (s.width / 4) * (nv ? 2u : 1u);
    return {s.y_plane[s.y_stride * (s.height / 2) + s.width / 2], s.u_plane[uv],
            nv ? s.u_plane[uv+1] : s.v_plane[s.v_stride * (s.height / 4) + s.width / 4]};
  }
  D3D11_TEXTURE2D_DESC d {};
  s.texture->GetDesc(&d);
  if (d.Format != DXGI_FORMAT_NV12) return {};
  d.Width = d.Height = 16;
  d.MipLevels = d.ArraySize = 1;
  d.Usage = D3D11_USAGE_STAGING;
  d.BindFlags = d.MiscFlags = 0;
  d.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
  ComPtr<ID3D11Texture2D> stage;
  if (FAILED(dev->CreateTexture2D(&d, nullptr, &stage))) return {};
  const unsigned x = (s.width / 2 - 8) & ~1u, y = (s.height / 2 - 8) & ~1u;
  const D3D11_BOX box {x, y, 0, x + 16, y + 16, 1};
  ctx->CopySubresourceRegion(stage.Get(), 0, 0, 0, 0, s.texture, s.slice_index, &box);
  D3D11_MAPPED_SUBRESOURCE read {};
  if (FAILED(ctx->Map(stage.Get(), 0, D3D11_MAP_READ, 0, &read))) return {};
  const auto *data = static_cast<const uint8_t *>(read.pData);
  const auto uv = (d.Height + 4) * read.RowPitch + 8;
  const Sample sample {data[8 * read.RowPitch + 8],data[uv],data[uv+1]};
  ctx->Unmap(stage.Get(), 0);
  return sample;
}

int main() {
  const uint32_t supported = host_daemon::HostVideoEncoder::probe_hardware_codecs();
  std::cout << "Codec probe mask " << supported << "\n";
  if (!supported) return 77;
  ComPtr<ID3D11Device> dev;
  ComPtr<ID3D11DeviceContext> ctx;
  if (FAILED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
                               D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                               nullptr, 0, D3D11_SDK_VERSION, &dev, nullptr, &ctx)))
    return 77;
  constexpr unsigned w = 3200, h = 2136;
  D3D11_TEXTURE2D_DESC d {};
  d.Width = w;
  d.Height = h;
  d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
  d.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
  std::vector<uint32_t> pixels(w * h, 0xff00b597);
  D3D11_SUBRESOURCE_DATA src {pixels.data(), w * 4, 0};
  ComPtr<ID3D11Texture2D> tex;
  if (FAILED(dev->CreateTexture2D(&d, &src, &tex))) return 77;
  host_daemon::CapturedDesktopFrame input {};
  input.width = w;
  input.height = h;
  input.gpu_bgra = tex.Get();
  for (uint32_t codec : {1U, 2U, 3U}) {
    if (!(supported & (1u << (codec - 1)))) continue;
    for (unsigned flags : {0u, video::experiment::fused_color, video::experiment::fixed_center,
                           video::experiment::fixed_center | video::experiment::fused_color}) {
      input.experiments = flags;
      const bool center = flags & video::experiment::fixed_center;
      const unsigned cw = center ? video::FixedAxis {w}.coded() : w;
      const unsigned ch = center ? video::FixedAxis {h}.coded() : h;
      host_daemon::HostVideoEncoder enc;
      if (!enc.configure(w, h, 144, 50000, false, &input, codec)) return 2;
      if (enc.configure(w, h, 144, 50000, false, &input, 99) || enc.configured_width() != cw ||
          enc.configured_height() != ch)
        return 3;
      stage::StageFfmpegVideoDecoder dec;
      dec.set_render_device(dev.Get());
      host_daemon::EncodedAccessUnit au;
      constexpr uint32_t colors[] {0xff101112,0xff22252a,0xff767d86,0xffdbdee1,0xfff6f7f8,
                                   0xff00b597,0xff3971bd,0xffdf6f47};
      int worst = 0;
      for (unsigned i = 0; i < 8 + std::size(colors); i++) {
        // A real black first picture during a monitor change must not pin
        // the decoder to black when the desktop becomes available.
        if (i < 2) {
          std::fill(pixels.begin(), pixels.end(), i == 0 ? 0xff000000U : 0xff00b597U);
          ctx->UpdateSubresource(tex.Get(), 0, nullptr, pixels.data(), w * 4, 0);
        }
        // A valid decoded size alone cannot detect a stale GPU input view.
        const D3D11_BOX box {w / 2 - 64, h / 2 - 48, 0, w / 2 + 64, h / 2 + 48, 1};
        std::array<uint32_t, 128 * 96> area {};
        const auto color = i < 8 ? (i % 2 ? 0xffffffffU : 0xff000000U) : colors[i-8];
        area.fill(color);
        ctx->UpdateSubresource(tex.Get(), 0, &box, area.data(), 128 * 4, 0);
        const bool switch_rate = i == 6 && flags == video::experiment::fused_color &&
                                 enc.active_encoder_name().ends_with("_amf");
        if (switch_rate) {
          using namespace std::chrono_literals;
          enc.update_bitrate_kbps(20000);
          const auto stop = std::chrono::steady_clock::now() + 3s;
          while (!enc.refresh_due()) {
            if (!enc.configure(w, h, 144, 50000, false, &input, codec) ||
                std::chrono::steady_clock::now() >= stop) return 11;
            std::this_thread::sleep_for(5ms);
          }
          if (!enc.configure(w, h, 144, 50000, false, &input, codec)) return 12;
        }
        if (i == 4) enc.request_idr();
        if (!enc.encode_bgra_frame(input, au)) return 4;
        if ((i == 0 || i == 4 || switch_rate) && !au.is_keyframe) return 5;
        if (bool(au.experiments_used & video::experiment::fixed_center) != center) return 8;
        const auto length = au.annex_b_bytes.size();
        au.annex_b_bytes.resize(length + AV_INPUT_BUFFER_PADDING_SIZE, 0);
        stage::VibeCSliceView packet {};
        packet.data = au.annex_b_bytes.data();
        packet.len = length;
        packet.frame_id = i + 1;
        packet.frame_flags = au.is_keyframe ? VSP_VIDEO_FLAG_KEYFRAME : 0;
        packet.performance_plan = (uint64_t(h) << 32) | (uint64_t(w) << 16) | (codec << 8) |
                                  video::experiment::codec_auto | flags;
        if (i == 4 || switch_rate) {
          stage::StageFfmpegVideoDecoder cold;
          cold.set_render_device(dev.Get());
          if (cold.decode_annex_b_slice(packet) < 0 || !cold.has_new_frame()) return 9;
        }
        if (dec.decode_annex_b_slice(packet) < 0 || !dec.has_new_frame()) return 6;
        const auto &s = dec.consume_latest_surface();
        if (s.frame_id != i + 1 || s.width != cw || s.height != ch || s.logical_width != (center ? w : 0) ||
            s.logical_height != (center ? h : 0))
          return 7;
        const Sample sample = center_color(dev.Get(), ctx.Get(), s);
        const int r = (color>>16)&255, g = (color>>8)&255, b = color&255;
        const double luma = .2126*r + .7152*g + .0722*b;
        const int error = std::max({
            std::abs(sample.y - int(std::lround(16+219*luma/255))),
            std::abs(sample.cb - int(std::lround(128+224*(b-luma)/(1.8556*255)))),
            std::abs(sample.cr - int(std::lround(128+224*(r-luma)/(1.5748*255))))});
        worst = std::max(worst,error);
        if (!s.bt709 || s.full_range || error > (i < 8 ? 25 : 10)) {
          std::cerr << "Decoded center mismatch, codec=" << codec << " flags=" << flags << " frame=" << i
                    << " YUV=" << sample.y << "," << sample.cb << "," << sample.cr << " error=" << error
                    << " bt709=" << s.bt709 << " full=" << s.full_range << "\n";
          return 10;
        }
      }
      std::cout << enc.active_encoder_name() << " -> " << dec.active_decoder_label() << " visible " << cw
                << "x" << ch << " used=" << au.experiments_used << " decoded " << dec.frames_decoded() << " max YUV error " << worst
                << "\n";
    }
  }
}
