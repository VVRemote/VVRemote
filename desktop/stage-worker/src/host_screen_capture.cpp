/**
 * @file desktop/stage-worker/src/host_screen_capture.cpp
 * @brief Implementation of `HostScreenCapturer` (DXGI Desktop Duplication + Win32 GDI + Linux X11 + BMP preview).
 */
#include "host_screen_capture.h"
#include "performance_features.h"
#include "host_gdi_surface.h"
#include "d3d11_damage.h"
#include "dda_cursor.h"
#include "frame_reuse.h"
#include "d3d11_sdr.h"
#include "wgc_capture.h"
#include "host_winlogon_capture.h"
#include "host_win_session.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cstring>
#include <utility>

#if defined(_WIN32)
  #include <windows.h>
  #include <d3d11.h>
  #include <dxgi1_6.h>
  #include <wrl/client.h>
  #include "host_capture_adapter.h"
#elif defined(__APPLE__)
  #include "host_apple_capture.h"
#elif defined(VIBE_HAS_X11)
  #include "host_x11_capture.h"
#endif

namespace vibe::host_daemon {

  namespace {

    uint64_t now_steady_us() noexcept {
      using namespace std::chrono;
      return static_cast<uint64_t>(
        duration_cast<microseconds>(steady_clock::now().time_since_epoch()).count()
      );
    }

    std::string base64_encode(const uint8_t *data, std::size_t len) {
      static constexpr char kTable[] =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
      std::string out;
      out.reserve(((len + 2U) / 3U) * 4U);
      for (std::size_t i = 0; i < len; i += 3U) {
        const uint32_t b0 = data[i], b1 = (i + 1U < len) ? data[i + 1U] : 0U;
        const uint32_t b2 = (i + 2U < len) ? data[i + 2U] : 0U;
        const uint32_t triple = (b0 << 16U) | (b1 << 8U) | b2;
        out.push_back(kTable[(triple >> 18U) & 0x3FU]);
        out.push_back(kTable[(triple >> 12U) & 0x3FU]);
        out.push_back((i + 1U < len) ? kTable[(triple >> 6U) & 0x3FU] : '=');
        out.push_back((i + 2U < len) ? kTable[triple & 0x3FU] : '=');
      }
      return out;
    }

    void render_synthetic_fallback_bgra(uint32_t tick, CapturedDesktopFrame &out_frame) {
      constexpr uint32_t w = 1280U, h = 720U;
      out_frame.width = w; out_frame.height = h; out_frame.stride_bytes = w * 4U;
      out_frame.is_duplicate_idle = false; out_frame.backend_name = "headless-synthetic";
      out_frame.bgra_pixels.resize(static_cast<std::size_t>(w) * h * 4U);
      for (uint32_t y = 0; y < h; ++y) {
        uint8_t *row = out_frame.bgra_pixels.data() + static_cast<std::size_t>(y) * out_frame.stride_bytes;
        for (uint32_t x = 0; x < w; ++x) {
          row[x * 4U + 0U] = static_cast<uint8_t>((x + tick * 4U) & 0xFFU);
          row[x * 4U + 1U] = static_cast<uint8_t>((y + tick * 2U) & 0xFFU);
          row[x * 4U + 2U] = static_cast<uint8_t>(((x ^ y) + tick) & 0x7FU);
          row[x * 4U + 3U] = 0xFFU;
        }
      }
    }

  }  // namespace

  struct HostScreenCapturer::Impl {
    StreamViewport viewport {};
    std::wstring device_name;
    uint32_t synthetic_tick = 0;
    std::string backend_label = "initializing";
#if defined(__APPLE__)
    AppleScreenCapture apple;
    uint32_t display_id = 0;
#endif

#if defined(_WIN32)
    bool virtual_only = false;
    [[nodiscard]] WindowsCaptureTarget target() const noexcept {
      return {device_name, viewport, virtual_only};
    }

    Microsoft::WRL::ComPtr<ID3D11Device> d3d_dev;
    Microsoft::WRL::ComPtr<ID3D11DeviceContext> d3d_ctx;
    Microsoft::WRL::ComPtr<IDXGIOutputDuplication> dupl;
    Microsoft::WRL::ComPtr<ID3D11Texture2D> staging_tex;
    Microsoft::WRL::ComPtr<ID3D11Texture2D> gpu_cache;
    uint32_t dupl_display_index = 0xFFFFFFFFU;
    uint32_t dupl_w = 0;
    uint32_t dupl_h = 0;
    bool dxgi_unavailable = false;
    CaptureAdapter binding;
    uint64_t adapter_id = 0;
    DdaRetry dda_retry;
    bool capture_only = false;
    bool have_snapshot = false;
    bool masked_content = false;
    std::array<GdiSurface, 2> gdi;
    unsigned next_gdi = 0;
    D3D11Damage damage;
    DdaCursor cursor;
    FrameReuse reuse;
    WgcCapture wgc;
    WinlogonSharedCapturer winlogon;
    bool duplicate_wake = false;
    MonitorColor color {};
    ScRgbToSdr sdr;
    CapturePolicy policy;
    SystemCaptureRetry system_retry;
    CaptureSource selected = CaptureSource::Blocked;
    DesktopState desktop = DesktopState::Inaccessible;
    bool direct_desktop = false;
    StreamCaptureOptions previous {};
    bool pending_reset = true;

    static DesktopState current_desktop(bool *direct_access = nullptr) noexcept {
      if (direct_access) *direct_access = false;
      if (!win_session::is_current_session_wts_active()) {
        return WinlogonSharedCapturer::is_broker_desktop_available() ? DesktopState::System : DesktopState::Inaccessible;
      }
      HDESK desk = OpenInputDesktop(0, FALSE, DESKTOP_READOBJECTS);
      if (!desk) {
        return WinlogonSharedCapturer::is_broker_desktop_available() ? DesktopState::System : DesktopState::Inaccessible;
      }
      wchar_t name[128] {};
      DWORD used = 0;
      const bool ok = GetUserObjectInformationW(desk, UOI_NAME, name, sizeof(name), &used) != FALSE;
      CloseDesktop(desk);
      if (!ok) return DesktopState::Inaccessible;
      if (direct_access) *direct_access = true;
      if (!_wcsicmp(name, L"Default")) return DesktopState::Ordinary;
      return (!_wcsicmp(name, L"Winlogon") || !_wcsicmp(name, L"SAD")) ? DesktopState::System : DesktopState::Inaccessible;
    }
    DdaStartup startup;

    void reset_dxgi() noexcept {
      wgc.close();
      winlogon.reset();
      cursor = {};
      duplicate_wake = false;
      color = {};
      sdr = {};
      // Retrying DDA from the same GDI source must not repeatedly request
      // a new video base. A successful switch back is marked in consume().
      pending_reset = pending_reset || have_snapshot;
      have_snapshot = false;
      capture_only = false;
      adapter_id = 0;
      masked_content = false;
      startup = {};
      damage = {};
      reuse = {};
      gpu_cache.Reset();
      staging_tex.Reset();
      dupl.Reset();
      d3d_ctx.Reset();
      d3d_dev.Reset();
      dupl_w = 0;
      dupl_h = 0;
    }

    bool create_device(Microsoft::WRL::ComPtr<IDXGIOutput> &output, HMONITOR monitor, bool for_wgc) {
      Microsoft::WRL::ComPtr<IDXGIAdapter1> owner;
      if ((monitor || !device_name.empty()) && !binding.resolve(target(), monitor, owner, output)) {
        // An indirect display may expose a valid HMONITOR only. WGC can
        // open that exact monitor; DDA must never pick an unrelated output.
        MONITORINFOEXW mi {};
        mi.cbSize = sizeof(mi);
        if (!for_wgc || !monitor || binding.stale() || !GetMonitorInfoW(monitor, &mi) ||
            !capture_monitor_matches(target(), mi.szDevice, mi.rcMonitor)) return false;
        owner.Reset();
        output.Reset();
      }
      const auto open = [&](UINT flags) {
        return SUCCEEDED(D3D11CreateDevice(owner.Get(), owner ? D3D_DRIVER_TYPE_UNKNOWN : D3D_DRIVER_TYPE_HARDWARE,
          nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT | flags, nullptr, 0, D3D11_SDK_VERSION,
          d3d_dev.ReleaseAndGetAddressOf(), nullptr, d3d_ctx.ReleaseAndGetAddressOf())) && d3d_dev && d3d_ctx;
      };
      const bool video = open(D3D11_CREATE_DEVICE_VIDEO_SUPPORT);
      // Some adapters can capture but cannot expose video surfaces. Keep
      // the matched output and use the existing CPU encoder input path.
      capture_only = !video && owner && open(0);
      if (!video && !capture_only) return false;
      Microsoft::WRL::ComPtr<IDXGIDevice> dev;
      Microsoft::WRL::ComPtr<IDXGIAdapter> gpu;
      DXGI_ADAPTER_DESC desc {};
      if (SUCCEEDED(d3d_dev.As(&dev)) && SUCCEEDED(dev->GetAdapter(&gpu)) &&
          SUCCEEDED(gpu->GetDesc(&desc))) std::memcpy(&adapter_id, &desc.AdapterLuid, sizeof(adapter_id));
      return true;
    }

    bool ensure_dxgi_duplicator(uint32_t display_index) {
      if (dxgi_unavailable) return false;
      if (dupl && dupl_display_index == display_index) return true;
      reset_dxgi();
      Microsoft::WRL::ComPtr<IDXGIOutput> output;
      // The primary monitor may be on a different GPU from DXGI adapter 0.
      const auto primary = !display_index && device_name.empty() && viewport.width
        ? MonitorFromPoint({0, 0}, MONITOR_DEFAULTTONULL) : nullptr;
      if (!create_device(output, primary, false)) { dxgi_unavailable = true; return false; }
      if (!output) {
        Microsoft::WRL::ComPtr<IDXGIDevice> dxgi_dev;
        Microsoft::WRL::ComPtr<IDXGIAdapter> adapter;
        if (FAILED(d3d_dev.As(&dxgi_dev)) || FAILED(dxgi_dev->GetAdapter(&adapter)) || !adapter ||
            (FAILED(adapter->EnumOutputs(display_index, &output)) &&
             (!display_index || FAILED(adapter->EnumOutputs(0U, output.ReleaseAndGetAddressOf()))))) {
          dxgi_unavailable = true;
          return false;
        }
      }
      Microsoft::WRL::ComPtr<IDXGIOutput1> output1;
      if (FAILED(output.As(&output1)) || !output1) { dxgi_unavailable = true; return false; }
      DXGI_OUTPUT_DESC output_desc {};
      if (SUCCEEDED(output->GetDesc(&output_desc))) color = monitor_color(output_desc.Monitor);
      HRESULT hr = E_FAIL;
      Microsoft::WRL::ComPtr<IDXGIOutput5> modern;
      if (color.hdr && SUCCEEDED(output.As(&modern))) {
        constexpr DXGI_FORMAT formats[] = {DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM};
        hr = modern->DuplicateOutput1(d3d_dev.Get(), 0, 2, formats, &dupl);
      }
      if (FAILED(hr)) hr = output1->DuplicateOutput(d3d_dev.Get(), dupl.ReleaseAndGetAddressOf());
      if (FAILED(hr) || !dupl) {
        dxgi_unavailable = true;
        reset_dxgi();
        return false;
      }

      DXGI_OUTDUPL_DESC dup_desc {};
      dupl->GetDesc(&dup_desc);
      dupl_w = dup_desc.ModeDesc.Width;
      dupl_h = dup_desc.ModeDesc.Height;
      if (!target().accepts_frame(dupl_w, dupl_h)) {
        dxgi_unavailable = true;
        reset_dxgi();
        return false;
      }
      dupl_display_index = display_index;
      return true;
    }

    // Lazy CPU path for previews, GDI fallback and video drivers that don't
    // support D3D11 encoder surfaces. No CPU allocation on the GPU path.
    bool readback(ID3D11Texture2D *texture, CapturedDesktopFrame &frame) {
      if (!texture) return false;
      D3D11_TEXTURE2D_DESC desc {};
      texture->GetDesc(&desc);
      if (desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM || desc.Width != dupl_w || desc.Height != dupl_h)
        return false;
      if (staging_tex) {
        // Shared desktop textures can change size without changing desktop.
        D3D11_TEXTURE2D_DESC old {};
        staging_tex->GetDesc(&old);
        if (old.Width != desc.Width || old.Height != desc.Height || old.Format != desc.Format)
          staging_tex.Reset();
      }
      if (!staging_tex) {
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        if (FAILED(d3d_dev->CreateTexture2D(&desc, nullptr, &staging_tex))) return false;
      }
      const auto bytes = static_cast<std::size_t>(dupl_w) * 4U;
      frame.bgra_pixels.resize(bytes * dupl_h);
      d3d_ctx->CopyResource(staging_tex.Get(), texture);
      D3D11_MAPPED_SUBRESOURCE mapped {};
      if (FAILED(d3d_ctx->Map(staging_tex.Get(), 0, D3D11_MAP_READ, 0, &mapped))) return false;
      auto *dst = frame.bgra_pixels.data();
      const auto *src = static_cast<const uint8_t *>(mapped.pData);
      if (mapped.RowPitch == bytes) {
        std::memcpy(dst, src, frame.bgra_pixels.size());
      } else {
        for (uint32_t y = 0; y < dupl_h; ++y) {
          std::memcpy(dst + bytes * y, src + static_cast<std::size_t>(mapped.RowPitch) * y, bytes);
        }
      }
      d3d_ctx->Unmap(staging_tex.Get(), 0);
      frame.gpu_bgra = nullptr;
      return true;
    }

    // DXGI dirty and move rectangles are a conservative upper bound. Merge
    // with saturation; no heap growth for a fragmented desktop.
    uint32_t update_coverage(const DXGI_OUTDUPL_FRAME_INFO &fi, CapturedDesktopFrame &frame) const {
      auto &bounds = frame.changed_bounds;
      auto &parts = frame.regions;
      parts.clear();
      if (!have_snapshot || !fi.TotalMetadataBufferSize) return 1000;
      const auto fallback = [&]() { parts.fail(); return 1000U; };
      const uint64_t area = uint64_t(dupl_w) * dupl_h;
      uint64_t changed = 0;
      const auto add = [&](const RECT &r) {
        if (r.right > r.left && r.bottom > r.top) {
          changed += uint64_t(r.right - r.left) * (r.bottom - r.top);
          if (r.left < 0 || r.top < 0 || uint32_t(r.right) > dupl_w || uint32_t(r.bottom) > dupl_h) {
            parts.fail();
            bounds = {0, 0, dupl_w, dupl_h};
            changed = area;
            return;
          }
          const DesktopRect rect {uint32_t(r.left), uint32_t(r.top), uint32_t(r.right), uint32_t(r.bottom)};
          bounds.include(rect);
          parts.add(rect);
        }
      };
      std::array<RECT, 128> dirty;
      std::array<DXGI_OUTDUPL_MOVE_RECT, 32> moves;
      UINT bytes = 0;
      if (FAILED(dupl->GetFrameDirtyRects(sizeof(dirty), dirty.data(), &bytes))) return fallback();
      for (UINT i = 0; i < bytes / sizeof(RECT); ++i) add(dirty[i]);
      if (FAILED(dupl->GetFrameMoveRects(sizeof(moves), moves.data(), &bytes))) return fallback();
      const unsigned move_count = bytes / sizeof(moves[0]);
      const bool can_move = desktop == DesktopState::Ordinary && fi.AccumulatedFrames == 1 &&
        (previous.experiments & video::experiment::move_rect) && !fi.ProtectedContentMaskedOut &&
        parts.complete && move_count && move_count <= frame.moves.items.size();
      if (can_move) frame.moves.pixels = parts;
      for (unsigned i = 0; i < move_count; ++i) {
        const auto &d = moves[i].DestinationRect;
        const auto &s = moves[i].SourcePoint;
        add(d);
        if (!can_move || !frame.moves.pixels.complete) continue;
        const DesktopRect dest {uint32_t(d.left),uint32_t(d.top),uint32_t(d.right),uint32_t(d.bottom)};
        const DesktopRect canvas {0,0,dupl_w,dupl_h};
        if (s.x < 0 || s.y < 0 || !canvas.contains(dest) ||
            uint32_t(s.x) > dupl_w-dest.width() || uint32_t(s.y) > dupl_h-dest.height() ||
            !frame.moves.add({uint32_t(s.x),uint32_t(s.y),uint32_t(s.x)+dest.width(),
                              uint32_t(s.y)+dest.height()},dest,canvas)) frame.moves.fail();
      }
      if (!changed || changed >= area) return fallback();
      return static_cast<uint32_t>((changed * 1000 + area - 1) / area);
    }

    bool wait_for_desktop(CapturedDesktopFrame &out) {
      const auto action = startup.pending(std::chrono::steady_clock::now(), !out.gdi_bgra.empty());
      // A due sample falls through to the ordinary-desktop-only GDI path.
      out.is_duplicate_idle = action != DdaStartup::Action::Sample;
      return action == DdaStartup::Action::Reuse;
    }

    bool capture_dxgi(uint32_t display_index, CapturedDesktopFrame &out_frame, bool gpu, uint32_t wait_ms) {
      if (!ensure_dxgi_duplicator(display_index)) return false;
      gpu = gpu && !capture_only;
      DXGI_OUTDUPL_FRAME_INFO fi {};
      Microsoft::WRL::ComPtr<IDXGIResource> res;
      const HRESULT hr = dupl->AcquireNextFrame(wait_ms, &fi, &res);
      if (hr == DXGI_ERROR_WAIT_TIMEOUT) {
        if (!have_snapshot) return wait_for_desktop(out_frame);
        // After a real present, silence is normal. Never sample a static GPU frame.
        out_frame.is_duplicate_idle = true;
        if (!gpu && gpu_cache && out_frame.gpu_bgra) {
          if (!readback(gpu_cache.Get(), out_frame)) return false;
          out_frame.backend_name = backend_label = "dxgi-dd";
          out_frame.is_duplicate_idle = false;
        }
        return out_frame.gpu_bgra || !out_frame.bgra_pixels.empty();
      }
      if (FAILED(hr)) {
        dxgi_unavailable = true;
        reset_dxgi();
        return false;
      }
      struct Release {
        IDXGIOutputDuplication *dup;
        ~Release() { dup->ReleaseFrame(); }
      } release {dupl.Get()};
      const bool pointer_only = fi.LastPresentTime.QuadPart == 0;
      if (!pointer_only || fi.ProtectedContentMaskedOut) masked_content = fi.ProtectedContentMaskedOut != FALSE;
      // Cursor-only notifications do not certify the initial desktop contents.
      if (pointer_only && !have_snapshot) return wait_for_desktop(out_frame);
      if (pointer_only && !previous.composite_cursor && (gpu_cache || !out_frame.bgra_pixels.empty()) &&
          gpu == (out_frame.gpu_bgra != nullptr)) {
        out_frame.is_duplicate_idle = true;
        return true;
      }

      Microsoft::WRL::ComPtr<ID3D11Texture2D> texture;
      if (!res || FAILED(res.As(&texture))) {
        dxgi_unavailable = true;
        return false;
      }
      D3D11_TEXTURE2D_DESC desc {};
      texture->GetDesc(&desc);
      if (desc.Width != dupl_w || desc.Height != dupl_h) {
        dxgi_unavailable = true;
        return false;
      }
      out_frame.changed_permille = update_coverage(fi, out_frame);
      if (out_frame.changed_permille == 1000) out_frame.changed_bounds = {0, 0, dupl_w, dupl_h};
      const bool ok = consume(texture.Get(), desc, out_frame, gpu, false, pointer_only, fi.ProtectedContentMaskedOut != FALSE);
      if (ok) dda_retry = {};
      return ok;
    }

    bool consume(ID3D11Texture2D *texture, D3D11_TEXTURE2D_DESC desc,
                 CapturedDesktopFrame &out_frame, bool gpu, bool from_wgc, bool pointer_only = false,
                 bool masked = false) {
      const bool hdr = desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT;
      const bool bake = previous.composite_cursor && !from_wgc;
      const bool hdr10_stream = hdr && gpu && previous.hdr10 && !bake;
      const bool keep_fp16 = hdr10_stream || (hdr && !bake && gpu && (previous.experiments & video::experiment::fused_color) && !(previous.experiments & video::experiment::fixed_center));
      if (hdr && !keep_fp16) {
        texture = sdr.convert(d3d_dev.Get(), d3d_ctx.Get(), texture, color.sdr_white, out_frame.changed_bounds);
        if (!texture) return false;
        texture->GetDesc(&desc);
      }
      if (desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM && !keep_fp16) return false;
      out_frame.sdr_white = keep_fp16 ? color.sdr_white : 1.f; out_frame.hdr10 = hdr10_stream;
      if (bake) {
        // WGC includes its own pointer. DDA supplies a separate pointer plane,
        // including cursor-only updates with LastPresentTime == 0.
        const auto &cur_vp = (desktop == DesktopState::System && winlogon.has_viewport())
          ? winlogon.viewport() : viewport;
        texture = cursor.composite(d3d_dev.Get(), d3d_ctx.Get(), texture, desc, cur_vp.x, cur_vp.y,
                                   out_frame.changed_bounds, out_frame.regions, pointer_only);
        if (!texture) return false;
        if (pointer_only && out_frame.changed_bounds.empty()) {
          out_frame.is_duplicate_idle = true;
          return true;
        }
        out_frame.moves.clear();
        const uint64_t area = uint64_t(desc.Width) * desc.Height;
        if (area) out_frame.changed_permille = static_cast<uint32_t>(
            (out_frame.changed_bounds.area()*1000 + area - 1) / area);
      }
      if (gpu_cache) {
        D3D11_TEXTURE2D_DESC old {};
        gpu_cache->GetDesc(&old);
        if (old.Format != desc.Format || old.Width != desc.Width || old.Height != desc.Height) {
          damage = {};
          reuse = {};
          gpu_cache.Reset();
          out_frame.gpu_bgra = nullptr;
          have_snapshot = false;
          pending_reset = true;
          out_frame.changed_permille = 1000;
          out_frame.changed_bounds = {0, 0, desc.Width, desc.Height};
        }
      }
      if (gpu && have_snapshot && gpu_cache && out_frame.gpu_bgra == gpu_cache.Get()) {
        const auto metadata = out_frame.changed_permille;
        const bool search = previous.find_scroll && damage.scroll_ready() &&
                            (previous.experiments & video::experiment::move_rect) &&
                            desktop == DesktopState::Ordinary && !pending_reset && !masked &&
                            !pointer_only && !out_frame.moves.count;
        out_frame.changed_permille = damage.classify(
          d3d_dev.Get(), d3d_ctx.Get(), texture, gpu_cache.Get(), out_frame.changed_permille,
          &out_frame.changed_bounds, (previous.experiments & video::experiment::parallel_damage) != 0,
          nullptr, 0, 0, (previous.experiments & video::experiment::multi_rect) ? &out_frame.regions : nullptr,
          (previous.experiments & video::experiment::frame_reuse) != 0,
          search ? &out_frame.moves : nullptr);
        if (damage.parallel_active()) out_frame.experiments_used |= video::experiment::parallel_damage;
        out_frame.reduced_full_damage = metadata == 1000 && out_frame.changed_permille < 1000;
        if (previous.experiments & video::experiment::frame_reuse)
          out_frame.experiments_used |= video::experiment::frame_reuse;
        if (!out_frame.changed_permille) {
          out_frame.repeated_redraw = metadata != 0;
          out_frame.is_duplicate_idle = true;
          return true;
        }
      }
      if (gpu && !gpu_cache) {
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
        desc.MiscFlags = desc.CPUAccessFlags = 0;
        if (FAILED(d3d_dev->CreateTexture2D(&desc, nullptr, &gpu_cache))) {
          if (keep_fp16) {
            texture = sdr.convert(d3d_dev.Get(), d3d_ctx.Get(), texture, color.sdr_white, {});
            if (!texture) return false;
            out_frame.sdr_white = 1.f; out_frame.hdr10 = false;
          }
          gpu = false;
        }
      }
      if (gpu) {
        // Return ownership to DXGI immediately. Only one reusable device-local
        // snapshot is needed on this ordered D3D11 immediate context.
        const auto &r = out_frame.changed_bounds;
        const uint64_t full = uint64_t(dupl_w) * dupl_h;
        const bool use_reuse = have_snapshot && desktop == DesktopState::Ordinary &&
                               (previous.experiments & video::experiment::frame_reuse);
        if (use_reuse) {
          reuse.before_write(d3d_dev.Get(), d3d_ctx.Get(), gpu_cache.Get(), r, dupl_w, dupl_h,
                             previous.may_coalesce);
          out_frame.experiments_used |= video::experiment::frame_reuse;
        }
        const auto copy = [&](DesktopRect box) {
          const D3D11_BOX region {box.left, box.top, 0, box.right, box.bottom, 1};
          d3d_ctx->CopySubresourceRegion(gpu_cache.Get(), 0, box.left, box.top, 0, texture, 0, &region);
        };
        auto &parts = out_frame.regions;
        const bool bounded = have_snapshot && !r.empty() && r.right <= dupl_w && r.bottom <= dupl_h;
        if (!bounded || !parts.complete || !parts.count || !r.contains(parts.bounds())) {
          parts.clear();
          if (bounded) parts.add(r);
        }
        const bool partial = bounded && r.area() < full/2;
        const auto original_pixels = partial ? r.area() : full;
        if (use_reuse && bounded && parts.count && parts.area() < original_pixels &&
            (parts.area() < full/2 || parts.count == 1)) {
          for (uint32_t i = 0; i < parts.count; ++i) copy(parts.rects[i]);
          out_frame.avoided_copy_bytes = (keep_fp16 ? 8u : 4u) * (original_pixels - parts.area());
        } else if (partial) {
          copy(r);
        } else {
          d3d_ctx->CopyResource(gpu_cache.Get(), texture);
        }
        out_frame.gpu_bgra = gpu_cache.Get();
      } else if (!readback(texture, out_frame)) {
        return false;
      }
      // Rebuild the client's entire base when leaving the provisional image,
      // even if both sources use the same CPU encoder and dimensions.
      if (!out_frame.gdi_bgra.empty()) pending_reset = true;
      have_snapshot = true;
      out_frame.gdi_bgra = {};
      out_frame.width = dupl_w;
      out_frame.height = dupl_h;
      out_frame.stride_bytes = dupl_w * 4U;
      out_frame.is_duplicate_idle = false;
      backend_label = from_wgc ? (gpu ? "wgc-d3d11" : "wgc-cpu") : (gpu ? "dxgi-d3d11" : "dxgi-dd");
      if (hdr) backend_label += out_frame.hdr10 ? "-hdr10" : "-sdr";
      out_frame.backend_name = backend_label;
      return true;
    }

    bool capture_wgc(CapturedDesktopFrame &out, StreamCaptureOptions options) {
      if (!wgc.active()) {
        const POINT center {viewport.x + viewport.width / 2, viewport.y + viewport.height / 2};
        const auto monitor = MonitorFromPoint(center, MONITOR_DEFAULTTONULL);
        MONITORINFOEXW mi {};
        mi.cbSize = sizeof(mi);
        if (!monitor || !GetMonitorInfoW(monitor, &mi) ||
            !capture_monitor_matches(target(), mi.szDevice, mi.rcMonitor)) return false;
        color = monitor_color(monitor);
        Microsoft::WRL::ComPtr<IDXGIOutput> output;
        if (!create_device(output, monitor, true) ||
            !wgc.open(d3d_dev.Get(), monitor, options.fps, color.hdr, options.composite_cursor)) return false;
      }
      ID3D11Texture2D *tex = nullptr;
      const auto result = wgc.acquire(tex, out.changed_bounds, 0, &out.regions);
      if (result == WgcCapture::Result::Lost) return false;
      duplicate_wake = false;
      if (result == WgcCapture::Result::Idle) {
        out.is_duplicate_idle = true;
        if (have_snapshot && !options.allow_gpu && out.gpu_bgra) {
          if (!readback(gpu_cache.Get(), out)) return false;
          out.backend_name = backend_label = "wgc-cpu";
          out.is_duplicate_idle = false;
        }
        return true;
      }
      struct Release { WgcCapture &source; ~Release() { source.release(); } } release {wgc};
      D3D11_TEXTURE2D_DESC desc {};
      tex->GetDesc(&desc);
      if (!target().accepts_frame(desc.Width, desc.Height)) return false;
      if (have_snapshot && (dupl_w != desc.Width || dupl_h != desc.Height)) return false;
      dupl_w = desc.Width;
      dupl_h = desc.Height;
      const auto &r = out.changed_bounds;
      const auto area = uint64_t(dupl_w) * dupl_h;
      if (area == 0) return false;
      out.changed_permille = r.empty() || !have_snapshot ? 1000 :
        static_cast<uint32_t>((uint64_t(r.width()) * r.height() * 1000 + area - 1) / area);
      const bool ok = consume(tex, desc, out, options.allow_gpu && !capture_only, true);
      // A producer invalidating identical pixels on every vsync must not
      // defeat the idle cap. Re-enable event wake once the producer quiets.
      duplicate_wake = ok && out.is_duplicate_idle;
      return ok;
    }

    void transition(CaptureSource next, DesktopState state, CapturedDesktopFrame &out) {
      reset_dxgi();
      pending_reset = true;
      binding = {};
      dda_retry = {};
      dxgi_unavailable = false;
      selected = next;
      system_retry = {};
      desktop = state;
      out = {};
      backend_label = next == CaptureSource::Blocked ? "suspended" : "initializing";
    }

    bool capture_win32_gdi(CapturedDesktopFrame &out_frame, bool borrow = false) {
      const int w = (viewport.width ? viewport.width : GetSystemMetrics(SM_CXSCREEN)) & ~1;
      const int h = (viewport.height ? viewport.height : GetSystemMetrics(SM_CYSCREEN)) & ~1;
      if (w <= 0 || h <= 0) return false;
      if (virtual_only || (borrow && !device_name.empty())) {
        // BitBlt uses global desktop coordinates. A stale virtual rectangle
        // may now point to a gap or a different monitor after a display switch.
        MONITORINFOEXW mi {};
        mi.cbSize = sizeof(mi);
        const auto monitor = MonitorFromPoint({viewport.x, viewport.y}, MONITOR_DEFAULTTONULL);
        const auto &rc = mi.rcMonitor;
        if (!monitor || !GetMonitorInfoW(monitor, &mi) ||
            !target().matches(mi.szDevice, rc.left, rc.top, rc.right, rc.bottom) ||
            mi.rcMonitor.left != viewport.x || mi.rcMonitor.top != viewport.y ||
            mi.rcMonitor.right - viewport.x < w || mi.rcMonitor.bottom - viewport.y < h) {
          out_frame.gdi_bgra = {};
          return false;
        }
      }
      const auto *pixels = gdi[next_gdi].capture(viewport.x, viewport.y, w, h, previous.composite_cursor);
      if (!pixels) return false;
      const auto bytes = static_cast<std::size_t>(w) * h * 4U;
      out_frame.changed_permille = 1000;
      if (borrow && out_frame.gdi_bgra.size() == bytes && out_frame.gdi_bgra.data() != pixels) {
        // Bound scan cost for high motion and never skip a one-pixel update.
        const auto *old = out_frame.gdi_bgra.data();
        const auto stride = static_cast<size_t>(w) * 4;
        size_t changed = 0;
        for (size_t off = 0; off < bytes && changed < bytes / 3; off += 16 * stride) {
          const auto n = std::min(16 * stride, bytes - off);
          if (std::memcmp(old + off, pixels + off, n) != 0) changed += n;
        }
        out_frame.changed_permille = static_cast<uint32_t>((changed * 1000 + bytes - 1) / bytes);
      }
      next_gdi ^= 1;
      out_frame.width = w;
      out_frame.height = h;
      out_frame.stride_bytes = w * 4U;
      out_frame.is_duplicate_idle = out_frame.changed_permille == 0;
      out_frame.backend_name = backend_label = "win32-gdi";
      out_frame.gpu_bgra = nullptr;
      if (borrow) {
        if (have_snapshot) pending_reset = true;
        have_snapshot = false;
        out_frame.gdi_bgra = {pixels, bytes};
      } else {
        out_frame.gdi_bgra = {};
        out_frame.bgra_pixels.assign(pixels, pixels + bytes);
      }
      return true;
    }
#elif defined(VIBE_HAS_X11)
    X11Capture x11;
#endif
  };

  HostScreenCapturer::HostScreenCapturer() : impl_(std::make_unique<Impl>()) {}
  HostScreenCapturer::~HostScreenCapturer() = default;

#if defined(__APPLE__)
  bool HostScreenCapturer::capture_stopped_by_user() const noexcept {
    return impl_->apple.user_stopped();
  }
#endif

#if defined(__APPLE__) || defined(VIBE_HAS_X11)
  bool HostScreenCapturer::self_test_frame(CapturedDesktopFrame &out) {
    render_synthetic_fallback_bgra(0, out);
    return true;
  }
#endif

  std::string HostScreenCapturer::active_backend_name() const {
    return impl_->backend_label;
  }

#if defined(_WIN32)
  bool HostScreenCapturer::waiting_for_desktop() const noexcept {
    return impl_->desktop != DesktopState::Ordinary;
  }

  uint64_t HostScreenCapturer::capture_adapter() const noexcept {
    return impl_->backend_label == "win32-gdi" ? 0 : impl_->adapter_id;
  }
#endif

  std::pair<uint32_t, uint32_t> HostScreenCapturer::query_primary_screen_extent() {
#if defined(_WIN32)
    const int w = GetSystemMetrics(SM_CXSCREEN);
    const int h = GetSystemMetrics(SM_CYSCREEN);
    if (w > 0 && h > 0) {
      return {static_cast<uint32_t>(w), static_cast<uint32_t>(h)};
    }
#elif defined(__APPLE__)
    return AppleScreenCapture::extent();
#elif defined(VIBE_HAS_X11)
    const auto mode = HostSessionDisplay::physical_mode();
    if (mode[0] && mode[1]) return {mode[0], mode[1]};
#endif
    return {1920U, 1080U};
  }

  bool HostScreenCapturer::capture_next_frame(uint32_t display_index, CapturedDesktopFrame &out_frame) {
    const uint64_t t0 = now_steady_us();
    bool ok = false;
#if defined(_WIN32)
    if (!impl_->target().valid()) return false;
    out_frame.gpu_bgra = nullptr;
    out_frame.gdi_bgra = {};
    ok = impl_->capture_dxgi(display_index, out_frame, false, 16);
    if (!ok) {
      ok = impl_->capture_win32_gdi(out_frame);
    }
    if (!ok && impl_->virtual_only) return false;
#elif defined(__APPLE__)
    ok = !display_index && AppleScreenCapture::preview(out_frame);
    if (!ok) return false;
    impl_->backend_label = out_frame.backend_name;
#elif defined(VIBE_HAS_X11)
    ok = impl_->x11.capture(display_index, {}, out_frame);
    if (!ok || !impl_->x11.can_publish()) return false;
    impl_->backend_label = out_frame.backend_name;
#else
    (void) display_index;
#endif
    if (!ok) {
      render_synthetic_fallback_bgra(++impl_->synthetic_tick, out_frame);
      impl_->backend_label = out_frame.backend_name;
    }
    out_frame.capture_dur_us = static_cast<uint32_t>(std::max<uint64_t>(1U, now_steady_us() - t0));
    return true;
  }

#if defined(VIBE_HAS_X11)
  void HostScreenCapturer::set_output_name(const std::string &output) {
    impl_->x11.bind(output);
  }
#endif

  void HostScreenCapturer::set_stream_output(const HostSessionDisplay &display) {
    impl_ = std::make_unique<Impl>();
    impl_->viewport = display.viewport();
    impl_->device_name = display.device();
#if defined(_WIN32)
    impl_->virtual_only = display.is_virtual();
#elif defined(__APPLE__)
    impl_->display_id = display.mac_display_id();
#elif defined(VIBE_HAS_X11)
    impl_->x11.bind(display.output_name(), display.viewport());
#endif
  }

  StreamViewport HostScreenCapturer::active_capture_viewport() const noexcept {
#if defined(_WIN32)
    if (impl_->desktop == DesktopState::System && impl_->winlogon.has_viewport()) {
      return impl_->winlogon.viewport();
    }
#elif defined(VIBE_HAS_X11)
    return impl_->x11.viewport();
#endif
    return impl_->viewport;
  }

  void *HostScreenCapturer::frame_ready_event() const noexcept {
#if defined(_WIN32)
    if (!impl_->duplicate_wake) return impl_->wgc.ready_event();
#elif defined(__APPLE__)
    return impl_->apple.frame_ready_event();
#elif defined(VIBE_HAS_X11)
    return impl_->x11.ready_event();
#endif
    return nullptr;
  }

  void HostScreenCapturer::prepare_idle_scroll() {
#if defined(_WIN32)
    auto &c = *impl_;
    if (c.have_snapshot && c.desktop == DesktopState::Ordinary && c.gpu_cache &&
        (c.previous.experiments & video::experiment::move_rect))
      c.damage.prepare_scroll(c.d3d_dev.Get(), c.d3d_ctx.Get(), c.gpu_cache.Get());
#endif
  }

  void HostScreenCapturer::committed() noexcept {
#if defined(_WIN32)
    if (impl_->gpu_cache && impl_->desktop == DesktopState::Ordinary) impl_->reuse.committed();
    else impl_->reuse.forget();
#elif defined(__APPLE__)
    impl_->apple.committed();
#elif defined(VIBE_HAS_X11)
    impl_->x11.committed();
#endif
  }

  bool HostScreenCapturer::same_as_submitted(const CapturedDesktopFrame &frame) {
#if defined(_WIN32)
    auto &c = *impl_;
    return !frame.system_desktop && !frame.source_changed && frame.gpu_bgra &&
           frame.gpu_bgra == c.gpu_cache.Get() && c.reuse.same(c.damage, c.d3d_dev.Get(),
             c.d3d_ctx.Get(), c.gpu_cache.Get(), (c.previous.experiments & video::experiment::parallel_damage) != 0);
#else
    (void)frame;
    return false;
#endif
  }

  bool HostScreenCapturer::owns_input(const CapturedDesktopFrame &frame) const noexcept {
#if defined(_WIN32)
    return impl_->have_snapshot && frame.gpu_bgra && impl_->gpu_cache.Get() == frame.gpu_bgra &&
           impl_->desktop == DesktopState::Ordinary;
#elif defined(__APPLE__)
    return frame.apple_pixel && impl_->apple.can_publish();
#elif defined(VIBE_HAS_X11)
    return impl_->x11.owns_input(frame);
#else
    (void)frame;
    return false;
#endif
  }

  bool HostScreenCapturer::capture_stream_frame(
    uint32_t display_index, CapturedDesktopFrame &out, StreamCaptureOptions options
  ) {
#if defined(_WIN32)
    auto &c = *impl_;
    const auto start = now_steady_us();
    if (!c.target().valid()) return false;
    bool direct = false;
    const auto state = Impl::current_desktop(&direct);
    if (state != c.desktop && on_desktop_change) on_desktop_change();
    c.direct_desktop = direct;
    const bool reconfigure = options.preference != c.previous.preference ||
      options.composite_cursor != c.previous.composite_cursor ||
      options.allow_gpu != c.previous.allow_gpu || options.fps != c.previous.fps;
    // Keep ownership of the live output and D3D11 device across an option
    // change. A source/format transition below still resets stale surfaces.
    if (options.experiments != c.previous.experiments) {
      c.damage = {};
      c.reuse = {};
    }
    const bool hotplug = state == DesktopState::Ordinary && c.binding.stale();
    if (hotplug || options.preference != c.previous.preference) c.policy = {};
    c.previous = options;
    const auto now = std::chrono::steady_clock::now();
    const auto source = c.policy.select(state, options, now);
    if (hotplug || reconfigure || source != c.selected || state != c.desktop) c.transition(source, state, out);
    if (source == CaptureSource::Blocked) return false;
    if (state == DesktopState::System && !c.system_retry.ready(now)) return false;
    if (state == DesktopState::System) c.dxgi_unavailable = false;
    out.experiments_used = 0;
    out.experiments = options.experiments;
    out.regions.clear();
    out.moves.clear();
    out.avoided_copy_bytes = 0;
    out.repeated_redraw = out.reduced_full_damage = false;
    out.is_duplicate_idle = false;
    out.changed_permille = 1000;
    out.changed_bounds = {};
    bool ok = false;
    if (source == CaptureSource::Wgc) {
      if (c.capture_wgc(out, options)) {
        if (!c.have_snapshot) return false;
        ok = true;
      } else {
        c.policy.wgc_failed();
        c.transition(CaptureSource::Dda, state, out);
      }
    }
    if (!ok && state == DesktopState::System) {
      ok = c.winlogon.capture(
        c.target(), display_index, options.composite_cursor,
        c.d3d_dev, c.d3d_ctx, out,
        [&](ID3D11Texture2D *tex, const D3D11_TEXTURE2D_DESC &desc, const StreamViewport &, bool pointer_only) {
          if (c.have_snapshot && (c.dupl_w != desc.Width || c.dupl_h != desc.Height)) { c.have_snapshot = false; c.pending_reset = true; }
          c.dupl_w = desc.Width;
          c.dupl_h = desc.Height;
          if (!pointer_only) {
            out.changed_permille = 1000;
            out.changed_bounds = {0, 0, c.dupl_w, c.dupl_h};
          }
          return c.consume(tex, desc, out, options.allow_gpu, false, pointer_only, false);
        });
    }
    if (!ok && (state != DesktopState::System || c.direct_desktop)) {
      if (state == DesktopState::Ordinary && c.dxgi_unavailable && c.dda_retry.ready(now))
        c.dxgi_unavailable = false;
      const bool trying = !c.dxgi_unavailable;
      ok = c.capture_dxgi(display_index, out, options.allow_gpu, 0);
      if (state == DesktopState::Ordinary && trying && c.dxgi_unavailable) {
        // A frame acquired in the previous mode has now been released.
        if (c.dupl) c.reset_dxgi();
        c.dda_retry.failed(std::chrono::steady_clock::now());
      }
    }
    if (state == DesktopState::System) {
      if (!ok) {
        // Idle with a snapshot succeeds. A real failure must invalidate it.
        const bool lost = c.have_snapshot || (c.direct_desktop ? !c.dupl : !c.winlogon.has_viewport());
        if (c.system_retry.failed(std::chrono::steady_clock::now(), lost)) {
          c.reset_dxgi();
          out = {};
        }
        return false;
      }
      c.system_retry = {};
    }
    if (!ok && c.dxgi_unavailable && options.preference == CapturePreference::Auto &&
        state == DesktopState::Ordinary) {
      c.policy.dda_failed();
      if (c.policy.select(state, options, std::chrono::steady_clock::now()) == CaptureSource::Wgc) return false;
    }
    // No GDI readback, previous frame, or synthetic substitute on an
    // inaccessible/system desktop. DDA must have succeeded independently.
    if (!ok && !out.is_duplicate_idle && !c.masked_content && state == DesktopState::Ordinary) {
      out.gpu_bgra = nullptr;
      out.regions.fail();
      out.moves.clear();
      c.reuse.forget();
      ok = c.capture_win32_gdi(out, true);
    }
    if (!ok) return false;
    if (c.policy.recheck_idle(options, out.is_duplicate_idle, c.masked_content, now)) {
      // Leave the IDR armed. Reopen on the next paced slot, retaining the
      // selected output, permission checks and transport sequence numbers.
      c.transition(c.selected, state, out);
      return false;
    }
    if (out.is_duplicate_idle) out.changed_permille = 0;
    out.experiments = options.experiments;
    out.system_desktop = state == DesktopState::System;
    out.source_changed = std::exchange(c.pending_reset, false);
    out.capture_dur_us = static_cast<uint32_t>(now_steady_us() - start);
    return true;
#elif defined(__APPLE__)
    const auto start = now_steady_us();
    if (display_index || !impl_->apple.capture(impl_->display_id, impl_->viewport, options, out)) return false;
    impl_->backend_label = out.backend_name;
    out.capture_dur_us = static_cast<uint32_t>(now_steady_us() - start);
    return true;
#elif defined(VIBE_HAS_X11)
    const auto start = now_steady_us();
    if (!impl_->x11.capture(display_index, options, out)) return false;
    impl_->backend_label = out.backend_name;
    out.capture_dur_us = static_cast<uint32_t>(now_steady_us() - start);
    return true;
#else
    (void)display_index; (void)out; (void)options;
    return false;
#endif
  }

  bool HostScreenCapturer::can_publish(const CapturedDesktopFrame &frame, bool allow_system) const {
#if defined(_WIN32)
    if (!impl_->target().accepts_frame(frame.width, frame.height)) return false;
    if (!frame.system_desktop && impl_->binding.stale()) return false;
    const auto state = Impl::current_desktop();
    return frame.system_desktop ? (allow_system && state == DesktopState::System)
                                : state == DesktopState::Ordinary;
#elif defined(__APPLE__)
    (void)frame; (void)allow_system;
    return impl_->apple.can_publish();
#elif defined(VIBE_HAS_X11)
    (void)allow_system;
    return impl_->x11.owns_input(frame);
#else
    (void)frame;
    (void)allow_system;
    return true;
#endif
  }

  std::string HostScreenCapturer::encode_preview_bmp_data_uri(
    const CapturedDesktopFrame &frame, uint32_t max_width, uint32_t max_height
  ) {
    if (frame.width == 0U || frame.height == 0U || frame.bgra_pixels.empty()) return {};
    const uint32_t dst_w = std::max(16U, std::min(frame.width, max_width));
    const uint32_t dst_h = std::max(16U, std::min(frame.height, max_height));
    const uint32_t row_padded = ((dst_w * 3U) + 3U) & ~3U;
    const uint32_t pixel_bytes = row_padded * dst_h, total_bytes = 54U + pixel_bytes;
    std::vector<uint8_t> bmp(total_bytes, 0U);
    bmp[0] = 'B'; bmp[1] = 'M';
    auto put_u32 = [&bmp](std::size_t off, uint32_t v) {
      for (std::size_t k = 0; k < 4U; ++k) bmp[off + k] = static_cast<uint8_t>((v >> (k * 8U)) & 0xFFU);
    };
    put_u32(2U, total_bytes); put_u32(10U, 54U); put_u32(14U, 40U);
    put_u32(18U, dst_w); put_u32(22U, dst_h);
    bmp[26] = 1U; bmp[28] = 24U; put_u32(34U, pixel_bytes);
    for (uint32_t y = 0; y < dst_h; ++y) {
      const uint32_t src_y = ((dst_h - 1U - y) * frame.height) / dst_h;
      const uint8_t *src_row = frame.bgra_pixels.data() + static_cast<std::size_t>(src_y) * frame.stride_bytes;
      uint8_t *dst_row = bmp.data() + 54U + static_cast<std::size_t>(y) * row_padded;
      for (uint32_t x = 0; x < dst_w; ++x) {
        const uint32_t src_x = (x * frame.width) / dst_w;
        dst_row[x * 3U + 0U] = src_row[src_x * 4U + 0U];
        dst_row[x * 3U + 1U] = src_row[src_x * 4U + 1U];
        dst_row[x * 3U + 2U] = src_row[src_x * 4U + 2U];
      }
    }
    return "data:image/bmp;base64," + base64_encode(bmp.data(), bmp.size());
  }

}  // namespace vibe::host_daemon
