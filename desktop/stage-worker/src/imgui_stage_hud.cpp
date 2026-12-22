/**
 * @file desktop/stage-worker/src/imgui_stage_hud.cpp
 * @brief Implementation of `ImGuiStageHud` (`imgui.md` §1-§3 & `unified-desktop-ui-fusion-architecture.md` §5.2).
 */
#include "ui_messages.h"
#include "imgui_stage_hud.h"

#include <algorithm>
#include <cmath>
#include <cstdio>

namespace vibe::stage {

  namespace {

    // Exact Dark Mode sRGB palette from `imgui.md` §1.1
    constexpr VibeHudTheme kDarkTheme {
      .window_bg = {0.043f, 0.055f, 0.075f, 0.95f},      // #0B0E13 @ 95%
      .card_bg = {0.098f, 0.110f, 0.129f, 1.00f},        // #191C21
      .control_bg = {0.114f, 0.125f, 0.145f, 1.00f},     // #1D2025
      .control_hover = {0.153f, 0.165f, 0.188f, 1.00f},  // #272A30
      .text = {0.882f, 0.886f, 0.914f, 1.00f},           // #E1E2E9
      .text_muted = {0.741f, 0.784f, 0.820f, 1.00f},     // #BDC8D1
      .border = {0.243f, 0.282f, 0.310f, 1.00f},         // #3E484F
      .primary = {0.345f, 0.651f, 1.000f, 1.00f},        // #58A6FF
      .secondary = {0.184f, 0.816f, 0.549f, 1.00f},      // #2FD08C
      .tertiary = {1.000f, 0.757f, 0.463f, 1.00f},       // #FFC176
      .error = {1.000f, 0.706f, 0.671f, 1.00f},          // #FFB4AB
    };

    // Exact Light Mode sRGB palette from `imgui.md` §1.2
    constexpr VibeHudTheme kLightTheme {
      .window_bg = {1.000f, 1.000f, 1.000f, 0.95f},      // #FFFFFF @ 95%
      .card_bg = {1.000f, 1.000f, 1.000f, 1.00f},        // #FFFFFF
      .control_bg = {1.000f, 1.000f, 1.000f, 1.00f},     // #FFFFFF
      .control_hover = {0.957f, 0.965f, 0.976f, 1.00f},  // #F4F6F9
      .text = {0.078f, 0.086f, 0.102f, 1.00f},           // #14161A
      .text_muted = {0.306f, 0.337f, 0.392f, 1.00f},     // #4E5664
      .border = {0.882f, 0.898f, 0.925f, 1.00f},         // #E1E5EC
      .primary = {0.000f, 0.361f, 0.773f, 1.00f},        // #005CC5
      .secondary = {0.016f, 0.424f, 0.259f, 1.00f},      // #046C42
      .tertiary = {0.561f, 0.318f, 0.000f, 1.00f},       // #8F5100
      .error = {0.729f, 0.102f, 0.102f, 1.00f},          // #BA1A1A
    };

  }  // namespace

  ImGuiStageHud::ImGuiStageHud() noexcept {
    configure_flags(0x03U);
  }

  void ImGuiStageHud::configure_flags(uint32_t requested_imgui_config_flags) noexcept {
    config_flags_ = requested_imgui_config_flags & ~kForbiddenImGuiViewportsEnableFlag;
  }

  void ImGuiStageHud::set_swapchain_color_space(SwapChainColorSpace cs, float sdr_white_nits) noexcept {
    color_space_ = cs;
    sdr_white_nits_ = std::clamp(sdr_white_nits, 80.0f, 600.0f);
  }

  HudUserActionKind ImGuiStageHud::toggle_theme_mode() noexcept {
    theme_mode_ = theme_mode_ == HudThemeMode::System ? HudThemeMode::Light :
      theme_mode_ == HudThemeMode::Light ? HudThemeMode::Dark : HudThemeMode::System;
    return HudUserActionKind::ToggleThemeMode;
  }

  float ImGuiStageHud::compute_recommended_dpi_scale(
    uint32_t swapchain_width,
    uint32_t swapchain_height,
    float os_dpi_scale
  ) noexcept {
    const float safe_os = std::isfinite(os_dpi_scale) ? std::clamp(os_dpi_scale, 0.75f, 3.5f) : 1.0f;
    float res_scale = 1.0f;
    if (swapchain_height > 0U && swapchain_width > 0U) {
      const float short_edge = static_cast<float>(std::min(swapchain_width, swapchain_height));
      res_scale = short_edge / 1080.0f;
    }
    return std::clamp(std::max(safe_os, res_scale), 0.85f, 3.0f);
  }

  void ImGuiStageHud::set_dpi_scale(float dpi_scale) noexcept {
    dpi_scale_ = std::isfinite(dpi_scale) ? std::clamp(dpi_scale, 0.85f, 3.0f) : 1.0f;
  }

  VibeHudStyleMetrics ImGuiStageHud::scaled_style_metrics(uint32_t viewport_width) const noexcept {
    const float s = dpi_scale_;
    const float border_px = std::max(1.0f, std::round(1.0f * s));
    const float desired_pill_w = kBaseHudPillMaxWidthPx * s;
    const uint32_t effective_vw = viewport_width > 0U ? viewport_width : telemetry_.width;
    float avail_w = desired_pill_w;
    if (effective_vw > 0U) {
      const float vw_f = static_cast<float>(effective_vw);
      avail_w = std::min(vw_f, std::max(240.0f, vw_f - 32.0f * s));
    }
    const float eff_w = std::min(desired_pill_w, avail_w);
    const uint8_t cols = (eff_w < 360.0f * s) ? 1U : ((eff_w < 680.0f * s) ? 2U : 4U);

    return VibeHudStyleMetrics {
      .dpi_scale = s,
      .window_rounding = 12.0f * s,
      .child_rounding = 8.0f * s,
      .frame_rounding = 6.0f * s,
      .popup_rounding = 8.0f * s,
      .window_border_size = border_px,
      .frame_border_size = border_px,
      .window_padding = {16.0f * s, 12.0f * s},
      .frame_padding = {10.0f * s, 6.0f * s},
      .item_spacing = {12.0f * s, 10.0f * s},
      .anchor_pivot = {0.5f, 0.0f},
      .top_pill_offset_y = 16.0f * s,
      .effective_pill_width = eff_w,
      .action_grid_columns = cols,
    };
  }

  const VibeHudTheme &ImGuiStageHud::palette_for_mode(HudThemeMode mode) noexcept {
    return (mode == HudThemeMode::Light) ? kLightTheme : kDarkTheme;
  }

  float ImGuiStageHud::srgb_channel_to_linear(float srgb_channel) noexcept {
    const float c = std::clamp(srgb_channel, 0.0f, 1.0f);
    return (c <= 0.04045f) ? (c / 12.92f) : std::pow((c + 0.055f) / 1.055f, 2.4f);
  }

  HudColorRgbaFloat ImGuiStageHud::srgb_color_to_linear(HudColorRgbaFloat srgb) noexcept {
    return HudColorRgbaFloat {
      srgb_channel_to_linear(srgb.r),
      srgb_channel_to_linear(srgb.g),
      srgb_channel_to_linear(srgb.b),
      std::clamp(srgb.a, 0.0f, 1.0f),
    };
  }

  VibeHudTheme ImGuiStageHud::calibrated_active_theme() const noexcept {
    const VibeHudTheme &raw = palette_for_mode(resolved_theme());
    if (color_space_ == SwapChainColorSpace::SdrSrgb8) {
      return raw;
    }
    const auto map_token = [this](HudColorRgbaFloat srgb_tok) noexcept {
      return transform_hud_color(srgb_color_to_linear(srgb_tok));
    };
    return VibeHudTheme {
      .window_bg = map_token(raw.window_bg),
      .card_bg = map_token(raw.card_bg),
      .control_bg = map_token(raw.control_bg),
      .control_hover = map_token(raw.control_hover),
      .text = map_token(raw.text),
      .text_muted = map_token(raw.text_muted),
      .border = map_token(raw.border),
      .primary = map_token(raw.primary),
      .secondary = map_token(raw.secondary),
      .tertiary = map_token(raw.tertiary),
      .error = map_token(raw.error),
    };
  }

  void ImGuiStageHud::set_expanded(bool expanded, bool immediate) noexcept {
    drawer_expanded_ = expanded;
    if (immediate) {
      drawer_anim_t_ = expanded ? 1.0f : 0.0f;
    }
  }

  void ImGuiStageHud::advance_animation(float dt_seconds) noexcept {
    if (!std::isfinite(dt_seconds) || dt_seconds <= 0.0f) {
      return;
    }
    if (drawer_expanded_) {
      drawer_anim_t_ = std::min(1.0f, drawer_anim_t_ + dt_seconds / kHudExpandAnimDurationSec);
    } else {
      drawer_anim_t_ = std::max(0.0f, drawer_anim_t_ - dt_seconds / kHudCollapseAnimDurationSec);
    }
  }

  float ImGuiStageHud::drawer_open_progress() const noexcept {
    // Cubic ease-out (`1 - (1 - t)^3`) matching Stitch `surface-enter` / `surface-exit` curve.
    const float t = std::clamp(drawer_anim_t_, 0.0f, 1.0f);
    const float inv = 1.0f - t;
    return 1.0f - inv * inv * inv;
  }

  void ImGuiStageHud::update_telemetry(const HudTelemetryModel &model) noexcept {
    if (model.alert == HudAlertLevel::None || model.alert != telemetry_.alert) {
      alert_dismissed_ = false;
      dismissed_fec_pct_ = 0U;
    } else if (
      alert_dismissed_ &&
      model.alert == HudAlertLevel::HighJitterOrFecActive &&
      model.active_fec_pct >= static_cast<uint8_t>(std::min(100, static_cast<int>(dismissed_fec_pct_) + 15))
    ) {
      // Re-unsuppress alert if FEC severity spikes significantly (>= +15%) after user dismissal.
      alert_dismissed_ = false;
    }
    telemetry_ = model;
    if (adaptive_bitrate_override_) {
      telemetry_.adaptive_bitrate = true;
    }
  }

  HudUserActionKind ImGuiStageHud::select_resolution_preset(
    HudResolutionPreset preset,
    uint32_t local_monitor_w,
    uint32_t local_monitor_h
  ) noexcept {
    switch (preset) {
      case HudResolutionPreset::Fhd1080p:
        telemetry_.width = 1920U;
        telemetry_.height = 1080U;
        break;
      case HudResolutionPreset::Qhd2k:
        telemetry_.width = 2560U;
        telemetry_.height = 1440U;
        break;
      case HudResolutionPreset::Uhd4k:
        telemetry_.width = 3840U;
        telemetry_.height = 2160U;
        break;
      case HudResolutionPreset::FollowLocalMonitor:
        telemetry_.width = std::max(640U, local_monitor_w);
        telemetry_.height = std::max(480U, local_monitor_h);
        break;
    }
    return HudUserActionKind::ReconfigureBitrateOrFps;
  }

  HudUserActionKind ImGuiStageHud::select_fps_preset(HudFpsPreset preset) noexcept {
    switch (preset) {
      case HudFpsPreset::Hz60:
        telemetry_.fps_x100 = 6000U;
        break;
      case HudFpsPreset::Hz120:
        telemetry_.fps_x100 = 12000U;
        break;
      case HudFpsPreset::Hz144:
        telemetry_.fps_x100 = 14400U;
        break;
      case HudFpsPreset::Hz240:
        telemetry_.fps_x100 = 24000U;
        break;
    }
    return HudUserActionKind::ReconfigureBitrateOrFps;
  }

  HudUserActionKind ImGuiStageHud::select_bitrate_preset(HudBitratePreset preset) noexcept {
    switch (preset) {
      case HudBitratePreset::Mbps40:
        telemetry_.bitrate_kbps = 40000U;
        telemetry_.adaptive_bitrate = false;
        adaptive_bitrate_override_ = false;
        break;
      case HudBitratePreset::Mbps80:
        telemetry_.bitrate_kbps = 80000U;
        telemetry_.adaptive_bitrate = false;
        adaptive_bitrate_override_ = false;
        break;
      case HudBitratePreset::Mbps120:
        telemetry_.bitrate_kbps = 120000U;
        telemetry_.adaptive_bitrate = false;
        adaptive_bitrate_override_ = false;
        break;
      case HudBitratePreset::Adaptive:
        telemetry_.adaptive_bitrate = true;
        adaptive_bitrate_override_ = true;
        break;
    }
    return HudUserActionKind::ReconfigureBitrateOrFps;
  }

  HudUserActionKind ImGuiStageHud::trigger_open_file_clipboard() noexcept {
    file_clipboard_requested_ = true;
    return HudUserActionKind::OpenFileClipboardPanel;
  }

  bool ImGuiStageHud::consume_file_clipboard_request() noexcept {
    const bool pending = file_clipboard_requested_;
    file_clipboard_requested_ = false;
    return pending;
  }

  HudUserActionKind ImGuiStageHud::trigger_send_ctrl_alt_del() noexcept {
    ++ctrl_alt_del_sent_count_;
    return HudUserActionKind::SendCtrlAltDel;
  }

  HudUserActionKind ImGuiStageHud::dismiss_alert_badge() noexcept {
    alert_dismissed_ = true;
    dismissed_fec_pct_ = telemetry_.active_fec_pct;
    return HudUserActionKind::DismissNetworkAlert;
  }

  float ImGuiStageHud::linear_nits_to_st2084_pq(float luminance_nits) noexcept {
    constexpr float kM1 = 2610.0f / 16384.0f;
    constexpr float kM2 = (2523.0f / 4096.0f) * 128.0f;
    constexpr float kC1 = 3424.0f / 4096.0f;
    constexpr float kC2 = (2413.0f / 4096.0f) * 32.0f;
    constexpr float kC3 = (2392.0f / 4096.0f) * 32.0f;

    const float y = std::clamp(luminance_nits / 10000.0f, 0.0f, 1.0f);
    if (y <= 0.0f) {
      return 0.0f;
    }
    const float ym1 = std::pow(y, kM1);
    const float num = kC1 + kC2 * ym1;
    const float den = 1.0f + kC3 * ym1;
    return std::pow(num / den, kM2);
  }

  HudColorRgbaFloat ImGuiStageHud::transform_hud_color(HudColorRgbaFloat linear_srgb) const noexcept {
    const float r = std::clamp(linear_srgb.r, 0.0f, 1.0f);
    const float g = std::clamp(linear_srgb.g, 0.0f, 1.0f);
    const float b = std::clamp(linear_srgb.b, 0.0f, 1.0f);
    const float a = std::clamp(linear_srgb.a, 0.0f, 1.0f);

    switch (color_space_) {
      case SwapChainColorSpace::SdrSrgb8:
        return HudColorRgbaFloat {r, g, b, a};

      case SwapChainColorSpace::HdrScRgbFp16: {
        const float gain = sdr_white_nits_ / 80.0f;
        return HudColorRgbaFloat {r * gain, g * gain, b * gain, a};
      }

      case SwapChainColorSpace::Hdr10Pq1010102: {
        const float r2020 = 0.627404f * r + 0.329283f * g + 0.043313f * b;
        const float g2020 = 0.069097f * r + 0.919540f * g + 0.011362f * b;
        const float b2020 = 0.016391f * r + 0.088013f * g + 0.895595f * b;
        return HudColorRgbaFloat {
          linear_nits_to_st2084_pq(r2020 * sdr_white_nits_),
          linear_nits_to_st2084_pq(g2020 * sdr_white_nits_),
          linear_nits_to_st2084_pq(b2020 * sdr_white_nits_),
          a,
        };
      }
    }
    return HudColorRgbaFloat {r, g, b, a};
  }

  HudUserActionKind ImGuiStageHud::handle_hotkey(
    bool ctrl_down,
    bool alt_down,
    bool shift_down,
    char key_ascii_upper
  ) noexcept {
    if (ctrl_down && alt_down && !shift_down && key_ascii_upper == 'M') {
      set_expanded(!drawer_expanded_, false);
      return HudUserActionKind::ToggleDrawer;
    }
    if (!(ctrl_down && alt_down && shift_down)) {
      return HudUserActionKind::None;
    }
    switch (key_ascii_upper) {
      case 'Q':
        teardown_requested_ = true;
        return HudUserActionKind::DisconnectTeardown;
      case 'S':
        set_expanded(!drawer_expanded_, false);
        return HudUserActionKind::ToggleDrawer;
      case 'P':
        telemetry_.privacy_curtain_active = !telemetry_.privacy_curtain_active;
        return HudUserActionKind::TogglePrivacyCurtain;
      case 'T':
        return toggle_theme_mode();
      default:
        return HudUserActionKind::None;
    }
  }

  HudPassOutput ImGuiStageHud::begin_and_record_same_swapchain_pass(uint32_t viewport_width) noexcept {
    HudPassOutput out {};
    out.theme_mode = theme_mode_;
    out.metrics = scaled_style_metrics(viewport_width);
    out.calibrated_white_sample = transform_hud_color(HudColorRgbaFloat {1.0f, 1.0f, 1.0f, 1.0f});
    out.calibrated_theme = calibrated_active_theme();
    out.drawer_open_progress = drawer_open_progress();

    const bool drawer_visible = drawer_expanded_ || drawer_anim_t_ > 0.0f;
    const bool show_alert = is_alert_badge_visible();
    if (!drawer_visible && !show_alert) {
      ++zero_draw_fastpath_frames_;
      out.gpu_pass_recorded = false;
      out.draw_call_count = 0U;
      out.vertex_count = 0U;
      return out;
    }

    out.gpu_pass_recorded = true;
    out.drawer_body_visible = drawer_visible;
    out.alert_badge_visible = show_alert;

    const double g2g_ms = static_cast<double>(telemetry_.latest_e2e.total_glass_to_glass_us) / 1000.0;
    const double mbps = static_cast<double>(telemetry_.bitrate_kbps) / 1000.0;
    const double fps = static_cast<double>(telemetry_.fps_x100) / 100.0;

    if (show_alert) {
      char alert_buf[128] = {};
      if (telemetry_.alert == HudAlertLevel::PathMigrated) {
        std::snprintf(alert_buf, sizeof(alert_buf), ::vv::ui::path_switched(), g2g_ms);
      } else if (telemetry_.alert == HudAlertLevel::PrivilegeDesktopBlocked) {
        std::snprintf(alert_buf, sizeof(alert_buf), ::vv::ui::secure_unavailable());
      } else {
        std::snprintf(
          alert_buf,
          sizeof(alert_buf),
          ::vv::ui::network_fec(),
          static_cast<unsigned>(telemetry_.active_fec_pct)
        );
      }
      out.alert_badge_text = alert_buf;
    }

    char buf[320] = {};
    if (drawer_visible) {
      out.draw_call_count = 1U;
      out.vertex_count = show_alert ? 128U : 112U;
      char bitrate_str[32] = {};
      if (telemetry_.adaptive_bitrate) {
        std::snprintf(bitrate_str, sizeof(bitrate_str), ::vv::ui::adaptive());
      } else {
        std::snprintf(bitrate_str, sizeof(bitrate_str), "%5.1f Mbps", mbps);
      }
      std::snprintf(
        buf,
        sizeof(buf),
        ::vv::ui::hud_summary(),
        telemetry_.host_display_name.c_str(),
        telemetry_.direct_p2p_active ? ::vv::ui::direct_p2p() : ::vv::ui::relayed(),
        telemetry_.width,
        telemetry_.height,
        fps,
        bitrate_str,
        g2g_ms,
        telemetry_.privacy_curtain_active ? ::vv::ui::on() : ::vv::ui::off(),
        theme_label(theme_mode_)
      );
    } else {
      out.draw_call_count = 1U;
      out.vertex_count = 16U;
      std::snprintf(buf, sizeof(buf), "%s", out.alert_badge_text.c_str());
    }
    out.status_summary = buf;
    return out;
  }

}  // namespace vibe::stage
