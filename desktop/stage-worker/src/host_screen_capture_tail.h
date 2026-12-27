#pragma once

namespace vibe::host_daemon {

  void *HostScreenCapturer::frame_ready_event() const noexcept {
#if defined(_WIN32)
    if (!impl_->duplicate_wake) {
      return impl_->wgc.ready_event();
    }
#elif defined(__APPLE__)
    return impl_->apple.frame_ready_event();
#endif
    return nullptr;
  }

  void HostScreenCapturer::prepare_idle_scroll() {
#if defined(_WIN32)
    auto &c = *impl_;
    if (c.have_snapshot && c.desktop == DesktopState::Ordinary && c.gpu_cache &&
        (c.previous.experiments & video::experiment::move_rect)) {
      c.damage.prepare_scroll(c.d3d_dev.Get(), c.d3d_ctx.Get(), c.gpu_cache.Get());
    }
#endif
  }

  void HostScreenCapturer::committed() noexcept {
#if defined(_WIN32)
    if (impl_->gpu_cache && impl_->desktop == DesktopState::Ordinary) {
      impl_->reuse.committed();
    } else {
      impl_->reuse.forget();
    }
#elif defined(__APPLE__)
    impl_->apple.committed();
#elif defined(VIBE_HAS_X11)
    impl_->pending_change = false;
#endif
  }

  bool HostScreenCapturer::same_as_submitted(const CapturedDesktopFrame &frame) {
#if defined(_WIN32)
    auto &c = *impl_;
    return !frame.system_desktop && !frame.source_changed && frame.gpu_bgra &&
           frame.gpu_bgra == c.gpu_cache.Get() && c.reuse.same(c.damage, c.d3d_dev.Get(), c.d3d_ctx.Get(), c.gpu_cache.Get(), (c.previous.experiments & video::experiment::parallel_damage) != 0);
#else
    (void) frame;
    return false;
#endif
  }

  bool HostScreenCapturer::owns_input(const CapturedDesktopFrame &frame) const noexcept {
#if defined(_WIN32)
    return impl_->have_snapshot && frame.gpu_bgra && impl_->gpu_cache.Get() == frame.gpu_bgra &&
           impl_->desktop == DesktopState::Ordinary;
#elif defined(__APPLE__)
    return frame.apple_pixel && impl_->apple.can_publish();
#else
    (void) frame;
    return false;
#endif
  }

  bool HostScreenCapturer::capture_stream_frame(
    uint32_t display_index,
    CapturedDesktopFrame &out,
    StreamCaptureOptions options
  ) {
#if defined(_WIN32)
    auto &c = *impl_;
    const auto start = now_steady_us();
    bool direct = false;
    const auto state = Impl::current_desktop(&direct);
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
    if (options.preference != c.previous.preference) {
      c.policy = {};
    }
    c.previous = options;
    const auto now = std::chrono::steady_clock::now();
    const auto source = c.policy.select(state, options, now);
    if (reconfigure || source != c.selected || state != c.desktop) {
      c.transition(source, state, out);
    }
    if (source == CaptureSource::Blocked) {
      return false;
    }
    if (state == DesktopState::System) {
      if (!c.system_retry.ready(now)) {
        return false;
      }
      c.dxgi_unavailable = false;
    }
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
        if (!c.have_snapshot) {
          return false;
        }
        ok = true;
      } else {
        c.policy.wgc_failed();
        c.transition(CaptureSource::Dda, state, out);
      }
    }
    if (!ok && state == DesktopState::System) {
      ok = c.winlogon.capture(
        c.device_name,
        display_index,
        c.viewport,
        options.composite_cursor,
        c.d3d_dev,
        c.d3d_ctx,
        out,
        [&](ID3D11Texture2D *tex, const D3D11_TEXTURE2D_DESC &desc, const StreamViewport &, bool pointer_only) {
          if (c.have_snapshot && (c.dupl_w != desc.Width || c.dupl_h != desc.Height)) {
            c.have_snapshot = false;
            c.pending_reset = true;
          }
          c.dupl_w = desc.Width;
          c.dupl_h = desc.Height;
          if (!pointer_only) {
            out.changed_permille = 1000;
            out.changed_bounds = {0, 0, c.dupl_w, c.dupl_h};
          }
          return c.consume(tex, desc, out, options.allow_gpu, false, pointer_only, false);
        }
      );
    }
    if (!ok && (state != DesktopState::System || c.direct_desktop)) {
      ok = c.capture_dxgi(display_index, out, options.allow_gpu, 0);
    }
    if (state == DesktopState::System) {
      if (!ok) {
        const bool lost = c.direct_desktop ? !c.dupl : !c.winlogon.has_viewport();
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
      if (c.policy.select(state, options, std::chrono::steady_clock::now()) == CaptureSource::Wgc) {
        return false;
      }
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
    if (!ok) {
      return false;
    }
    if (c.policy.recheck_idle(options, out.is_duplicate_idle, c.masked_content, now)) {
      // Leave the IDR armed. Reopen on the next paced slot, retaining the
      // selected output, permission checks and transport sequence numbers.
      c.transition(c.selected, state, out);
      return false;
    }
    if (out.is_duplicate_idle) {
      out.changed_permille = 0;
    }
    out.experiments = options.experiments;
    out.system_desktop = state == DesktopState::System;
    out.source_changed = std::exchange(c.pending_reset, false);
    out.capture_dur_us = static_cast<uint32_t>(now_steady_us() - start);
    return true;
#elif defined(__APPLE__)
    const auto start = now_steady_us();
    if (display_index || !impl_->apple.capture(impl_->display_id, impl_->viewport, options, out)) {
      return false;
    }
    impl_->backend_label = out.backend_name;
    out.capture_dur_us = static_cast<uint32_t>(now_steady_us() - start);
    return true;
#elif defined(VIBE_HAS_X11)
    (void) display_index;
    const auto start = now_steady_us();
    if (!impl_->capture_x11(out, options.composite_cursor)) {
      return false;
    }
    out.experiments = options.experiments;
    out.capture_dur_us = static_cast<uint32_t>(now_steady_us() - start);
    return true;
#else
    (void) display_index;
    (void) out;
    (void) options;
    return false;
#endif
  }

  bool HostScreenCapturer::can_publish(const CapturedDesktopFrame &frame, bool allow_system) const {
#if defined(_WIN32)
    const auto state = Impl::current_desktop();
    return frame.system_desktop ? (allow_system && state == DesktopState::System) : state == DesktopState::Ordinary;
#elif defined(__APPLE__)
    (void) frame;
    (void) allow_system;
    return impl_->apple.can_publish();
#else
    (void) frame;
    (void) allow_system;
    return true;
#endif
  }

  std::string HostScreenCapturer::encode_preview_bmp_data_uri(
    const CapturedDesktopFrame &frame,
    uint32_t max_width,
    uint32_t max_height
  ) {
    if (frame.width == 0U || frame.height == 0U || frame.bgra_pixels.empty()) {
      return {};
    }
    const uint32_t dst_w = std::max(16U, std::min(frame.width, max_width));
    const uint32_t dst_h = std::max(16U, std::min(frame.height, max_height));
    const uint32_t row_padded = ((dst_w * 3U) + 3U) & ~3U;
    const uint32_t pixel_bytes = row_padded * dst_h, total_bytes = 54U + pixel_bytes;
    std::vector<uint8_t> bmp(total_bytes, 0U);
    bmp[0] = 'B';
    bmp[1] = 'M';
    auto put_u32 = [&bmp](std::size_t off, uint32_t v) {
      for (std::size_t k = 0; k < 4U; ++k) {
        bmp[off + k] = static_cast<uint8_t>((v >> (k * 8U)) & 0xFFU);
      }
    };
    put_u32(2U, total_bytes);
    put_u32(10U, 54U);
    put_u32(14U, 40U);
    put_u32(18U, dst_w);
    put_u32(22U, dst_h);
    bmp[26] = 1U;
    bmp[28] = 24U;
    put_u32(34U, pixel_bytes);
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
