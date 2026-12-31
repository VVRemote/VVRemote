#include "d3d11_damage.h"
#include "frame_reuse.h"
#include <vector>
#include <cstdio>
using Microsoft::WRL::ComPtr;
using namespace vibe;

#include <cstdlib>
#include <random>
using Rect = host_daemon::DesktopRect;
constexpr unsigned W = 521, H = 273;
static bool eq(Rect a, Rect b) {
  return a.left == b.left && a.right == b.right && a.top == b.top && a.bottom == b.bottom;
}
static unsigned cpu_ref(const std::vector<uint32_t> &ref, const std::vector<uint32_t> &img, Rect r,
                        Rect &bounds) {
  if (r.empty() || r.right > W || r.bottom > H) r = {0, 0, W, H};
  unsigned count = 0;
  for (unsigned y = r.top; y < r.bottom; y += 8)
    for (unsigned x = r.left; x < r.right; x += 8) {
      bool diff = false;
      unsigned endx = std::min(x + 8, r.right), endy = std::min(y + 8, r.bottom);
      for (unsigned j = y; j < endy && !diff; j++)
        for (unsigned i = x; i < endx; i++)
          if ((ref[j * W + i] ^ img[j * W + i]) & 0x00ffffff) {
            diff = true;
            break;
          }
      if (diff) {
        bounds.include({x, y, endx, endy});
        ++count;
      }
    }
  const unsigned tiles = ((W + 7) / 8) * ((H + 7) / 8);
  return (count * 1000 + tiles - 1) / tiles;
}
int main(int argc, char **argv) {
  unsigned n = argc > 1 ? std::atoi(argv[1]) : 1200;
  std::mt19937 rng(12345);
  ComPtr<ID3D11Device> dev;
  ComPtr<ID3D11DeviceContext> ctx;
  if (FAILED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
                               D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                               nullptr, 0, D3D11_SDK_VERSION, &dev, nullptr, &ctx)))
    return 77;
  std::vector<uint32_t> ref(W * H);
  for (auto &pixel : ref) pixel = rng();
  D3D11_TEXTURE2D_DESC desc {};
  desc.Width = W;
  desc.Height = H;
  desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
  desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  desc.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
  D3D11_SUBRESOURCE_DATA data {ref.data(), W * 4, 0};
  ComPtr<ID3D11Texture2D> baseline, now;
  if (FAILED(dev->CreateTexture2D(&desc, &data, &baseline)) ||
      FAILED(dev->CreateTexture2D(&desc, nullptr, &now)))
    return 78;
  host_daemon::D3D11Damage orig;
  host_daemon::D3D11Damage v4;
  unsigned steady = 0, changed = 0;
  for (unsigned i = 0; i < n; i++) {
    auto img = ref;
    unsigned x = rng() % W, y = rng() % H;
    Rect r {x, y, x + 1 + (unsigned)rng() % (W - x), y + 1 + (unsigned)rng() % (H - y)};
    if (i % 6 == 0)
      r = {0, 0, W, H};
    else if (i % 6 == 1)
      r = {W - 1, H - 1, W, H};
    else if (i % 6 == 2)
      r = {x, y, W, H};
    else if (i % 6 == 3)
      r = {x, y, std::min(W, x + 33u), std::min(H, y + 17u)};
    const auto first = r.top * W + r.left;
    const auto last = (r.bottom - 1) * W + r.right - 1;
    switch (i % 11) {
    case 0:
      break;
    case 1:
      for (auto &p : img) p ^= 0xff000000u;
      break;
    case 2:
      img[first] ^= 1u;
      break;
    case 3:
      img[last] ^= 0x10000u;
      break;
    case 4:
      img[first] ^= 0x100u;
      img[last] ^= 0x010000u;
      break;
    case 5:
      for (auto &p : img) p ^= 0x010101;
      break;
    case 6:
      for (unsigned j = 0; j < 32; j++)
        img[(r.top + rng() % r.height()) * W + r.left + rng() % r.width()] ^= 0xff010203u;
      break;
    case 7:
      for (unsigned j = 0; j < W * H; j += 7) img[j] ^= 0x04;
      break;
    case 8:
      if (r.right < W) img[r.top * W + r.right] ^= 1;
      if (r.bottom < H) img[r.bottom * W + r.left] ^= 2;
      break;
    case 9:
      r = {};
      img[(rng() % (W * H))] ^= 0xffu;
      break;
    case 10:
      r = {13, 17, W + 1, H + 1};
      img[0] ^= 0xf0u;
      break;
    }
    ctx->UpdateSubresource(now.Get(), 0, nullptr, img.data(), W * 4, 0);
    Rect exp {};
    const auto expected = cpu_ref(ref, img, r, exp);
    if (expected)
      ++changed;
    else
      ++steady;
    auto test = [&](auto &diff, const char *name, bool fast) {
      auto b = r;
      auto c = diff.classify(dev.Get(), ctx.Get(), now.Get(), baseline.Get(), 1, &b, fast);
      if (fast != diff.parallel_active()) return false;
      if (c != expected || !eq(b, exp)) {
        std::fprintf(stderr, "%s sample %u expected=%u (%u,%u,%u,%u) got=%u (%u,%u,%u,%u)\n", name, i,
                     expected, exp.left, exp.top, exp.right, exp.bottom, c, b.left, b.top, b.right,
                     b.bottom);
        return false;
      }
      return true;
    };
    if (!test(orig, "baseline", false) || !test(v4, "parallel", true)) return 1;
  }
  for (bool fast : {false, true}) {
    host_daemon::FrameReuse reuse;
    host_daemon::D3D11Damage check;
    const Rect r {W - 11, H - 9, W, H};
    const D3D11_BOX dot {W - 1, H - 1, 0, W, H, 1};
    auto other = ref.back() ^ 0x00010000;
    ctx->CopyResource(now.Get(), baseline.Get());
    const auto before = [&](Rect box) {
      reuse.before_write(dev.Get(), ctx.Get(), now.Get(), box, W, H, true);
    };
    const auto same = [&]() { return reuse.same(check, dev.Get(), ctx.Get(), now.Get(), fast); };
    reuse.committed();
    before(r);
    ctx->UpdateSubresource(now.Get(), 0, &dot, &other, 4, 0);
    if (same()) return 9;
    before(r);
    if (same()) return 10; // a single changed red channel must survive
    ctx->UpdateSubresource(now.Get(), 0, &dot, &ref.back(), 4, 0);
    if (!same()) return 11;
    before({0, 0, 1, 1});
    if (same()) return 12; // outside the cache, don't guess
    reuse.committed();
    if (same()) return 13;
  }
  for (bool fast : {false, true}) {
    host_daemon::D3D11Damage diff;
    ctx->CopyResource(now.Get(), baseline.Get());
    const D3D11_BOX boxes[] = {{13, 11, 0, 14, 12, 1}, {W - 2, H - 2, 0, W - 1, H - 1, 1}};
    for (auto b : boxes) {
      uint32_t value = ref[b.top * W + b.left] ^ 0x00000001u;
      ctx->UpdateSubresource(now.Get(), 0, &b, &value, 4, 0);
    }
    host_daemon::DirtyRegions regions;
    Rect bounds {0, 0, W, H};
    if (!diff.classify(dev.Get(), ctx.Get(), now.Get(), baseline.Get(), 1000, &bounds, fast, nullptr, 0, 0,
                       &regions) ||
        regions.count != 2 || regions.bounds() != bounds || regions.area() > 128)
      return 14;
  }
  // A full invalidation over a partially changing view is still exact.
  {
    host_daemon::D3D11Damage window;
    auto pixels = ref;
    for (unsigned y = 0; y < H; ++y)
      for (unsigned x = 0; x < W / 4; ++x) pixels[y * W + x] ^= 0x00ffffff;
    ctx->UpdateSubresource(now.Get(), 0, nullptr, pixels.data(), W * 4, 0);
    for (int i = 0; i < 12; ++i) {
      Rect b {0, 0, W, H};
      host_daemon::DamageTiming tm {};
      auto coverage = window.classify(dev.Get(), ctx.Get(), now.Get(), baseline.Get(), 1000,
          &b, true, nullptr, 0, 0, nullptr, true, nullptr, true, &tm);
      if (!coverage || coverage >= 500 || tm.conservative || b.right >= W / 2) return 19;
    }
  }
  // Dense motion can defer classification. Even when an older query
  // reports zero changes, the next one-pixel edit must be delivered.
  for (bool fast : {false, true}) {
    host_daemon::D3D11Damage adaptive;
    unsigned conservative = 0;
    auto changed = ref;
    for (auto &value : changed) value ^= 0x00ffffff;
    for (int i = 0; i < 18; ++i) {
      const bool full = i < 9;
      auto &pixels = full ? changed : ref;
      ctx->UpdateSubresource(now.Get(), 0, nullptr, pixels.data(), W * 4, 0);
      const bool dot = i == 11;
      if (dot) {
        const D3D11_BOX at {W - 1, H - 1, 0, W, H, 1};
        uint32_t one = ref.back() ^ 1U;
        ctx->UpdateSubresource(now.Get(), 0, &at, &one, 4, 0);
      }
      Rect b {0, 0, W, H};
      host_daemon::DamageTiming tm {};
      host_daemon::DirtyRegions parts;
      const auto delta = adaptive.classify(dev.Get(), ctx.Get(), now.Get(), baseline.Get(), 1000,
          &b, fast, nullptr, 0, 0, &parts, true, nullptr, true, &tm);
      if ((dot || full) && !delta) return 16;
      if (tm.conservative) {
        ++conservative;
        if (delta != 1000 || b != Rect{0, 0, W, H} || parts.complete) return 17;
      }
      if (i >= 13 && delta) return 18;
    }
    // Some software drivers take longer than the motion sampling window.
    std::printf("motion fallback (%d) = %u\n", int(fast), conservative);
  }
  // A page switch may be followed by repeated full-screen invalidations.
  // Exact reuse must not send 15 stale motion samples after the switch.
  for (bool fast : {false, true}) {
    host_daemon::D3D11Damage check;
    for (unsigned i = 0; i < 48; ++i) {
      auto pixels = ref;
      if (i % 12 == 0)
        for (auto &value : pixels) value ^= 0x00ffffff;
      ctx->UpdateSubresource(now.Get(), 0, nullptr, pixels.data(), W * 4, 0);
      Rect bounds {0, 0, W, H};
      auto delta = check.classify(dev.Get(), ctx.Get(), now.Get(), baseline.Get(), 1000, &bounds, fast,
                                  nullptr, 0, 0, nullptr, true);
      if (bool(delta) != (i % 12 == 0)) return 15;
    }
  }
  std::printf(
      "seed=12345 width=%u height=%u cases=%u changed=%u same=%u kernels=baseline,parallel mismatch=0\n", W,
      H, n, changed, steady);
}
