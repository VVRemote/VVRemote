import { tr } from '@/i18n';
export const performanceExperiments = [
  {
    key: 'vsp_perf_parallel_damage',
    bit: 1,
    get name() {
      return tr('features.parallelDamage');
    },
    get description() {
      return tr('features.parallelDamageHint');
    },
  },
  {
    key: 'vsp_perf_frame_reuse',
    bit: 2,
    get name() {
      return tr('features.frameReuse');
    },
    get description() {
      return tr('features.frameReuseHint');
    },
  },
  {
    key: 'vsp_perf_fused_color',
    bit: 4,
    get name() {
      return tr('features.fusedColor');
    },
    get description() {
      return tr('features.fusedColorHint');
    },
  },
  {
    key: 'vsp_perf_multi_rect',
    bit: 8,
    get name() {
      return tr('features.multiRegion');
    },
    get description() {
      return tr('features.multiRegionHint');
    },
  },
  {
    key: 'vsp_perf_move_rect',
    bit: 32,
    get name() {
      return tr('features.moves');
    },
    get description() {
      return tr('features.movesHint');
    },
  },
  {
    key: 'vsp_perf_detail_refine',
    bit: 64,
    get name() {
      return tr('features.refine');
    },
    get description() {
      return tr('features.refineHint');
    },
  },
  {
    key: 'vsp_perf_fixed_center',
    bit: 128,
    get name() {
      return tr('features.fixedCenter');
    },
    get description() {
      return tr('features.fixedCenterHint');
    },
  },
] as const;
