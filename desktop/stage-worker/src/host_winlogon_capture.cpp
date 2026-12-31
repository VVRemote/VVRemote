/**
 * @file desktop/stage-worker/src/host_winlogon_capture.cpp
 * @brief Implementation of `WinlogonSharedCapturer` reading shared read-only GPU surfaces from
 *        `vv-host-daemon.exe --winlogon-agent` over `WinlogonBrokerClient`.
 */
#include "host_winlogon_capture.h"

#if defined(_WIN32)
  #include "host_win_session.h"
  #include "src/platform/windows/winlogon_broker_client.h"

namespace vibe::host_daemon {

  bool WinlogonSharedCapturer::is_broker_desktop_available() noexcept {
    return platf::winlogon_broker::WinlogonBrokerClient::instance().query_broker_desktop_available_fast();
  }

  void WinlogonSharedCapturer::reset() noexcept {
    if (stream_open_) {
      platf::winlogon_broker::WinlogonBrokerClient::instance().end_frame_stream();
      stream_open_ = false;
    }
    target_resolved_ = false;
    target_factory_.Reset();
    cross_session_auto_target_ = false;
    last_session_wts_active_ = -1;
    target_luid_ = {};
    d3d_adapter_luid_ = {};
    broker_preferred_luid_ = {};
    target_output_idx_ = 0;
    active_viewport_ = {};
    last_frame_id_ = 0;
    last_has_cursor_ = false;
    last_cursor_x_ = 0;
    last_cursor_y_ = 0;
  }

  bool WinlogonSharedCapturer::ensure_target_and_device(
    const WindowsCaptureTarget &target,
    uint32_t display_index,
    Microsoft::WRL::ComPtr<ID3D11Device> &d3d_dev,
    Microsoft::WRL::ComPtr<ID3D11DeviceContext> &d3d_ctx
  ) noexcept {
    const int8_t cur_wts = win_session::is_current_session_wts_active() ? 1 : 0;
    if (target.virtual_only && (!target.valid() || !cur_wts)) {
      reset();
      return false;
    }
    if (last_session_wts_active_ >= 0 && last_session_wts_active_ != cur_wts) {
      target_resolved_ = false;
    }
    last_session_wts_active_ = cur_wts;
    if (target_resolved_ && d3d_dev && d3d_ctx) {
      if (!target.virtual_only || (target_factory_ && target_factory_->IsCurrent())) return true;
      reset();
    }
    Microsoft::WRL::ComPtr<IDXGIFactory1> factory;
    if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory))) || !factory) {
      return false;
    }

    struct CandidateOutput {
      Microsoft::WRL::ComPtr<IDXGIAdapter1> adapter;
      LUID luid {};
      uint32_t output_idx = 0;
      RECT bounds {};
      bool is_primary = false;
      bool valid = false;
    };

    CandidateOutput preferred {};
    CandidateOutput primary {};
    CandidateOutput first_attached {};
    Microsoft::WRL::ComPtr<IDXGIAdapter1> fallback_hw_adapter;
    LUID fallback_hw_luid {};
    const bool session_active = cur_wts != 0;

    for (UINT ad_idx = 0;; ++ad_idx) {
      Microsoft::WRL::ComPtr<IDXGIAdapter1> ad;
      if (factory->EnumAdapters1(ad_idx, &ad) == DXGI_ERROR_NOT_FOUND || !ad) break;
      DXGI_ADAPTER_DESC1 ad_desc {};
      if (FAILED(ad->GetDesc1(&ad_desc))) continue;
      const bool matches_broker_luid =
        (broker_preferred_luid_.LowPart != 0 || broker_preferred_luid_.HighPart != 0) &&
        ad_desc.AdapterLuid.LowPart == broker_preferred_luid_.LowPart &&
        ad_desc.AdapterLuid.HighPart == broker_preferred_luid_.HighPart;
      if (matches_broker_luid || !fallback_hw_adapter ||
          ((ad_desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE) == 0 && fallback_hw_luid.LowPart == 0 && fallback_hw_luid.HighPart == 0)) {
        if (matches_broker_luid || !fallback_hw_adapter) {
          fallback_hw_adapter = ad;
          fallback_hw_luid = ad_desc.AdapterLuid;
        }
      }
      if (!session_active) continue;

      for (UINT out_idx = 0;; ++out_idx) {
        Microsoft::WRL::ComPtr<IDXGIOutput> out;
        if (ad->EnumOutputs(out_idx, &out) == DXGI_ERROR_NOT_FOUND || !out) break;
        DXGI_OUTPUT_DESC out_desc {};
        if (FAILED(out->GetDesc(&out_desc)) || !out_desc.AttachedToDesktop) continue;

        MONITORINFOEXW mi {};
        mi.cbSize = sizeof(mi);
        const bool got_mi = out_desc.Monitor && GetMonitorInfoW(out_desc.Monitor, &mi) != FALSE;
        const RECT rc = got_mi ? mi.rcMonitor : out_desc.DesktopCoordinates;
        const bool is_prim = got_mi
          ? ((mi.dwFlags & MONITORINFOF_PRIMARY) != 0)
          : (rc.left == 0 && rc.top == 0);

        CandidateOutput cand {ad, ad_desc.AdapterLuid, out_idx, rc, is_prim, true};
        if (!first_attached.valid) first_attached = cand;
        if (is_prim && !primary.valid) primary = cand;
        if (!target.name.empty()) {
          if (target.matches(out_desc.DeviceName, rc.left, rc.top, rc.right, rc.bottom)) preferred = cand;
        } else if (ad_idx == 0U && out_idx == display_index && !preferred.valid) {
          preferred = cand;
        }
      }
    }

    CandidateOutput chosen {};
    using Output = WindowsCaptureTarget::Output;
    switch (target.broker_output(preferred.valid, preferred.is_primary, primary.valid, first_attached.valid)) {
      case Output::Preferred: chosen = preferred; break;
      case Output::Primary: chosen = primary; break;
      case Output::FirstAttached: chosen = first_attached; break;
      case Output::Auto: break;
      case Output::None: return false;
    }
    // A zero LUID asks the broker to pick the active console's primary.
    if (target.virtual_only && (!chosen.adapter || (!chosen.luid.HighPart && !chosen.luid.LowPart))) {
      return false;
    }

    Microsoft::WRL::ComPtr<IDXGIAdapter1> device_adapter;
    LUID device_luid {};
    if (chosen.valid && chosen.adapter) {
      cross_session_auto_target_ = false;
      device_adapter = chosen.adapter;
      device_luid = chosen.luid;
      target_luid_ = chosen.luid;
      target_output_idx_ = chosen.output_idx;
      const int w = chosen.bounds.right - chosen.bounds.left;
      const int h = chosen.bounds.bottom - chosen.bounds.top;
      active_viewport_ = (w > 0 && h > 0)
        ? StreamViewport {chosen.bounds.left, chosen.bounds.top, w, h}
        : target.area;
    } else if (fallback_hw_adapter) {
      // Disconnected WTS session during Switch User: outputs belong to the active console session.
      // Let `--winlogon-agent` auto-bind the active console's primary attached output (`target_luid_ = {0, 0}`).
      cross_session_auto_target_ = true;
      device_adapter = fallback_hw_adapter;
      device_luid = fallback_hw_luid;
      target_luid_ = LUID {0, 0};
      target_output_idx_ = 0U;
      if (active_viewport_.width <= 0 || active_viewport_.height <= 0) {
        active_viewport_ = target.area;
      }
    } else {
      return false;
    }

    if (!d3d_dev || !d3d_ctx ||
        device_luid.LowPart != d3d_adapter_luid_.LowPart ||
        device_luid.HighPart != d3d_adapter_luid_.HighPart) {
      d3d_ctx.Reset();
      d3d_dev.Reset();
      const D3D_FEATURE_LEVEL levels[] = {D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0};
      D3D_FEATURE_LEVEL got_level = D3D_FEATURE_LEVEL_11_0;
      if (FAILED(D3D11CreateDevice(
            device_adapter.Get(),
            D3D_DRIVER_TYPE_UNKNOWN,
            nullptr,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            levels,
            2,
            D3D11_SDK_VERSION,
            &d3d_dev,
            &got_level,
            &d3d_ctx)) || !d3d_dev || !d3d_ctx) {
        return false;
      }
      d3d_adapter_luid_ = device_luid;
    }

    if (target.virtual_only) target_factory_ = factory;
    target_resolved_ = true;
    return true;
  }

  bool WinlogonSharedCapturer::capture(
    const WindowsCaptureTarget &target,
    uint32_t display_index,
    bool composite_cursor,
    Microsoft::WRL::ComPtr<ID3D11Device> &d3d_dev,
    Microsoft::WRL::ComPtr<ID3D11DeviceContext> &d3d_ctx,
    CapturedDesktopFrame &out_frame,
    const ConsumeTextureFn &consume_fn
  ) noexcept {
    if (!ensure_target_and_device(target, display_index, d3d_dev, d3d_ctx)) {
      return false;
    }

    auto &broker = platf::winlogon_broker::WinlogonBrokerClient::instance();
    stream_open_ = true;
    auto shared = broker.acquire_shared_frame(d3d_dev.Get(), target_luid_, target_output_idx_, 0U);
    if (cross_session_auto_target_ &&
        shared.status == platf::winlogon_broker::BrokerStatus::DeviceOrDuplicationError &&
        (shared.adapter_luid.LowPart != 0 || shared.adapter_luid.HighPart != 0) &&
        (shared.adapter_luid.LowPart != d3d_adapter_luid_.LowPart ||
         shared.adapter_luid.HighPart != d3d_adapter_luid_.HighPart)) {
      broker_preferred_luid_ = shared.adapter_luid;
      target_resolved_ = false;
      if (ensure_target_and_device(target, display_index, d3d_dev, d3d_ctx)) {
        shared = broker.acquire_shared_frame(d3d_dev.Get(), target_luid_, target_output_idx_, 0U);
      }
    }
    if (target.virtual_only) {
      using Status = platf::winlogon_broker::BrokerStatus;
      if (shared.status == Status::TimeoutNoFrame && !last_frame_id_) return false;
      if ((shared.status == Status::Ok || shared.status == Status::TimeoutNoFrame) &&
          (!target_factory_ || !target_factory_->IsCurrent() ||
           shared.adapter_luid.LowPart != target_luid_.LowPart ||
           shared.adapter_luid.HighPart != target_luid_.HighPart ||
           !target.accepts_frame(shared.width, shared.height))) {
        reset();
        return false;
      }
    } else if (shared.width > 0U && shared.height > 0U &&
        (cross_session_auto_target_ ||
         active_viewport_.width != static_cast<int>(shared.width) ||
         active_viewport_.height != static_cast<int>(shared.height))) {
      const int vx = cross_session_auto_target_ ? 0 : active_viewport_.x;
      const int vy = cross_session_auto_target_ ? 0 : active_viewport_.y;
      active_viewport_ = StreamViewport {vx, vy, static_cast<int>(shared.width), static_cast<int>(shared.height)};
    }

    POINT cur_pt {};
    const bool has_cur = broker.latest_winlogon_cursor_pos(cur_pt);
    const bool cursor_moved = composite_cursor &&
      (has_cur != last_has_cursor_ ||
       (has_cur && (cur_pt.x != last_cursor_x_ || cur_pt.y != last_cursor_y_)));

    const auto consume_under_keyed_mutex = [&](bool pointer_only) noexcept -> bool {
      if (!shared.shared_texture || !shared.keyed_mutex) return false;
      const HRESULT lock_hr = shared.keyed_mutex->AcquireSync(0, 100);
      if (lock_hr != S_OK && lock_hr != static_cast<HRESULT>(WAIT_ABANDONED)) {
        return false;
      }
      struct ScopedMutexUnlock {
        IDXGIKeyedMutex *mtx = nullptr;
        ~ScopedMutexUnlock() {
          if (mtx) (void) mtx->ReleaseSync(0);
        }
      } unlock {shared.keyed_mutex.Get()};

      D3D11_TEXTURE2D_DESC desc {};
      shared.shared_texture->GetDesc(&desc);
      if (desc.Width == 0U || desc.Height == 0U || !target.accepts_frame(desc.Width, desc.Height)) return false;
      if (active_viewport_.width <= 0 || active_viewport_.height <= 0) {
        active_viewport_.width = static_cast<int>(desc.Width);
        active_viewport_.height = static_cast<int>(desc.Height);
      }
      const bool ok = consume_fn(shared.shared_texture.Get(), desc, active_viewport_, pointer_only);
      d3d_ctx->Flush();
      if (ok) {
        if (shared.frame_id != 0ULL) last_frame_id_ = shared.frame_id;
        last_has_cursor_ = has_cur;
        last_cursor_x_ = cur_pt.x;
        last_cursor_y_ = cur_pt.y;
        if (!out_frame.is_duplicate_idle) {
          out_frame.backend_name = "winlogon-vram";
        }
      }
      return ok;
    };

    if (shared.status == platf::winlogon_broker::BrokerStatus::TimeoutNoFrame) {
      if (last_frame_id_ == 0ULL) return false;
      if (!cursor_moved) {
        out_frame.is_duplicate_idle = true;
        return true;
      }
      return consume_under_keyed_mutex(true /*pointer_only*/);
    }

    if (shared.status != platf::winlogon_broker::BrokerStatus::Ok) {
      if (shared.status == platf::winlogon_broker::BrokerStatus::DesktopSwitchReinit ||
          shared.status == platf::winlogon_broker::BrokerStatus::DeviceOrDuplicationError) {
        // Every output can restart frame IDs at one after a device loss.
        reset();
      }
      return false;
    }

    if (last_frame_id_ != 0ULL && shared.frame_id == last_frame_id_ && !cursor_moved) {
      out_frame.is_duplicate_idle = true;
      return true;
    }
    const bool pointer_only = (last_frame_id_ != 0ULL && shared.frame_id == last_frame_id_ && cursor_moved);
    return consume_under_keyed_mutex(pointer_only);
  }

}  // namespace vibe::host_daemon
#endif
