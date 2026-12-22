#include "host_spatial_input.h"

#include <cstring>

namespace vibe::host_daemon {
  const CapturedDesktopFrame *SpatialInput::map(const CapturedDesktopFrame &frame, unsigned width,
                                                unsigned height) {
    if (!frame.width || !frame.height || frame.width > 16384 || frame.height > 16384 || width > 8192 ||
        height > 8192 || width < 320 || height < 240)
      return nullptr;
    StreamViewport v {0, 0, int(frame.width), int(frame.height)};
    v.fit(int(width), int(height), frame.stretch_to_fit);
    const video::SpatialAxis x {width, frame.width, unsigned(v.left), unsigned(v.content_w)};
    const video::SpatialAxis y {height, frame.height, unsigned(v.top), unsigned(v.content_h)};
    if (!x.valid() || !y.valid()) return nullptr;
    coded_.width = x.size();
    coded_.height = y.size();
    coded_.stride_bytes = x.size() * 4;
    coded_.experiments = frame.experiments;
    coded_.stretch_to_fit = true;
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    if (frame.gpu_bgra) {
      Microsoft::WRL::ComPtr<ID3D11Device> device;
      frame.gpu_bgra->GetDevice(&device);
      D3D11_TEXTURE2D_DESC d {};
      frame.gpu_bgra->GetDesc(&d);
      if (d.Format != DXGI_FORMAT_B8G8R8A8_UNORM || d.Width != frame.width || d.Height != frame.height ||
          !output_.ensure(device.Get(), x.size(), y.size()) ||
          !filter_.draw(frame.gpu_bgra, output_.target(), x, y))
        return nullptr;
      coded_.gpu_bgra = output_.get();
      return &coded_;
    }
    coded_.gpu_bgra = nullptr;
#endif
    return cpu(frame, x, y) ? &coded_ : nullptr;
  }

  void SpatialInput::Axis::set(video::SpatialAxis next) {
    if (next == spec) return;
    spec = next;
    const auto point = [&](float pos) {
      const double t = std::clamp(double(pos) * spec.extent - .5, 0., spec.extent - 1.);
      const auto a = unsigned(t);
      return Point {a, std::min(a + 1, spec.extent - 1), unsigned(std::lround((t - a) * 256))};
    };
    table.resize(spec.size());
    for (unsigned i = 0; i < spec.size(); ++i) {
      const auto tap = spec.tap(i);
      table[i] = {point(tap.first), point(tap.second), unsigned(std::lround(256 * tap.mix)),
                  unsigned(std::lround(256 * tap.coverage))};
    }
  }

  bool SpatialInput::cpu(const CapturedDesktopFrame &frame, video::SpatialAxis x, video::SpatialAxis y) {
    const auto src = frame.pixels();
    if (frame.stride_bytes < x.extent * 4 || src.size() < size_t(frame.stride_bytes) * y.extent)
      return false;
    x_.set(x);
    y_.set(y);
    coded_.bgra_pixels.resize(size_t(coded_.stride_bytes) * coded_.height);
    const auto blend = [](uint32_t a, uint32_t b, unsigned t) {
      constexpr uint32_t rb = 0x00ff00ff;
      const uint32_t red_blue = (((a & rb) * (256 - t) + (b & rb) * t + 0x00800080) >> 8) & rb;
      const uint32_t green = ((((a >> 8) & 255) * (256 - t) + ((b >> 8) & 255) * t + 128) & 0xff00);
      return 0xff000000u | red_blue | green;
    };
    auto *out = coded_.bgra_pixels.data();
    for (const auto &v : y_.table) {
      for (const auto &u : x_.table) {
        const auto row = [&](unsigned py) {
          const auto *p = src.data() + size_t(frame.stride_bytes) * py;
          const auto texel = [&](unsigned px) {
            uint32_t value;
            std::memcpy(&value, p + 4 * px, 4);
            return value;
          };
          const auto sample = [&](const Axis::Point &pt) {
            auto a = texel(pt.a);
            return pt.t ? blend(a, texel(pt.b), pt.t) : a;
          };
          auto a = sample(u.first);
          return u.mix ? blend(a, sample(u.second), u.mix) : a;
        };
        const auto sample = [&](const Axis::Point &pt) {
          auto a = row(pt.a);
          return pt.t ? blend(a, row(pt.b), pt.t) : a;
        };
        const auto weight = (u.weight * v.weight + 128) >> 8;
        uint32_t value = 0xff000000;
        if (weight) {
          value = sample(v.first);
          if (v.mix) value = blend(value, sample(v.second), v.mix);
          if (weight != 256) value = blend(0, value, weight);
          value |= 0xff000000;
        }
        std::memcpy(out, &value, 4);
        out += 4;
      }
    }
    return true;
  }
} // namespace vibe::host_daemon
