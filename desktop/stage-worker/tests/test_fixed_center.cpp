#include "host_spatial_input.h"
#include "performance_features.h"
#include <cstdio>
#include <cstring>
#include <vector>

using namespace vibe;
using namespace vibe::host_daemon;
#define CHECK(x)                                                                                           \
  do {                                                                                                     \
    if (!(x)) {                                                                                            \
      std::fprintf(stderr, "Projection check failed line %d\n", __LINE__);                                 \
      return 1;                                                                                            \
    }                                                                                                      \
  } while (false)

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
using Microsoft::WRL::ComPtr;
static std::vector<uint8_t> read(ID3D11Device *dev, ID3D11DeviceContext *ctx, ID3D11Texture2D *tex) {
  D3D11_TEXTURE2D_DESC d {};
  tex->GetDesc(&d);
  d.BindFlags = 0;
  d.Usage = D3D11_USAGE_STAGING;
  d.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
  ComPtr<ID3D11Texture2D> ram;
  if (FAILED(dev->CreateTexture2D(&d, nullptr, &ram))) return {};
  ctx->CopyResource(ram.Get(), tex);
  D3D11_MAPPED_SUBRESOURCE map {};
  if (FAILED(ctx->Map(ram.Get(), 0, D3D11_MAP_READ, 0, &map))) return {};
  std::vector<uint8_t> bytes(d.Width * d.Height * 4);
  for (unsigned y = 0; y < d.Height; ++y)
    std::memcpy(bytes.data() + y * d.Width * 4, (const uint8_t *)map.pData + y * map.RowPitch, d.Width * 4);
  ctx->Unmap(ram.Get(), 0);
  return bytes;
}
#endif

int main() {
  CHECK(video::FixedAxis {3840}.coded() == 2688 && video::FixedAxis {2160}.coded() == 1512);
  CHECK(video::FixedAxis {3200}.coded() == 2240 && video::FixedAxis {2136}.coded() == 1496);
  unsigned points = 0;
  for (unsigned extent = 240; extent <= 8192; extent += 2) {
    const video::FixedAxis a {extent};
    CHECK(!(a.coded() & 1));
    CHECK(a.expand(0) == 0 && a.expand(a.coded()) == extent);
    double previous = 0;
    for (unsigned i = 0; i < a.coded(); ++i) {
      const double next = a.expand(i + 1);
      CHECK(next > previous && next - previous <= 2.5001);
      if (i % 13 == 0) CHECK(std::abs(a.encode(next) - i - 1) < 0.00001);
      if (i >= a.margin() / 2 && i < a.coded() - a.margin() / 2) CHECK(next == i + 1 + a.margin() / 2);
      previous = next;
      ++points;
    }
  }
  constexpr unsigned w = 3200, h = 2136;
  const video::FixedAxis x {w}, y {h};
  CapturedDesktopFrame src;
  src.width = w;
  src.height = h;
  src.stride_bytes = w * 4;
  src.experiments = video::experiment::fixed_center;
  src.bgra_pixels.resize(w * h * 4);
  for (unsigned i = 0; i < w * h; ++i) {
    src.bgra_pixels[i * 4] = uint8_t(i * 31);
    src.bgra_pixels[i * 4 + 1] = uint8_t((i / w) * 97);
    src.bgra_pixels[i * 4 + 2] = uint8_t((i ^ (i / w)) * 83);
    src.bgra_pixels[i * 4 + 3] = 255;
  }
  SpatialInput cpu;
  CHECK(!cpu.map(src, 3199, h));
  const auto *compressed = cpu.map(src, w, h);
  CHECK(compressed && compressed->width == x.coded() && compressed->height == y.coded());
  for (unsigned j = y.margin(); j < h - y.margin(); ++j) {
    auto p = src.pixels().data() + 4 * (j * w + x.margin());
    auto q = compressed->pixels().data() + 4 * ((j - y.margin() / 2) * x.coded() + x.margin() / 2);
    CHECK(!std::memcmp(p, q, 4 * (w - 2 * x.margin())));
  }
  const video::SpatialAxis cropped {1920, 1280, 0, 1920, true, 320, true};
  CHECK(cropped.valid());
  CHECK(std::abs(cropped.tap(0).first - 320.5 / 1920) < 1.e-6);
  CHECK(std::abs(cropped.tap(1279).first - 1599.5 / 1920) < 1.e-6);
  auto spatial = cropped;
  spatial.linear = false;
  const video::SpatialAxis whole {1920,1920,0,1920,true};
  CHECK(spatial.tap(5).first == whole.tap(325).first);
  spatial.crop = 641;
  CHECK(!spatial.valid());
  const video::SpatialAxis bars {2136, 2160, 168, 1800};
  CHECK(bars.tap(0).coverage == 0 && bars.tap(bars.size() - 1).coverage == 0);
  CHECK(bars.tap(bars.size() / 2).coverage == 1);
  std::printf("Checked %u monotone pixel intervals, CPU center exact\n", points);
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
  ComPtr<ID3D11Device> dev;
  ComPtr<ID3D11DeviceContext> ctx;
  if (FAILED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
                               D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                               nullptr, 0, D3D11_SDK_VERSION, &dev, nullptr, &ctx)))
    return 77;
  D3D11_TEXTURE2D_DESC d {};
  d.Width = w;
  d.Height = h;
  d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
  d.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
  D3D11_SUBRESOURCE_DATA pixels {src.bgra_pixels.data(), w * 4, 0};
  ComPtr<ID3D11Texture2D> gpu;
  CHECK(SUCCEEDED(dev->CreateTexture2D(&d, &pixels, &gpu)));
  src.gpu_bgra = gpu.Get();
  SpatialInput mapped;
  const auto *coded = mapped.map(src, w, h);
  CHECK(coded && coded->gpu_bgra);
  auto raw = read(dev.Get(), ctx.Get(), coded->gpu_bgra);
  CHECK(raw.size() == compressed->bgra_pixels.size());
  int worst = 0;
  for (size_t i = 0; i < raw.size(); ++i)
    worst = std::max(worst, std::abs(int(raw[i]) - compressed->bgra_pixels[i]));
  std::printf("GPU vs CPU mapping max channel difference %d\n", worst);
  CHECK(worst <= 4);
  video::SpatialTexture result;
  video::SpatialFilter inverse;
  CHECK(result.ensure(dev.Get(), w, h));
  CHECK(inverse.draw(coded->gpu_bgra, result.target(), {w, w, 0, w, true}, {h, h, 0, h, true}));
  raw = read(dev.Get(), ctx.Get(), result.get());
  CHECK(raw.size() == src.bgra_pixels.size());
  for (unsigned j = y.margin(); j < h - y.margin(); ++j) {
    const auto pos = 4 * (j * w + x.margin());
    CHECK(!std::memcmp(raw.data() + pos, src.pixels().data() + pos, 4 * (w - 2 * x.margin())));
  }
  CHECK(result.ensure(dev.Get(), 1920, 1080));
  CHECK(
      inverse.draw(coded->gpu_bgra, result.target(), {w, 1920, 151, 1618, true}, {h, 1080, 0, 1080, true}));
  raw = read(dev.Get(), ctx.Get(), result.get());
  CHECK(raw.size() == 1920 * 1080 * 4);
  for (unsigned j = 0; j < 1080; ++j) {
    for (unsigned k : {0u, 150u, 1769u, 1919u}) {
      const auto p = (j * 1920 + k) * 4;
      CHECK(!raw[p] && !raw[p + 1] && !raw[p + 2] && raw[p + 3] == 255);
    }
  }
  std::puts("D3D11 forward + inverse central 1:1 exact, resized letterbox clean");
#endif
}
