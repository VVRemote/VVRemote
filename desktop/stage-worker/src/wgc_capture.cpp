#include "wgc_capture.h"

#if defined(_WIN32)
  #include <atomic>
  #include <chrono>

  #if defined(_MSC_VER) && __has_include(<winrt/Windows.Graphics.Capture.h>) && __has_include(<windows.graphics.capture.interop.h>)
    #define VIBE_CPPWINRT 1
    #include <roapi.h>
    #include <winrt/Windows.Foundation.Collections.h>
    #include <winrt/Windows.Foundation.h>
    #include <winrt/Windows.Graphics.Capture.h>
    #if defined(NTDDI_WIN10_CO) && __has_include(<winrt/Windows.Security.Authorization.AppCapabilityAccess.h>)
      #include <winrt/Windows.Security.Authorization.AppCapabilityAccess.h>
      #define VIBE_WGC_BORDER_PERMISSION 1
    #endif
    #include <windows.graphics.capture.interop.h>
    #include <windows.graphics.directx.direct3d11.interop.h>
    #include <winrt/Windows.Graphics.DirectX.Direct3D11.h>
  #endif

namespace vibe::host_daemon {
  #if defined(VIBE_CPPWINRT)
  namespace capture = winrt::Windows::Graphics::Capture;
  namespace directx = winrt::Windows::Graphics::DirectX;
  using SurfaceAccess = ::Windows::Graphics::DirectX::Direct3D11::IDirect3DDxgiInterfaceAccess;

  struct WgcCapture::Impl {
    // Release all projected references before leaving this thread's apartment.
    struct Apartment {
      HRESULT result = RoInitialize(RO_INIT_MULTITHREADED);

      ~Apartment() {
        if (SUCCEEDED(result)) {
          RoUninitialize();
        }
      }
    } apartment;

    struct Wake {
      HANDLE event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
      std::atomic<bool> closed {false};

      ~Wake() {
        if (event) {
          CloseHandle(event);
        }
      }
    };

    std::shared_ptr<Wake> wake = std::make_shared<Wake>();
    capture::GraphicsCaptureItem item {nullptr};
    capture::Direct3D11CaptureFramePool pool {nullptr};
    capture::GraphicsCaptureSession session {nullptr};
    capture::Direct3D11CaptureFrame frame {nullptr};
    winrt::com_ptr<ID3D11Texture2D> texture;
    winrt::event_token arrived {}, closed {};
    winrt::Windows::Graphics::SizeInt32 size {};
    std::chrono::steady_clock::time_point started;
    bool received = false;
    bool reports_damage = false;

    ~Impl() {
      // An already posted event holds only Wake, never the session or owner.
      if (pool && arrived.value) {
        pool.FrameArrived(arrived);
      }
      if (item && closed.value) {
        item.Closed(closed);
      }
      try {
        if (session) {
          session.Close();
        }
      } catch (const winrt::hresult_error &) {}
      try {
        if (pool) {
          pool.Close();
        }
      } catch (const winrt::hresult_error &) {}
    }

    // A background service cannot display a reliable consent prompt. Use
    // the system's existing grant only. Decline WGC before StartCapture()
    // if the OS requires a border; the caller may choose DDA instead.
    bool borderless_allowed() const {
    #if defined(VIBE_WGC_BORDER_PERMISSION)
      using namespace winrt::Windows::Security::Authorization::AppCapabilityAccess;
      const auto capability = AppCapability::Create(L"graphicsCaptureWithoutBorder");
      if (capability.CheckAccess() != AppCapabilityAccessStatus::Allowed) {
        return false;
      }
      const auto request = capture::GraphicsCaptureAccess::RequestAccessAsync(
        capture::GraphicsCaptureAccessKind::Borderless
      );
      if (request.wait_for(std::chrono::milliseconds(250)) != winrt::Windows::Foundation::AsyncStatus::Completed) {
        request.Cancel();
        return false;
      }
      return request.GetResults() == AppCapabilityAccessStatus::Allowed;
    #else
      return false;
    #endif
    }

    bool start(ID3D11Device *device, HMONITOR monitor, HWND window, unsigned fps, bool hdr, bool composite_cursor) {
      if (FAILED(apartment.result) || !wake->event || !capture::GraphicsCaptureSession::IsSupported()) {
        return false;
      }
      if (!borderless_allowed()) {
        return false;
      }
      const auto factory = winrt::get_activation_factory<capture::GraphicsCaptureItem, IGraphicsCaptureItemInterop>();
      auto id = winrt::guid_of<capture::GraphicsCaptureItem>();
      if (monitor) {
        winrt::check_hresult(factory->CreateForMonitor(monitor, id, winrt::put_abi(item)));
      } else {
        winrt::check_hresult(factory->CreateForWindow(window, id, winrt::put_abi(item)));
      }
      size = item.Size();
      if (size.Width < 1 || size.Height < 1) {
        return false;
      }
      winrt::com_ptr<IDXGIDevice> dxgi;
      winrt::check_hresult(device->QueryInterface(IID_PPV_ARGS(dxgi.put())));
      winrt::com_ptr<::IInspectable> inspectable;
      winrt::check_hresult(CreateDirect3D11DeviceFromDXGIDevice(dxgi.get(), inspectable.put()));
      const auto wrapped = inspectable.as<directx::Direct3D11::IDirect3DDevice>();
      pool = capture::Direct3D11CaptureFramePool::CreateFreeThreaded(
        wrapped,
        hdr ? directx::DirectXPixelFormat::R16G16B16A16Float : directx::DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        size
      );
      arrived = pool.FrameArrived([state = wake](auto const &, auto const &) noexcept {
        SetEvent(state->event);
      });
      closed = item.Closed([state = wake](auto const &, auto const &) noexcept {
        state->closed.store(true, std::memory_order_release);
        SetEvent(state->event);
      });
      session = pool.CreateCaptureSession(item);
      // The session picks exactly one cursor compositor, including on local mouse input.
      auto cursor = session.try_as<capture::IGraphicsCaptureSession2>();
      if (!cursor) {
        return false;
      }
      cursor.IsCursorCaptureEnabled(composite_cursor);
      if (cursor.IsCursorCaptureEnabled() != composite_cursor) {
        return false;
      }
    #if defined(VIBE_WGC_BORDER_PERMISSION)
      auto border = session.try_as<capture::IGraphicsCaptureSession3>();
      if (!border) {
        return false;
      }
      border.IsBorderRequired(false);
      if (border.IsBorderRequired()) {
        return false;
      }
    #endif
    #if defined(NTDDI_WIN11_GE)
      if (auto v4 = session.try_as<capture::IGraphicsCaptureSession4>()) {
        try {
          v4.DirtyRegionMode(capture::GraphicsCaptureDirtyRegionMode::ReportOnly);
          reports_damage = true;
        } catch (const winrt::hresult_error &) {}
      }
      if (auto v5 = session.try_as<capture::IGraphicsCaptureSession5>()) {
        try {
          v5.MinUpdateInterval(winrt::Windows::Foundation::TimeSpan {10'000'000 / std::clamp(fps, 15U, 240U)});
        } catch (const winrt::hresult_error &) {}
      }
    #else
      (void) fps;
    #endif
      started = std::chrono::steady_clock::now();
      session.StartCapture();
      return true;
    }

    Result acquire(ID3D11Texture2D *&out, DesktopRect &rect, unsigned wait_ms, DirtyRegions *regions) {
      const auto event = WaitForSingleObject(wake->event, wait_ms);
      if (wake->closed.load(std::memory_order_acquire) || event == WAIT_FAILED) {
        return Result::Lost;
      }
      if (event == WAIT_TIMEOUT) {
        // Only bootstrap has a watchdog. Silence is normal on an idle desktop.
        if (!received && std::chrono::steady_clock::now() - started > std::chrono::milliseconds(240)) {
          return Result::Lost;
        }
        return Result::Idle;
      }

      // Reset before draining. A new callback while we drain stays signalled
      // for the next acquisition, including when the two-frame pool fills.
      ResetEvent(wake->event);
      const DesktopRect full {0, 0, uint32_t(size.Width), uint32_t(size.Height)};
      for (unsigned i = 0; i < 2; ++i) {
        auto next = pool.TryGetNextFrame();
        if (!next) {
          break;
        }
        auto content = next.ContentSize();
        if (content.Width != size.Width || content.Height != size.Height) {
          return Result::Lost;
        }
        if (frame) {
          frame.Close();
        }
        frame = std::move(next);
        DesktopRect dirty {};
    #if defined(NTDDI_WIN11_GE)
        if (reports_damage && received) {
          if (auto v2 = frame.try_as<capture::IDirect3D11CaptureFrame2>()) {
            for (const auto &r : v2.DirtyRegions()) {
              if (r.X < 0 || r.Y < 0 || r.Width <= 0 || r.Height <= 0 ||
                  r.X > size.Width - r.Width || r.Y > size.Height - r.Height) {
                if (regions) {
                  regions->fail();
                }
                dirty = full;
                break;
              }
              const DesktopRect part {uint32_t(r.X), uint32_t(r.Y), uint32_t(r.X + r.Width), uint32_t(r.Y + r.Height)};
              if (regions) {
                regions->add(part);
              }
              dirty.include(part);
            }
          }
        }
    #endif
        if (dirty.empty() && regions) {
          regions->fail();
        }
        rect.include(dirty.empty() ? full : dirty);
      }
      if (!frame) {
        return Result::Idle;
      }
      auto access = frame.Surface().as<SurfaceAccess>();
      winrt::check_hresult(access->GetInterface(IID_PPV_ARGS(texture.put())));
      out = texture.get();
      received = true;
      return Result::Frame;
    }
  };
  #else
  struct WgcCapture::Impl {};
  #endif

  WgcCapture::WgcCapture() = default;
  WgcCapture::~WgcCapture() = default;

  bool WgcCapture::open(ID3D11Device *device, HMONITOR monitor, unsigned fps, bool hdr, bool composite_cursor) {
    close();
  #if defined(VIBE_CPPWINRT)
    try {
      impl_ = std::make_unique<Impl>();
      if (device && monitor && impl_->start(device, monitor, nullptr, fps, hdr, composite_cursor)) {
        return true;
      }
    } catch (const winrt::hresult_error &) {}
  #else
    (void) device;
    (void) monitor;
    (void) fps;
    (void) hdr;
    (void) composite_cursor;
  #endif
    close();
    return false;
  }

  bool WgcCapture::open_test_window(ID3D11Device *device, HWND window, unsigned fps) {
    close();
  #if defined(VIBE_CPPWINRT)
    try {
      impl_ = std::make_unique<Impl>();
      if (device && window && impl_->start(device, nullptr, window, fps, false, false)) {
        return true;
      }
    } catch (const winrt::hresult_error &) {}
  #else
    (void) device;
    (void) window;
    (void) fps;
  #endif
    close();
    return false;
  }

  bool WgcCapture::active() const noexcept {
    return impl_ != nullptr;
  }

  HANDLE WgcCapture::ready_event() const noexcept {
  #if defined(VIBE_CPPWINRT)
    return impl_ ? impl_->wake->event : nullptr;
  #else
    return nullptr;
  #endif
  }

  void WgcCapture::release() noexcept {
  #if defined(VIBE_CPPWINRT)
    if (impl_) {
      impl_->texture = nullptr;
      if (impl_->frame) {
        try {
          impl_->frame.Close();
        } catch (const winrt::hresult_error &) {}
        impl_->frame = nullptr;
      }
    }
  #endif
  }

  void WgcCapture::close() noexcept {
    release();
    impl_.reset();
  }

  WgcCapture::Result WgcCapture::acquire(ID3D11Texture2D *&texture, DesktopRect &damage, unsigned wait_ms, DirtyRegions *regions) {
    texture = nullptr;
    damage = {};
  #if defined(VIBE_CPPWINRT)
    try {
      if (impl_) {
        return impl_->acquire(texture, damage, wait_ms, regions);
      }
    } catch (const winrt::hresult_error &) {}
  #else
    (void) wait_ms;
    (void) regions;
  #endif
    return Result::Lost;
  }

}  // namespace vibe::host_daemon
#endif
