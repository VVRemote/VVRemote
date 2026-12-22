// An inferred motion is only legal if replaying the exact move and exposed
// strip against the previous image reconstructs every pixel of this update.
#include "d3d11_scroll.h"
#include <cstdio>
#include <cstdlib>
#include <random>
#include <vector>

namespace {
  using Microsoft::WRL::ComPtr;
  using namespace vibe::host_daemon;
  constexpr unsigned W = 521, H = 281;

  bool same_rgb(unsigned a, unsigned b) { return ((a ^ b) & 0xffffffu) == 0; }

  int verify(unsigned rounds, D3D_DRIVER_TYPE type) {
    std::mt19937 random(8513);
    ComPtr<ID3D11Device> dev;
    ComPtr<ID3D11DeviceContext> ctx;
    if (FAILED(D3D11CreateDevice(nullptr, type, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        nullptr, 0, D3D11_SDK_VERSION, &dev, nullptr, &ctx)) ||
        dev->GetFeatureLevel() < D3D_FEATURE_LEVEL_11_0) return 77;
    D3D11_TEXTURE2D_DESC desc {};
    desc.Width = W;
    desc.Height = H;
    desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
    desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    std::vector<uint32_t> base(W * H);
    for (auto &p : base) p = random();
    D3D11_SUBRESOURCE_DATA src {base.data(), W * 4, 0};
    ComPtr<ID3D11Texture2D> previous, current;
    ComPtr<ID3D11ShaderResourceView> before, after;
    if (FAILED(dev->CreateTexture2D(&desc, &src, &previous)) ||
        FAILED(dev->CreateTexture2D(&desc, nullptr, &current)) ||
        FAILED(dev->CreateShaderResourceView(previous.Get(), nullptr, &before)) ||
        FAILED(dev->CreateShaderResourceView(current.Get(), nullptr, &after))) return 1;
    D3D11Scroll detector;
    if (detector.ready()) return 10;
    detector.prepare(dev.Get(), ctx.Get(), previous.Get());
    if (!detector.ready()) return 11;
    // More idle polls must leave the detector ready and must not charge
    // the dummy work to the failed-search cooldown of a real scroll.
    detector.prepare(dev.Get(), ctx.Get(), previous.Get());
    DesktopMoves out;
    const auto detect = [&](DesktopRect r) {
      return detector.find(dev.Get(), ctx.Get(), after.Get(), before.Get(), r, out);
    };
    for (unsigned i = 0; i < rounds; ++i) {
      const unsigned x0 = random() % 43, y0 = random() % 29;
      DesktopRect r {x0, y0, x0 + 325 + unsigned(random() % 150), y0 + 163 + unsigned(random() % 58)};
      const int d = (1 + int(i / 4 % 32)) * ((i & 2) ? -1 : 1);
      const int dx = i & 1 ? d : 0, dy = i & 1 ? 0 : d;
      auto image = base;
      for (unsigned y = r.top; y < r.bottom; ++y) for (unsigned x = r.left; x < r.right; ++x) {
        const unsigned sx = x + dx, sy = y + dy;
        image[y * W + x] = sx >= r.left && sx < r.right && sy >= r.top && sy < r.bottom
          ? base[sy * W + sx] ^ 0xa5000000U : random();
      }
      ctx->UpdateSubresource(current.Get(), 0, nullptr, image.data(), W * 4, 0);
      out.clear();
      // A rejected sample suppresses at most seven subsequent searches.
      for (unsigned attempt = 0; attempt < 8 && !detect(r); ++attempt) {}
      if (out.count != 1 || out.pixels.count != 1) {
        std::fprintf(stderr, "Missing scroll %u, dx=%d, dy=%d\n", i, dx, dy);
        return 2;
      }
      const auto &m = out.items[0];
      const auto strip = out.pixels.bounds();
      if (int(m.from.left) - int(m.to.left) != dx || int(m.from.top) - int(m.to.top) != dy ||
          !r.contains(strip) || m.to.area() + strip.area() != r.area() || !m.to.intersection(strip).empty())
        return 3;
      for (auto y = m.to.top; y < m.to.bottom; ++y) for (auto x = m.to.left; x < m.to.right; ++x) {
        const auto idx = (y + dy) * W + (x + dx);
        if (idx >= base.size() || !same_rgb(image[y * W + x], base[idx])) return 4;
      }
      if (detect(r) || out.count != 1) return 5; // never override native metadata
      const unsigned bad_x = m.to.left + random() % m.to.width();
      const unsigned bad_y = m.to.top + random() % m.to.height();
      image[bad_y * W + bad_x] ^= 1u;
      ctx->UpdateSubresource(current.Get(), 0, nullptr, image.data(), W * 4, 0);
      out.clear();
      if (detect(r) || out.count || out.pixels.count) return 6;
    }
    ctx->CopyResource(current.Get(), previous.Get());
    for (int i = 0; i < 10; ++i) if (detect({0, 0, W, H})) return 7;
    std::printf("verified translations=%u, single-pixel mismatches rejected=%u, hardware=%d\n",
                rounds, rounds, type == D3D_DRIVER_TYPE_HARDWARE);
    return 0;
  }
}

int main(int argc, char **argv) {
  const unsigned n = argc > 1 ? std::clamp(std::atoi(argv[1]), 128, 16384) : 256;
  const auto rc = verify(n, D3D_DRIVER_TYPE_HARDWARE);
  return rc == 77 ? verify(n, D3D_DRIVER_TYPE_WARP) : rc;
}
