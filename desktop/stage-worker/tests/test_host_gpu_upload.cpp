#include "host_gpu_upload.h"

#if defined(_WIN32)
#include "win_render_adapter.h"
#include <cstdio>
#include <cstring>

using namespace vibe::host_daemon;
using Microsoft::WRL::ComPtr;

namespace {
  uint64_t device_id(ID3D11Device *device) {
    ComPtr<IDXGIDevice> gpu;
    ComPtr<IDXGIAdapter> adapter;
    DXGI_ADAPTER_DESC desc {};
    if (!device || FAILED(device->QueryInterface(IID_PPV_ARGS(&gpu))) ||
        FAILED(gpu->GetAdapter(&adapter)) || FAILED(adapter->GetDesc(&desc))) return 0;
    return std::bit_cast<uint64_t>(desc.AdapterLuid);
  }

  bool matches(ID3D11Texture2D *texture, uint64_t wanted, DXGI_FORMAT fmt, UINT w, UINT h,
               const uint8_t *data, UINT pitch) {
    if (!texture) return false;
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    texture->GetDevice(&device);
    if (device_id(device.Get()) != wanted) return false;
    device->GetImmediateContext(&context);
    D3D11_TEXTURE2D_DESC desc {};
    texture->GetDesc(&desc);
    if (desc.Width != w || desc.Height != h || desc.Format != fmt) return false;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    desc.BindFlags = 0;
    ComPtr<ID3D11Texture2D> read;
    if (FAILED(device->CreateTexture2D(&desc, nullptr, &read))) return false;
    context->CopyResource(read.Get(), texture);
    D3D11_MAPPED_SUBRESOURCE pixels {};
    if (FAILED(context->Map(read.Get(), 0, D3D11_MAP_READ, 0, &pixels))) return false;
    const auto width = w * (fmt == DXGI_FORMAT_R16G16B16A16_FLOAT ? 8u : 4u);
    bool ok = true;
    for (UINT y = 0; y < h; ++y) {
      if (std::memcmp(static_cast<uint8_t *>(pixels.pData) + size_t(y) * pixels.RowPitch,
                      data + size_t(y) * pitch, width) != 0) ok = false;
    }
    context->Unmap(read.Get(), 0);
    return ok;
  }
}

#define CHECK(expr) do { if (!(expr)) { std::fprintf(stderr, "GPU upload failure at line %d\n", __LINE__); return 1; } } while (false)
int main() {
  HostGpuUpload upload;
  CapturedDesktopFrame frame;
  frame.width = 66;
  frame.height = 38;
  frame.stride_bytes = 66 * 4 + 28;
  frame.stretch_to_fit = true;
  frame.experiments = 3;
  frame.sdr_white = 1.25f;
  frame.bgra_pixels.resize(size_t(frame.stride_bytes) * frame.height);
  for (size_t i = 0; i < frame.bgra_pixels.size(); ++i) frame.bgra_pixels[i] = uint8_t(i * 37);
  CHECK(upload.input(frame, 0) == &frame && !frame.gpu_bgra);
  CHECK(!upload.input(frame, UINT64_MAX) && !upload.prepare(frame, UINT64_MAX) && !frame.gpu_bgra);

  // On a single-GPU machine use the system software adapter as an independent
  // producer. Its LUID is different and it cannot share capture resources.
  const auto devices = render_adapter::enumerate();
  ComPtr<ID3D11Device> source;
  const auto device = devices.size() > 1 ? devices[1].adapter.Get() : nullptr;
  if (FAILED(D3D11CreateDevice(device, device ? D3D_DRIVER_TYPE_UNKNOWN : D3D_DRIVER_TYPE_WARP,
        nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0, D3D11_SDK_VERSION,
        &source, nullptr, nullptr))) return 77;
  const auto from = device_id(source.Get());
  CHECK(from);
  D3D11_TEXTURE2D_DESC desc {};
  desc.Width = frame.width;
  desc.Height = frame.height;
  desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
  desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
  D3D11_SUBRESOURCE_DATA data {frame.bgra_pixels.data(),frame.stride_bytes,0};
  ComPtr<ID3D11Texture2D> original;
  CHECK(SUCCEEDED(source->CreateTexture2D(&desc, &data, &original)));
  frame.gpu_bgra = original.Get();
  CHECK(upload.input(frame, from) == &frame && upload.prepare(frame,from) && frame.gpu_bgra == original.Get());
  if (devices.empty()) {
    std::puts("Same-device passthrough passed; no hardware destination available");
    return 77;
  }
  const auto to = devices[0].id;
  CHECK(from != to);
  const auto *view = upload.input(frame, to);
  CHECK(view && view != &frame && view->bgra_pixels.empty() && frame.gpu_bgra == original.Get());
  CHECK(view->stretch_to_fit && view->sdr_white == frame.sdr_white && view->experiments == frame.experiments);
  CHECK(matches(view->gpu_bgra, to, desc.Format, desc.Width, desc.Height, frame.bgra_pixels.data(), data.SysMemPitch));
  ComPtr<ID3D11Texture2D> reused(view->gpu_bgra);
  frame.gpu_bgra = nullptr;
  frame.bgra_pixels[3] ^= 0xff;
  view = upload.input(frame,to);
  CHECK(view && view->gpu_bgra == reused.Get() && !frame.gpu_bgra);
  CHECK(matches(view->gpu_bgra,to,desc.Format,desc.Width,desc.Height,frame.bgra_pixels.data(),data.SysMemPitch));
  frame.bgra_pixels[3] ^= 0xff;
  CHECK(matches(original.Get(),from,desc.Format,desc.Width,desc.Height,frame.bgra_pixels.data(),data.SysMemPitch));
  frame.gdi_bgra = std::span<const uint8_t>(frame.bgra_pixels).first(10);
  CHECK(!upload.prepare(frame,to) && !frame.gpu_bgra);
  frame.gdi_bgra = frame.bgra_pixels;
  frame.stride_bytes = desc.Width * 4 - 1;
  CHECK(!upload.input(frame,to));
  frame.stride_bytes = data.SysMemPitch;
  CHECK(upload.prepare(frame,to) && frame.gpu_bgra == reused.Get());
  CHECK(upload.input(frame,to) == &frame);
  CHECK(upload.input(frame,0) == &frame && !upload.prepare(frame,UINT64_MAX));
  CHECK(matches(frame.gpu_bgra,to,desc.Format,desc.Width,desc.Height,frame.bgra_pixels.data(),data.SysMemPitch));

  std::vector<uint8_t> fp16(80 * 8 * 48);
  desc.Width = frame.width = 80;
  desc.Height = frame.height = 48;
  desc.Format = DXGI_FORMAT_R16G16B16A16_FLOAT;
  for (size_t i = 0; i < fp16.size(); ++i) fp16[i] = uint8_t(i * 53);
  data = {fp16.data(), 80 * 8, 0};
  frame.gdi_bgra = {};
  for (int i = 0; i < 4; ++i) {
    fp16[5] ^= 0x2a;
    CHECK(SUCCEEDED(source->CreateTexture2D(&desc, &data, original.ReleaseAndGetAddressOf())));
    frame.gpu_bgra = original.Get();
    view = upload.input(frame,to);
    CHECK(view && view->stride_bytes == 80 * 8 && view->gpu_bgra != original.Get());
    CHECK(matches(view->gpu_bgra,to,desc.Format,desc.Width,desc.Height,fp16.data(),data.SysMemPitch));
  }
  ++frame.width;
  CHECK(!upload.input(frame,to));
  --frame.width;
  CHECK(upload.input(frame,from) == &frame);
  upload.reset();
  CHECK(upload.input(frame,to));
  std::puts("GPU selection, passthrough, padded CPU rows, BGRA and FP16 transfers passed");
  return 0;
}
#else
int main() { return 77; }
#endif
