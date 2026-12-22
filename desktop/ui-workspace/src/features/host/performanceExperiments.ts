import { tr } from '@/i18n';
export const performanceExperiments = [
  { key: 'vsp_perf_parallel_damage', bit: 1, name: tr('features.parallelDamage'),
    description: tr('features.parallelDamageHint') },
  { key: 'vsp_perf_frame_reuse', bit: 2, name: tr('features.frameReuse'),
    description: tr('features.frameReuseHint') },
  { key: 'vsp_perf_fused_color', bit: 4, name: tr('features.fusedColor'),
    description: tr('features.fusedColorHint') },
  { key: 'vsp_perf_multi_rect', bit: 8, name: tr('features.multiRegion'),
    description: tr('features.multiRegionHint') },
  { key: 'vsp_perf_codec_auto', bit: 16, name: tr('features.automaticCodec'),
    description: tr('features.automaticCodecHint') },
  { key: 'vsp_perf_move_rect', bit: 32, name: tr('features.moves'),
    description: tr('features.movesHint') },
  { key: 'vsp_perf_detail_refine', bit: 64, name: tr('features.refine'),
    description: tr('features.refineHint') },
  { key: 'vsp_perf_fixed_center', bit: 128, name: tr('features.fixedCenter'),
    description: tr('features.fixedCenterHint') },
] as const;
