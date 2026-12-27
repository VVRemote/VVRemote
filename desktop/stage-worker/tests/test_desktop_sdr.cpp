#include "desktop_sdr.h"
#include <array>
#include <algorithm>
#include <cmath>
#include <cstdio>

int main() {
  using namespace vibe::host_daemon;
  AVFrame frame {};
  AVCodecContext codec {};
  set_desktop_sdr(frame);
  set_desktop_sdr(codec);
  if (frame.colorspace != AVCOL_SPC_BT709 || frame.color_range != AVCOL_RANGE_MPEG ||
      frame.color_trc != AVCOL_TRC_BT709 || frame.color_primaries != AVCOL_PRI_BT709 ||
      frame.colorspace != codec.colorspace || frame.color_range != codec.color_range ||
      frame.color_trc != codec.color_trc || frame.color_primaries != codec.color_primaries) return 1;

  AVFrame hdr_frame {};
  AVCodecContext hdr_codec {};
  set_desktop_hdr10(hdr_frame);
  set_desktop_hdr10(hdr_codec);
  if (hdr_frame.colorspace != AVCOL_SPC_BT2020_NCL || hdr_frame.color_range != AVCOL_RANGE_MPEG ||
      hdr_frame.color_trc != AVCOL_TRC_SMPTE2084 || hdr_frame.color_primaries != AVCOL_PRI_BT2020 ||
      hdr_frame.colorspace != hdr_codec.colorspace || hdr_frame.color_range != hdr_codec.color_range ||
      hdr_frame.color_trc != hdr_codec.color_trc || hdr_frame.color_primaries != hdr_codec.color_primaries)
    return 1;

  constexpr int side = 64;
  std::array<uint8_t,side*side*4+64> rgb {};
  std::array<uint8_t,side*side+64> y {}, u {}, v {};
  const uint8_t *src[] {rgb.data(),nullptr,nullptr,nullptr};
  const int in_stride[] {side*4,0,0,0};
  int max_error = 0, samples = 0;
  for (int size : {side,side/2}) for (auto format : {AV_PIX_FMT_YUV420P,AV_PIX_FMT_NV12}) {
    const bool nv = format == AV_PIX_FMT_NV12;
    uint8_t *planes[] {y.data(), u.data(), nv ? nullptr : v.data(), nullptr};
    const int out_stride[] {size, nv ? size : size/2, nv ? 0 : size/2, 0};
    auto ctx = sws_getContext(side,side,AV_PIX_FMT_BGRA,size,size,format,
                              SWS_FAST_BILINEAR,nullptr,nullptr,nullptr);
    if (!set_desktop_matrix(ctx)) return 1;
    for (int color : {0,0x080909,0x101215,0x202124,0x444444,0x808080,0xe8edf0,0xffffff,
                      0xff0000,0x00ff00,0x0000ff,0x00b597,0xf2a444,0x3172dc,0xb0a1d2}) {
      const int r = color >> 16, g = (color >> 8) & 255, b = color & 255;
      for (int i = 0; i < side*side*4; i+=4) {
        rgb[i]=b; rgb[i+1]=g; rgb[i+2]=r; rgb[i+3]=255;
      }
      if (sws_scale(ctx,src,in_stride,0,side,planes,out_stride) != size) return 1;
      const double luma = .2126*r + .7152*g + .0722*b;
      const int px = (size/4)*out_stride[1] + (nv ? size/2 : size/4);
      int error = std::max({
          std::abs(int(y[size*size/2+size/2])-int(std::lround(16+219*luma/255))),
          std::abs(int(u[px])-int(std::lround(128+224*(b-luma)/(1.8556*255)))),
          std::abs(int(nv ? u[px+1] : v[px])-int(std::lround(128+224*(r-luma)/(1.5748*255))))});
      max_error = std::max(error,max_error);
      ++samples;
    }
    sws_freeContext(ctx);
  }
  std::printf("SDR BT.709: %d solid-color samples, maximum Y/Cb/Cr error %d levels\n",samples,max_error);
  return max_error <= 1 ? 0 : 1;
}
