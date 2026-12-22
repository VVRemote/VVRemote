/**
 * @file src/cbs_sps_policy.h
 * @brief Clean-room ITU-T H.264 (Rec. H.264 Annex E) & HEVC (Rec. H.265 §7.3.2.2.1 / Annex E)
 *        SPS VUI Zero-Reorder validation and rewrite policy (< 200 lines).
 *
 * Root Cause Remediated:
 *  1. Hardware encoders (NVENC / AMF / QSV / VAAPI) frequently emit `vui_parameters_present_flag = 1`
 *     solely to signal BT.709 / HDR10 color primaries while omitting `bitstream_restriction_flag = 1`
 *     or leaving `max_num_reorder_frames > 0` / `sps_max_num_reorder_pics[i] > 0`.
 *  2. Android `MediaCodec`, Apple `VideoToolbox`, and Windows `D3D11VA` allocate a 4–8 frame
 *     (`33..66 ms` @ 120 Hz) Picture Reorder Buffer unless `bitstream_restriction_flag == 1` AND
 *     zero reorder pictures are explicitly signaled in the active SPS.
 *  3. Even when 2-slot or 4-slot Long-Term Reference (LTR) frames are active (`refs >= 2`), B-frames
 *     remain disabled, so `max_num_reorder_frames` / `sps_max_num_reorder_pics[i]` MUST stay `0`
 *     while `max_dec_frame_buffering` reflects only the reference DPB footprint.
 */
#pragma once

#include <algorithm>
#include <cstdint>

namespace cbs::policy {

  /// ITU-T H.265 §7.4.3.2.1 maximum temporal sub-layers (`sps_max_sub_layers_minus1` in `0..6`).
  inline constexpr int kHevcMaxSubLayers = 7;

  /**
   * @brief Validates that an H.264 `H264RawSPS` enforces zero-reorder low-latency VUI restrictions.
   */
  template<typename H264SpsT>
  [[nodiscard]] constexpr bool validate_h264_zero_reorder_sps(const H264SpsT *sps) noexcept {
    if (sps == nullptr || !sps->vui_parameters_present_flag || !sps->vui.bitstream_restriction_flag) {
      return false;
    }
    const int max_allowed_dpb = (std::max)(1, static_cast<int>(sps->max_num_ref_frames));
    return sps->vui.max_num_reorder_frames == 0 &&
           static_cast<int>(sps->vui.max_dec_frame_buffering) <= max_allowed_dpb;
  }

  /**
   * @brief Validates that an HEVC `H265RawSPS` enforces `bitstream_restriction_flag == 1` and
   *        `sps_max_num_reorder_pics[i] == 0` across all active temporal sub-layers (`0..=max_sub`).
   */
  template<typename H265SpsT>
  [[nodiscard]] constexpr bool validate_hevc_zero_reorder_sps(const H265SpsT *sps) noexcept {
    if (sps == nullptr || !sps->vui_parameters_present_flag || !sps->vui.bitstream_restriction_flag) {
      return false;
    }
    const int max_sub = static_cast<int>(sps->sps_max_sub_layers_minus1);
    if (max_sub < 0 || max_sub >= kHevcMaxSubLayers) {
      return false;
    }
    for (int i = 0; i <= max_sub; ++i) {
      if (sps->sps_max_num_reorder_pics[i] != 0) {
        return false;
      }
    }
    return true;
  }

  /**
   * @brief Applies zero-reorder VUI restrictions to an `H264RawSPS`, preserving existing color VUI
   *        metadata when `avctx_has_explicit_color == false`.
   */
  template<typename H264SpsT>
  constexpr void enforce_h264_zero_reorder_vui(
    H264SpsT &sps,
    int configured_refs,
    bool avctx_has_explicit_color,
    bool avctx_full_range,
    uint8_t avctx_primaries,
    uint8_t avctx_trc,
    uint8_t avctx_matrix
  ) noexcept {
    const bool had_orig_vui = (sps.vui_parameters_present_flag != 0);
    const auto orig_vui = sps.vui;

    if (configured_refs > 0) {
      sps.max_num_ref_frames = configured_refs;
    }
    sps.vui_parameters_present_flag = 1;

    auto &vui = sps.vui;
    vui = {};
    vui.video_format = 5;
    vui.video_signal_type_present_flag = 1;
    vui.colour_description_present_flag = 1;

    if (!avctx_has_explicit_color && had_orig_vui && orig_vui.colour_description_present_flag) {
      vui.video_full_range_flag = orig_vui.video_full_range_flag;
      vui.colour_primaries = orig_vui.colour_primaries;
      vui.transfer_characteristics = orig_vui.transfer_characteristics;
      vui.matrix_coefficients = orig_vui.matrix_coefficients;
    } else {
      vui.video_full_range_flag = avctx_full_range ? 1 : 0;
      vui.colour_primaries = avctx_primaries;
      vui.transfer_characteristics = avctx_trc;
      vui.matrix_coefficients = avctx_matrix;
    }

    const uint8_t fixed_fps_flag = had_orig_vui ? static_cast<uint8_t>(orig_vui.fixed_frame_rate_flag != 0) : 0U;
    vui.low_delay_hrd_flag = static_cast<uint8_t>(1U - fixed_fps_flag);

    vui.bitstream_restriction_flag = 1;
    vui.motion_vectors_over_pic_boundaries_flag = 1;
    vui.max_bytes_per_pic_denom = 0;
    vui.max_bits_per_mb_denom = 0;
    vui.log2_max_mv_length_horizontal = 16;
    vui.log2_max_mv_length_vertical = 16;
    vui.max_num_reorder_frames = 0;
    vui.max_dec_frame_buffering = (std::max)(1, static_cast<int>(sps.max_num_ref_frames));
  }

  /**
   * @brief Applies zero-reorder SPS sub-layer & VUI restrictions to an `H265RawSPS`, forcing
   *        `sps_max_num_reorder_pics[i] = 0` and clamping `sps_max_dec_pic_buffering_minus1[i]`
   *        across `0..=sps_max_sub_layers_minus1` while preserving existing color/HDR VUI fields
   *        whenever `avctx` color metadata is unspecified.
   */
  template<typename H265SpsT, typename H265VpsT>
  constexpr void enforce_hevc_zero_reorder_sps_and_vui(
    H265SpsT &sps,
    H265VpsT &vps,
    int configured_refs,
    bool avctx_has_explicit_color,
    bool avctx_full_range,
    uint8_t avctx_primaries,
    uint8_t avctx_trc,
    uint8_t avctx_matrix
  ) noexcept {
    vps.profile_tier_level.general_profile_compatibility_flag[4] = 1;
    sps.profile_tier_level.general_profile_compatibility_flag[4] = 1;

    const int max_sub = std::clamp(static_cast<int>(sps.sps_max_sub_layers_minus1), 0, kHevcMaxSubLayers - 1);
    const uint8_t max_buf_minus1 = static_cast<uint8_t>((std::max)(1, configured_refs));
    for (int i = 0; i <= max_sub; ++i) {
      sps.sps_max_num_reorder_pics[i] = 0;
      sps.sps_max_dec_pic_buffering_minus1[i] =
        (std::min)(static_cast<uint8_t>(sps.sps_max_dec_pic_buffering_minus1[i]), max_buf_minus1);
    }

    const bool had_orig_vui = (sps.vui_parameters_present_flag != 0);
    const auto orig_vui = sps.vui;

    sps.vui_parameters_present_flag = 1;
    auto &vui = sps.vui;
    vui = {};

    if (had_orig_vui && orig_vui.aspect_ratio_info_present_flag) {
      vui.aspect_ratio_info_present_flag = orig_vui.aspect_ratio_info_present_flag;
      vui.aspect_ratio_idc = orig_vui.aspect_ratio_idc;
      vui.sar_width = orig_vui.sar_width;
      vui.sar_height = orig_vui.sar_height;
    }

    vui.video_format = had_orig_vui && orig_vui.video_signal_type_present_flag ? orig_vui.video_format : 5;
    vui.video_signal_type_present_flag = 1;
    vui.colour_description_present_flag = 1;

    if (!avctx_has_explicit_color && had_orig_vui && orig_vui.colour_description_present_flag) {
      vui.video_full_range_flag = orig_vui.video_full_range_flag;
      vui.colour_primaries = orig_vui.colour_primaries;
      vui.transfer_characteristics = orig_vui.transfer_characteristics;
      vui.matrix_coefficients = orig_vui.matrix_coefficients;
    } else {
      vui.video_full_range_flag = avctx_full_range ? 1 : 0;
      vui.colour_primaries = avctx_primaries;
      vui.transfer_characteristics = avctx_trc;
      vui.matrix_coefficients = avctx_matrix;
    }

    vui.vui_timing_info_present_flag = vps.vps_timing_info_present_flag;
    vui.vui_num_units_in_tick = vps.vps_num_units_in_tick;
    vui.vui_time_scale = vps.vps_time_scale;
    vui.vui_poc_proportional_to_timing_flag = vps.vps_poc_proportional_to_timing_flag;
    vui.vui_num_ticks_poc_diff_one_minus1 = vps.vps_num_ticks_poc_diff_one_minus1;
    vui.vui_hrd_parameters_present_flag = 0;

    vui.bitstream_restriction_flag = 1;
    vui.motion_vectors_over_pic_boundaries_flag = 1;
    vui.restricted_ref_pic_lists_flag = 1;
    vui.max_bytes_per_pic_denom = 0;
    vui.max_bits_per_min_cu_denom = 0;
    vui.log2_max_mv_length_horizontal = 15;
    vui.log2_max_mv_length_vertical = 15;
  }

}  // namespace cbs::policy
