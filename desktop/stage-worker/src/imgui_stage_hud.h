/**
 * @file desktop/stage-worker/src/imgui_stage_hud.h
 * @brief Single-SwapChain GPU stage drawer with Stitch Dark/Light dual themes & multi-DPI scaling
 *        (`unified-desktop-ui-fusion-architecture.md` §1, §3.2, §5.2 & `imgui.md` §1-§3).
 *
 * Graphics Pipeline Invariants (§5.2):
 *  1. **Single-SwapChain Independent Flip Preservation**:
 *     - `ImGuiConfigFlags_ViewportsEnable` (`0x00000400`) is **strictly masked OFF** — zero child windows
 *       and zero secondary SwapChains are ever created.
 *     - When the drawer is collapsed (`drawer_anim_t_ == 0`) AND no visible network alert badge is active,
 *       `begin_and_record_same_swapchain_pass()` emits **`0` draw calls**, preserving pure 1-pass
 *       `Hardware: Independent Flip`.
 *  2. **HDR10 PQ / scRGB Luminance Matching (`203 nits` Reference White)**:
 *     - Gamma-encoded sRGB tokens from `imgui.md` are decoded via IEC 61966-2-1 piecewise `srgb_to_linear`
 *       before scaling to `sdr_white_nits` (`203.0f nits`) on `R10G10B10A2_UNORM` (BT.2020 + ST.2084 PQ)
 *       or `R16G16B16A16_FLOAT` (scRGB linear, `1.0 == 80 nits`).
 *  3. **Multi-Resolution & High-DPI Geometry Adaptation**:
 *     - Scales `imgui.md` §2 Tailwind-aligned rounding, padding, item spacing, and `896px` pill width
 *       across 1080p..4K+ swapchains and `100%..300%` OS DPI factors without horizontal clipping,
 *       switching to a 2-column responsive action grid on narrow split-screen windows.
 */
#pragma once

#include "ui_messages.h"
#include "stage_appearance.h"
#include <cstdint>
#include <string>

#include "../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"

namespace vibe::stage {

  /// Bit value matching Dear ImGui's `ImGuiConfigFlags_ViewportsEnable` (`1 << 10`), permanently forbidden.
  inline constexpr uint32_t kForbiddenImGuiViewportsEnableFlag = (1U << 10U);
  inline constexpr float kDefaultHdrSdrWhiteNits = 203.0f;
  inline constexpr float kBaseHudPillMaxWidthPx = 896.0f;
  inline constexpr float kHudExpandAnimDurationSec = 0.200f;
  inline constexpr float kHudCollapseAnimDurationSec = 0.140f;

  enum class SwapChainColorSpace : uint8_t {
    SdrSrgb8 = 0,
    Hdr10Pq1010102 = 1,    // R10G10B10A2_UNORM ST.2084 PQ (1.0 == 10,000 nits)
    HdrScRgbFp16 = 2,      // R16G16B16A16_FLOAT Linear scRGB (1.0 == 80 nits)
  };

  enum class HudAlertLevel : uint8_t {
    None = 0,
    PathMigrated = 1,
    HighJitterOrFecActive = 2,
    PrivilegeDesktopBlocked = 3,
  };

  enum class HudResolutionPreset : uint8_t {
    Fhd1080p = 0,          // 1920x1080
    Qhd2k = 1,             // 2560x1440
    Uhd4k = 2,             // 3840x2160
    FollowLocalMonitor = 3,
  };

  enum class HudFpsPreset : uint8_t {
    Hz60 = 0,
    Hz120 = 1,
    Hz144 = 2,
    Hz240 = 3,
  };

  enum class HudBitratePreset : uint8_t {
    Mbps40 = 0,
    Mbps80 = 1,
    Mbps120 = 2,
    Adaptive = 3,
  };

  struct HudColorRgbaFloat {
    float r = 0.0f;
    float g = 0.0f;
    float b = 0.0f;
    float a = 1.0f;
  };

  struct HudVec2Float {
    float x = 0.0f;
    float y = 0.0f;
  };

  /// Exact 11-token dual-mode palette from `imgui.md` §1.1 (Dark) & §1.2 (Light).
  struct VibeHudTheme {
    HudColorRgbaFloat window_bg {};      // surface-container-lowest (95% alpha)
    HudColorRgbaFloat card_bg {};        // surface-container-low
    HudColorRgbaFloat control_bg {};     // surface-container
    HudColorRgbaFloat control_hover {};  // surface-container-high
    HudColorRgbaFloat text {};           // on-surface
    HudColorRgbaFloat text_muted {};     // on-surface-variant
    HudColorRgbaFloat border {};         // outline-variant
    HudColorRgbaFloat primary {};        // bitrate highlight / focus border
    HudColorRgbaFloat secondary {};      // P2P direct / G2G / privacy curtain active
    HudColorRgbaFloat tertiary {};       // FEC / network jitter alert badge
    HudColorRgbaFloat error {};          // disconnect button border & text
  };

  /// Tailwind-aligned Dear ImGui geometry metrics scaled by active DPI factor (`imgui.md` §2).
  struct VibeHudStyleMetrics {
    float dpi_scale = 1.0f;
    float window_rounding = 12.0f;
    float child_rounding = 8.0f;
    float frame_rounding = 6.0f;
    float popup_rounding = 8.0f;
    float window_border_size = 1.0f;
    float frame_border_size = 1.0f;
    HudVec2Float window_padding {16.0f, 12.0f};
    HudVec2Float frame_padding {10.0f, 6.0f};
    HudVec2Float item_spacing {12.0f, 10.0f};
    HudVec2Float anchor_pivot {0.5f, 0.0f};
    float top_pill_offset_y = 16.0f;
    float effective_pill_width = kBaseHudPillMaxWidthPx;
    uint8_t action_grid_columns = 4U;  // 4 cols normally; wraps to 2 cols on narrow split-screen windows
  };

  struct HudTelemetryModel {
    std::string host_display_name = ::vv::ui::demo_machine();
    uint32_t width = 2560;
    uint32_t height = 1440;
    uint32_t fps_x100 = 12000;
    uint32_t bitrate_kbps = 80000;
    bool adaptive_bitrate = false;
    uint8_t active_fec_pct = 0;
    bool hdr10_active = false;
    bool privacy_curtain_active = false;
    bool direct_p2p_active = true;
    VibeCE2eDiagnostic latest_e2e {};
    HudAlertLevel alert = HudAlertLevel::None;
  };

  struct HudPassOutput {
    bool gpu_pass_recorded = false;
    bool drawer_body_visible = false;
    bool alert_badge_visible = false;
    float drawer_open_progress = 0.0f;  // eased [0..1] progress (`surface-enter` 200ms / `surface-exit` 140ms)
    uint32_t draw_call_count = 0;
    uint32_t vertex_count = 0;
    HudThemeMode theme_mode = HudThemeMode::System;
    VibeHudStyleMetrics metrics {};
    HudColorRgbaFloat calibrated_white_sample {};
    VibeHudTheme calibrated_theme {};
    std::string status_summary;
    std::string alert_badge_text;
  };

  enum class HudUserActionKind : uint8_t {
    None = 0,
    ToggleDrawer = 1,
    TogglePrivacyCurtain = 2,
    ReconfigureBitrateOrFps = 3,
    DisconnectTeardown = 4,
    ToggleThemeMode = 5,
    OpenFileClipboardPanel = 6,
    SendCtrlAltDel = 7,
    DismissNetworkAlert = 8,
  };

  class ImGuiStageHud {
  public:
    ImGuiStageHud() noexcept;

    void configure_flags(uint32_t requested_imgui_config_flags) noexcept;

    [[nodiscard]] uint32_t effective_config_flags() const noexcept {
      return config_flags_;
    }

    void set_swapchain_color_space(
      SwapChainColorSpace cs,
      float sdr_white_nits = kDefaultHdrSdrWhiteNits
    ) noexcept;

    void set_theme_mode(HudThemeMode mode) noexcept {
      theme_mode_ = mode;
    }

    [[nodiscard]] HudThemeMode theme_mode() const noexcept {
      return theme_mode_;
    }

    void set_system_palette(HudThemeMode mode) noexcept {
      if (mode != HudThemeMode::System) system_palette_ = mode;
    }

    [[nodiscard]] HudThemeMode resolved_theme() const noexcept {
      return theme_mode_ == HudThemeMode::System ? system_palette_ : theme_mode_;
    }

    HudUserActionKind toggle_theme_mode() noexcept;

    [[nodiscard]] static float compute_recommended_dpi_scale(
      uint32_t swapchain_width,
      uint32_t swapchain_height,
      float os_dpi_scale = 1.0f
    ) noexcept;

    void set_dpi_scale(float dpi_scale) noexcept;

    [[nodiscard]] float dpi_scale() const noexcept {
      return dpi_scale_;
    }

    [[nodiscard]] VibeHudStyleMetrics scaled_style_metrics(uint32_t viewport_width = 0U) const noexcept;

    [[nodiscard]] static const VibeHudTheme &palette_for_mode(HudThemeMode mode) noexcept;

    [[nodiscard]] VibeHudTheme calibrated_active_theme() const noexcept;

    void set_expanded(bool expanded, bool immediate = true) noexcept;

    /// Advances smooth expand (`200 ms`) / collapse (`140 ms`) transition progress (`dt_seconds >= 0`).
    void advance_animation(float dt_seconds) noexcept;

    [[nodiscard]] float drawer_open_progress() const noexcept;

    [[nodiscard]] bool is_expanded() const noexcept {
      return drawer_expanded_;
    }

    void update_telemetry(const HudTelemetryModel &model) noexcept;

    [[nodiscard]] const HudTelemetryModel &telemetry() const noexcept {
      return telemetry_;
    }

    HudUserActionKind select_resolution_preset(
      HudResolutionPreset preset,
      uint32_t local_monitor_w = 2560U,
      uint32_t local_monitor_h = 1440U
    ) noexcept;
    HudUserActionKind select_fps_preset(HudFpsPreset preset) noexcept;
    HudUserActionKind select_bitrate_preset(HudBitratePreset preset) noexcept;

    HudUserActionKind trigger_open_file_clipboard() noexcept;
    bool consume_file_clipboard_request() noexcept;
    HudUserActionKind trigger_send_ctrl_alt_del() noexcept;
    HudUserActionKind dismiss_alert_badge() noexcept;

    [[nodiscard]] bool is_alert_badge_visible() const noexcept {
      return telemetry_.alert != HudAlertLevel::None && !alert_dismissed_;
    }

    [[nodiscard]] uint32_t ctrl_alt_del_sent_count() const noexcept {
      return ctrl_alt_del_sent_count_;
    }

    [[nodiscard]] bool file_clipboard_panel_requested() const noexcept {
      return file_clipboard_requested_;
    }

    [[nodiscard]] HudUserActionKind handle_hotkey(
      bool ctrl_down,
      bool alt_down,
      bool shift_down,
      char key_ascii_upper
    ) noexcept;

    [[nodiscard]] HudPassOutput begin_and_record_same_swapchain_pass(
      uint32_t viewport_width = 0U
    ) noexcept;

    /// IEC 61966-2-1 piecewise sRGB electro-optical transfer function (`gamma -> linear [0..1]`).
    [[nodiscard]] static float srgb_channel_to_linear(float srgb_channel) noexcept;
    [[nodiscard]] static HudColorRgbaFloat srgb_color_to_linear(HudColorRgbaFloat srgb) noexcept;

    [[nodiscard]] static float linear_nits_to_st2084_pq(float luminance_nits) noexcept;

    [[nodiscard]] HudColorRgbaFloat transform_hud_color(HudColorRgbaFloat linear_srgb) const noexcept;

    [[nodiscard]] uint64_t zero_draw_fastpath_frames() const noexcept {
      return zero_draw_fastpath_frames_;
    }

    [[nodiscard]] bool teardown_requested() const noexcept {
      return teardown_requested_;
    }

  private:
    uint32_t config_flags_ = 0U;
    SwapChainColorSpace color_space_ = SwapChainColorSpace::SdrSrgb8;
    HudThemeMode theme_mode_ = HudThemeMode::System;
    HudThemeMode system_palette_ = HudThemeMode::Light;
    float sdr_white_nits_ = kDefaultHdrSdrWhiteNits;
    float dpi_scale_ = 1.0f;
    float drawer_anim_t_ = 0.0f;
    bool drawer_expanded_ = false;
    bool adaptive_bitrate_override_ = false;
    bool alert_dismissed_ = false;
    uint8_t dismissed_fec_pct_ = 0U;
    bool teardown_requested_ = false;
    bool file_clipboard_requested_ = false;
    uint32_t ctrl_alt_del_sent_count_ = 0U;
    uint64_t zero_draw_fastpath_frames_ = 0U;
    HudTelemetryModel telemetry_ {};
  };

}  // namespace vibe::stage
