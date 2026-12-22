#pragma once
#include "d3d11_damage.h"
#include "desktop_cadence.h"
#include "frame_pacer.h"
#include "host_video_encoder.h"
#include "video_engine_meter.h"

#include <array>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <string_view>
#include <vector>

using Microsoft::WRL::ComPtr;
using namespace vibe;
using namespace std::chrono_literals;
using Clock = video::FrameDeadline::Clock;

namespace {
  constexpr unsigned width = 3200, height = 2136, requested = 144, rate = 50000;

  uint64_t cpu_us() {
    FILETIME create, exit, kernel, user;
    GetProcessTimes(GetCurrentProcess(), &create, &exit, &kernel, &user);
    const auto value = [](FILETIME f) { return (uint64_t(f.dwHighDateTime) << 32) + f.dwLowDateTime; };
    return (value(kernel) + value(user)) / 10;
  }

  struct Scene {
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    ComPtr<ID3D11Texture2D> snapshot;
    std::array<ComPtr<ID3D11Texture2D>, 4> images;
    host_daemon::CapturedDesktopFrame frame {};
    host_daemon::HostVideoEncoder encoder;
    video::VideoEngineMeter meter;

    bool create(bool configure_encoder=true) {
      if (FAILED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0,
            D3D11_SDK_VERSION, &device, nullptr, &context))) return false;
      D3D11_TEXTURE2D_DESC desc {};
      desc.Width = width;
      desc.Height = height;
      desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
      desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
      desc.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
      std::vector<uint32_t> pixels(width * height);
      for (unsigned i = 0; i < images.size(); ++i) {
        for (unsigned y = 0; y < height; ++y) {
          for (unsigned x = 0; x < width; ++x) {
            auto xx = x + (i >= 2 ? 8 * i : 0);
            auto rgb = ((xx / 32 + y / 32) & 1) ? 0xffc39381U : 0xff164265U;
            if (x > 800 && x <= 912 && y > 600 && y <= 632) rgb = i == 0 ? 0xff00b597 : 0xffc04022;
            pixels[y * width + x] = rgb;
          }
        }
        const D3D11_SUBRESOURCE_DATA data {pixels.data(), width * 4, 0};
        if (FAILED(device->CreateTexture2D(&desc, &data, &images[i]))) return false;
      }
      if (FAILED(device->CreateTexture2D(&desc, nullptr, &snapshot))) return false;
      frame.width = width;
      frame.height = height;
      frame.gpu_bgra = snapshot.Get();
      if (configure_encoder && !encoder.configure(width, height, requested, rate, false, &frame)) return false;
      if (!meter.bind(snapshot.Get())) std::fprintf(stderr, "No video engine counters\n");
      return !configure_encoder || encoder.uses_gpu_input();
    }
  };
}
