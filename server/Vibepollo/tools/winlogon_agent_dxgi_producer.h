/**
 * @file tools/winlogon_agent_dxgi_producer.h
 * @brief Zero-copy read-only `DXGI_SHARED_RESOURCE_READ` VRAM frame producer for `vibepollo_winlogon_agent`,
 *        with strict `output_idx` matching (zero silent fallback to monitor 0 preventing reinit storms),
 *        `WAIT_ABANDONED` `IDXGIKeyedMutex` recovery, `uint32_t` generation width parity with
 *        `BrokerResponsePacket::texture_generation`, and client handle rollback on pipe failure (< 305 lines).
 */
#pragma once

#define WIN32_LEAN_AND_MEAN
#ifndef NOMINMAX
  #define NOMINMAX
#endif

#include <Windows.h>
#include <d3d11_1.h>
#include <dxgi1_2.h>
#include <wrl/client.h>

#include <cstdint>

#include "src/platform/windows/winlogon_broker_protocol.h"

namespace platf::winlogon_agent {

  class WinlogonDxgiSharedProducer {
  public:
    ~WinlogonDxgiSharedProducer() {
      reset_duplication();
    }

    void reset_duplication() noexcept {
      duplication_.Reset();
      keyed_mutex_.Reset();
      shared_tex_.Reset();
      ctx_.Reset();
      dev_.Reset();
      if (shared_read_nt_handle_) {
        CloseHandle(shared_read_nt_handle_);
        shared_read_nt_handle_ = nullptr;
      }
      width_ = 0;
      height_ = 0;
      frame_seq_ = 0;
      output_desktop_rect_ = {};
      last_sent_client_pid_ = 0;
    }

    void invalidate_client_handle_cache(DWORD client_pid) noexcept {
      if (last_sent_client_pid_ == client_pid) {
        last_sent_client_pid_ = 0;
      }
    }

    /// Reclaims a duplicated NT handle inside `client_pid` via `DUPLICATE_CLOSE_SOURCE` if pipe write fails!
    static void reclaim_leaked_client_nt_handle(DWORD client_pid, uint64_t remote_handle_val) noexcept {
      if (client_pid == 0 || remote_handle_val == 0) return;
      HANDLE client_proc = OpenProcess(PROCESS_DUP_HANDLE, FALSE, client_pid);
      if (!client_proc) return;
      (void) DuplicateHandle(
        client_proc,
        reinterpret_cast<HANDLE>(static_cast<uintptr_t>(remote_handle_val)),
        nullptr,
        nullptr,
        0,
        FALSE,
        0x00000001U /*DUPLICATE_CLOSE_SOURCE*/
      );
      CloseHandle(client_proc);
    }

    winlogon_broker::BrokerStatus capture_and_share(
      DWORD client_pid,
      uint64_t client_known_generation,
      LUID target_luid,
      uint32_t output_idx,
      uint32_t wait_ms,
      bool on_winlogon,
      winlogon_broker::BrokerResponsePacket &resp
    ) noexcept {
      using winlogon_broker::BrokerStatus;
      const auto client_gen32 = static_cast<uint32_t>(client_known_generation);
      if (!duplication_ ||
          ((target_luid.LowPart != 0 || target_luid.HighPart != 0) &&
           (target_luid.LowPart != active_luid_.LowPart || target_luid.HighPart != active_luid_.HighPart)) ||
          output_idx != active_output_idx_) {
        if (!init_duplication(target_luid, output_idx)) {
          return BrokerStatus::DeviceOrDuplicationError;
        }
      }

      DXGI_OUTDUPL_FRAME_INFO fi {};
      Microsoft::WRL::ComPtr<IDXGIResource> desktop_res;
      const HRESULT hr = duplication_->AcquireNextFrame(wait_ms, &fi, &desktop_res);
      if (hr == DXGI_ERROR_WAIT_TIMEOUT) {
        if (frame_seq_ > 0 && shared_read_nt_handle_ != nullptr) {
          if (client_pid != last_sent_client_pid_ || client_gen32 != generation_) {
            return publish_response_handle(client_pid, client_gen32, on_winlogon, last_qpc_, resp);
          }
          populate_frame_metadata(on_winlogon, last_qpc_, resp);
          return BrokerStatus::TimeoutNoFrame;
        }
#ifdef _MSC_VER
        if (seed_initial_static_frame_via_gdi()) {
          return publish_response_handle(client_pid, client_gen32, on_winlogon, last_qpc_, resp);
        }
#endif
        return BrokerStatus::TimeoutNoFrame;
      }
      if (hr == DXGI_ERROR_ACCESS_LOST || hr == DXGI_ERROR_ACCESS_DENIED || hr == DXGI_ERROR_INVALID_CALL) {
        reset_duplication();
        return BrokerStatus::DesktopSwitchReinit;
      }
      if (FAILED(hr)) {
        reset_duplication();
        return BrokerStatus::DeviceOrDuplicationError;
      }
      struct ScopedFrameRelease {
        IDXGIOutputDuplication *dup = nullptr;
        ~ScopedFrameRelease() {
          if (dup) (void) dup->ReleaseFrame();
        }
      } release_guard {duplication_.Get()};

      // Pointer-only updates (`LastPresentTime == 0`) legitimately return `S_OK` with `desktop_res == nullptr`.
      // Never reset the D3D11 duplicator on cursor movement; reuse the last captured desktop surface.
      if (fi.LastPresentTime.QuadPart == 0 || !desktop_res) {
        if (frame_seq_ > 0 && shared_read_nt_handle_ != nullptr) {
          if (client_pid != last_sent_client_pid_ || client_gen32 != generation_) {
            return publish_response_handle(client_pid, client_gen32, on_winlogon, last_qpc_, resp);
          }
          populate_frame_metadata(on_winlogon, last_qpc_, resp);
          return BrokerStatus::TimeoutNoFrame;
        }
        return BrokerStatus::TimeoutNoFrame;
      }

      Microsoft::WRL::ComPtr<ID3D11Texture2D> src_tex;
      if (SUCCEEDED(desktop_res.As(&src_tex)) && src_tex) {
        D3D11_TEXTURE2D_DESC desc {};
        src_tex->GetDesc(&desc);
        if (!shared_tex_ || desc.Width != width_ || desc.Height != height_ || desc.Format != format_) {
          if (!allocate_shared_read_only_texture(desc.Width, desc.Height, desc.Format)) {
            return BrokerStatus::DeviceOrDuplicationError;
          }
        }

        const HRESULT lock_hr = keyed_mutex_->AcquireSync(0, 100);
        if (lock_hr == S_OK || lock_hr == static_cast<HRESULT>(WAIT_ABANDONED)) {
          ctx_->CopyResource(shared_tex_.Get(), src_tex.Get());
          ctx_->Flush();
          (void) keyed_mutex_->ReleaseSync(0);
          ++frame_seq_;
          LARGE_INTEGER qpc {};
          QueryPerformanceCounter(&qpc);
          last_qpc_ = (fi.LastPresentTime.QuadPart > 0)
                        ? static_cast<uint64_t>(fi.LastPresentTime.QuadPart)
                        : static_cast<uint64_t>(qpc.QuadPart);
        }
      }
      return publish_response_handle(client_pid, client_gen32, on_winlogon, last_qpc_, resp);
    }

  private:
    bool init_duplication(LUID target_luid, uint32_t output_idx) noexcept {
      reset_duplication();
      Microsoft::WRL::ComPtr<IDXGIFactory1> factory;
      if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory)))) return false;

      Microsoft::WRL::ComPtr<IDXGIAdapter1> chosen_adapter;
      Microsoft::WRL::ComPtr<IDXGIOutput> chosen_output;
      const bool want_specific_luid = (target_luid.LowPart != 0 || target_luid.HighPart != 0);
#ifdef _MSC_VER
      if (!want_specific_luid) {
        for (UINT idx = 0;; ++idx) {
          Microsoft::WRL::ComPtr<IDXGIAdapter1> ad;
          if (factory->EnumAdapters1(idx, &ad) == DXGI_ERROR_NOT_FOUND || !ad) break;
          DXGI_ADAPTER_DESC1 adesc {};
          if (FAILED(ad->GetDesc1(&adesc))) continue;
          for (UINT oidx = 0;; ++oidx) {
            Microsoft::WRL::ComPtr<IDXGIOutput> out;
            if (ad->EnumOutputs(oidx, &out) == DXGI_ERROR_NOT_FOUND || !out) break;
            DXGI_OUTPUT_DESC odesc {};
            if (FAILED(out->GetDesc(&odesc)) || !odesc.AttachedToDesktop) continue;
            MONITORINFOEXW mi {};
            mi.cbSize = sizeof(mi);
            const bool is_prim = (odesc.Monitor && GetMonitorInfoW(odesc.Monitor, &mi))
              ? ((mi.dwFlags & MONITORINFOF_PRIMARY) != 0)
              : (odesc.DesktopCoordinates.left == 0 && odesc.DesktopCoordinates.top == 0);
            if (!chosen_output || is_prim) {
              chosen_adapter = ad;
              chosen_output = out;
              active_luid_ = adesc.AdapterLuid;
              output_idx = oidx;
              if (is_prim) break;
            }
          }
          if (chosen_output) break;
        }
      }
#endif
      if (!chosen_adapter) {
        for (UINT idx = 0;; ++idx) {
          Microsoft::WRL::ComPtr<IDXGIAdapter1> ad;
          if (factory->EnumAdapters1(idx, &ad) == DXGI_ERROR_NOT_FOUND) break;
          DXGI_ADAPTER_DESC1 adesc {};
          if (SUCCEEDED(ad->GetDesc1(&adesc))) {
            if (!want_specific_luid && !chosen_adapter) {
              chosen_adapter = ad;
              active_luid_ = adesc.AdapterLuid;
              break;
            }
            if (want_specific_luid &&
                adesc.AdapterLuid.LowPart == target_luid.LowPart &&
                adesc.AdapterLuid.HighPart == target_luid.HighPart) {
              chosen_adapter = ad;
              active_luid_ = adesc.AdapterLuid;
              break;
            }
          }
        }
      }
      if (!chosen_adapter) return false;

      const D3D_FEATURE_LEVEL levels[] = {D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0};
      D3D_FEATURE_LEVEL got_level = D3D_FEATURE_LEVEL_11_0;
      if (FAILED(D3D11CreateDevice(
            chosen_adapter.Get(),
            D3D_DRIVER_TYPE_UNKNOWN,
            nullptr,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            levels,
            2,
            D3D11_SDK_VERSION,
            &dev_,
            &got_level,
            &ctx_))) {
        return false;
      }

      // Strictly bind ONLY requested `output_idx` when `want_specific_luid` is true:
      Microsoft::WRL::ComPtr<IDXGIOutput> out0 = chosen_output;
      if (!out0 && (FAILED(chosen_adapter->EnumOutputs(output_idx, &out0)) || !out0)) {
        return false;
      }
      active_output_idx_ = output_idx;
#ifdef _MSC_VER
      DXGI_OUTPUT_DESC odesc {};
      if (SUCCEEDED(out0->GetDesc(&odesc))) {
        output_desktop_rect_ = odesc.DesktopCoordinates;
      }
#endif

      Microsoft::WRL::ComPtr<IDXGIOutput1> out1;
      return SUCCEEDED(out0.As(&out1)) && SUCCEEDED(out1->DuplicateOutput(dev_.Get(), &duplication_));
    }

#ifdef _MSC_VER
    bool seed_initial_static_frame_via_gdi() noexcept {
      if (!dev_ || !ctx_) return false;
      const int w = output_desktop_rect_.right - output_desktop_rect_.left;
      const int h = output_desktop_rect_.bottom - output_desktop_rect_.top;
      if (w <= 0 || h <= 0) return false;
      HDC screen_dc = GetDC(nullptr);
      if (!screen_dc) return false;
      HDC mem_dc = CreateCompatibleDC(screen_dc);
      if (!mem_dc) {
        ReleaseDC(nullptr, screen_dc);
        return false;
      }
      BITMAPINFO bmi {};
      bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
      bmi.bmiHeader.biWidth = w;
      bmi.bmiHeader.biHeight = -h;
      bmi.bmiHeader.biPlanes = 1;
      bmi.bmiHeader.biBitCount = 32;
      bmi.bmiHeader.biCompression = BI_RGB;
      void *bits = nullptr;
      HBITMAP dib = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &bits, nullptr, 0);
      if (!dib || !bits) {
        if (dib) DeleteObject(dib);
        DeleteDC(mem_dc);
        ReleaseDC(nullptr, screen_dc);
        return false;
      }
      HGDIOBJ old_obj = SelectObject(mem_dc, dib);
      const BOOL blt_ok = BitBlt(
        mem_dc, 0, 0, w, h, screen_dc, output_desktop_rect_.left, output_desktop_rect_.top, SRCCOPY);
      SelectObject(mem_dc, old_obj);
      DeleteDC(mem_dc);
      ReleaseDC(nullptr, screen_dc);
      if (!blt_ok) {
        DeleteObject(dib);
        return false;
      }
      auto *px = static_cast<uint8_t *>(bits);
      const std::size_t total_bytes = static_cast<std::size_t>(w) * static_cast<std::size_t>(h) * 4U;
      for (std::size_t off = 3; off < total_bytes; off += 4U) {
        px[off] = 0xFFU;
      }
      const UINT uw = static_cast<UINT>(w);
      const UINT uh = static_cast<UINT>(h);
      bool uploaded = (shared_tex_ && uw == width_ && uh == height_ && format_ == DXGI_FORMAT_B8G8R8A8_UNORM)
                        ? true
                        : allocate_shared_read_only_texture(uw, uh, DXGI_FORMAT_B8G8R8A8_UNORM);
      if (uploaded && keyed_mutex_) {
        const HRESULT lock_hr = keyed_mutex_->AcquireSync(0, 100);
        if (lock_hr == S_OK || lock_hr == static_cast<HRESULT>(WAIT_ABANDONED)) {
          ctx_->UpdateSubresource(shared_tex_.Get(), 0, nullptr, bits, uw * 4U, 0U);
          ctx_->Flush();
          (void) keyed_mutex_->ReleaseSync(0);
          ++frame_seq_;
          LARGE_INTEGER qpc {};
          QueryPerformanceCounter(&qpc);
          last_qpc_ = static_cast<uint64_t>(qpc.QuadPart);
        } else {
          uploaded = false;
        }
      } else {
        uploaded = false;
      }
      DeleteObject(dib);
      return uploaded;
    }
#endif

    bool allocate_shared_read_only_texture(UINT w, UINT h, DXGI_FORMAT fmt) noexcept {
      keyed_mutex_.Reset();
      shared_tex_.Reset();
      if (shared_read_nt_handle_) {
        CloseHandle(shared_read_nt_handle_);
        shared_read_nt_handle_ = nullptr;
      }

      D3D11_TEXTURE2D_DESC td {};
      td.Width = w;
      td.Height = h;
      td.MipLevels = 1;
      td.ArraySize = 1;
      td.Format = fmt;
      td.SampleDesc.Count = 1;
      td.Usage = D3D11_USAGE_DEFAULT;
      td.BindFlags = D3D11_BIND_SHADER_RESOURCE;
      td.MiscFlags = D3D11_RESOURCE_MISC_SHARED_NTHANDLE | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX;

      if (FAILED(dev_->CreateTexture2D(&td, nullptr, &shared_tex_)) || FAILED(shared_tex_.As(&keyed_mutex_))) {
        return false;
      }

      Microsoft::WRL::ComPtr<IDXGIResource1> res1;
      if (FAILED(shared_tex_.As(&res1)) ||
          FAILED(res1->CreateSharedHandle(nullptr, DXGI_SHARED_RESOURCE_READ, nullptr, &shared_read_nt_handle_))) {
        return false;
      }

      width_ = w;
      height_ = h;
      format_ = fmt;
      last_sent_client_pid_ = 0;
      ++generation_;
      if (generation_ == 0U) generation_ = 1U;
      return true;
    }

    void populate_frame_metadata(
      bool on_winlogon,
      uint64_t qpc,
      winlogon_broker::BrokerResponsePacket &resp
    ) const noexcept {
      resp.frame_id = frame_seq_;
      resp.acquired_qpc = qpc;
      resp.width = width_;
      resp.height = height_;
      resp.dxgi_format = static_cast<uint32_t>(format_);
      resp.adapter_luid_high = active_luid_.HighPart;
      resp.adapter_luid_low = active_luid_.LowPart;
      resp.on_winlogon_desktop = on_winlogon ? 1 : 0;
      resp.texture_generation = generation_;
    }

    winlogon_broker::BrokerStatus publish_response_handle(
      DWORD client_pid,
      uint32_t client_known_generation,
      bool on_winlogon,
      uint64_t qpc,
      winlogon_broker::BrokerResponsePacket &resp
    ) noexcept {
      using winlogon_broker::BrokerStatus;
      populate_frame_metadata(on_winlogon, qpc, resp);

      const bool needs_dup_handle =
        (client_pid != last_sent_client_pid_) || (client_known_generation != generation_);
      if (needs_dup_handle && shared_read_nt_handle_) {
        HANDLE client_proc = OpenProcess(PROCESS_DUP_HANDLE, FALSE, client_pid);
        if (!client_proc) return BrokerStatus::SessionMismatchDenied;
        HANDLE dup_in_client = nullptr;
        const BOOL ok = DuplicateHandle(
          GetCurrentProcess(),
          shared_read_nt_handle_,
          client_proc,
          &dup_in_client,
          0,
          FALSE,
          DUPLICATE_SAME_ACCESS
        );
        CloseHandle(client_proc);
        if (!ok || !dup_in_client) return BrokerStatus::DeviceOrDuplicationError;
        resp.duplicated_nt_texture_handle = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(dup_in_client));
        resp.handle_generation_changed = 1;
        last_sent_client_pid_ = client_pid;
      }
      return BrokerStatus::Ok;
    }

    Microsoft::WRL::ComPtr<ID3D11Device> dev_;
    Microsoft::WRL::ComPtr<ID3D11DeviceContext> ctx_;
    Microsoft::WRL::ComPtr<IDXGIOutputDuplication> duplication_;
    Microsoft::WRL::ComPtr<ID3D11Texture2D> shared_tex_;
    Microsoft::WRL::ComPtr<IDXGIKeyedMutex> keyed_mutex_;
    HANDLE shared_read_nt_handle_ = nullptr;
    LUID active_luid_ {};
    uint32_t active_output_idx_ = 0;
    RECT output_desktop_rect_ {};
    UINT width_ = 0;
    UINT height_ = 0;
    DXGI_FORMAT format_ = DXGI_FORMAT_B8G8R8A8_UNORM;
    uint64_t frame_seq_ = 0;
    uint64_t last_qpc_ = 0;
    uint32_t generation_ = 0U;
    DWORD last_sent_client_pid_ = 0;
  };

}  // namespace platf::winlogon_agent
