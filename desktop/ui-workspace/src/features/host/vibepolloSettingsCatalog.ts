import { tr } from '@/i18n';
import {
  DEFAULT_VDD_DISCONNECT_GRACE_SEC,
  VDD_GRACE_MAX_SEC,
} from '@/generated/vspConstants';
import { getVibepolloSystemAndIoCategories } from '@/features/host/vibepolloSystemCategories';

export type SettingControlKind = 'boolean' | 'number' | 'text' | 'select';

export interface HostCapturableWindow {
  hwnd: number;
  hwnd_hex: string;
  title: string;
  class_name: string;
  process_name: string;
  pid: number;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface HostWindowListResponse {
  ok: boolean;
  windows: HostCapturableWindow[];
}

export interface DesktopSettingField {
  key: string;
  label: string;
  description: string;
  kind: SettingControlKind;
  keywords: string;
  min?: number;
  max?: number;
  step?: number;
  allowZero?: boolean;
  monospace?: boolean;
  highRisk?: boolean;
  disabled?: boolean;
  requiresAutoGpu?: boolean;
  options?: Array<{ value: string; label: string; disabled?: boolean; encoders?: string[]; codecMask?: number }>;
}

export interface DesktopSettingGroup {
  id: string;
  title: string;
  subtitle: string;
  fields: DesktopSettingField[];
}

export interface DesktopSettingCategory {
  id: 'display' | 'video' | 'pacing' | 'audio' | 'input' | 'network' | 'system';
  label: string;
  groups: DesktopSettingGroup[];
}

function desktopFields(): DesktopSettingCategory[] {
  return [
  {
    id: 'display',
    label: tr('display.section'),
    groups: [
      {
        id: 'sec-display-vdd',
        title: tr('host.virtualDisplay'),
        subtitle: tr('display.headlessHint'),
        fields: [
          {
            key: 'vsp_vdd_disconnect_grace_sec',
            label: tr('display.retention'),
            description: tr('display.retentionHint', DEFAULT_VDD_DISCONNECT_GRACE_SEC),
            kind: 'number',
            min: 0,
            max: VDD_GRACE_MAX_SEC,
            step: 10,
            keywords: tr('display.retentionKeywords'),
          },
        ],
      },
      {
        id: 'sec-display-window',
        title: tr('display.windowCapture'),
        subtitle: tr('display.windowCaptureHint'),
        fields: [
          {
            key: 'capture_target_mode',
            label: tr('display.windowMode'),
            description: tr('display.windowModeHint'),
            kind: 'select',
            keywords: tr('display.windowModeKeywords'),
            options: [
              { value: 'monitor', label: tr('display.windowModeMonitor') },
              { value: 'window', label: tr('display.windowModeWindow') },
            ],
          },
          {
            key: 'capture_window_hwnd',
            label: tr('display.windowHandle'),
            description: tr('display.windowHandleHint'),
            kind: 'number',
            min: 0,
            keywords: tr('display.windowHandleKeywords'),
          },
          {
            key: 'capture_window_title',
            label: tr('display.windowTitle'),
            description: tr('display.windowTitleHint'),
            kind: 'text',
            keywords: tr('display.windowTitleKeywords'),
          },
        ],
      },
    ],
  },
  {
    id: 'video',
    label: tr('encoder.section'),
    groups: [
      {
        id: 'sec-video-core',
        title: tr('encoder.codecs'),
        subtitle: tr('encoder.hint'),
        fields: [
          {
            key: 'render_gpu',
            label: tr('encoder.renderGpu'),
            description: tr('encoder.renderGpuHint'),
            kind: 'select',
            keywords: tr('encoder.renderGpuKeywords'),
          },
          {
            key: 'encoder',
            label: tr('encoder.hardware'),
            description: tr('encoder.hardwareHint'),
            kind: 'select',
            keywords: tr('encoder.keywords'),
            options: [
              { value: 'auto', label: tr('encoder.auto') },
              { value: 'nvenc', label: 'NVIDIA NVENC' },
              { value: 'qsv', label: 'Intel QuickSync (QSV)' },
              { value: 'amd', label: 'AMD AMF' },
              { value: 'vaapi', label: 'Linux VAAPI' },
              { value: 'sw', label: tr('encoder.software') },
            ],
          },
          {
            key: 'av1_mode',
            label: tr('encoder.av1'),
            description: tr('encoder.av1Hint'),
            kind: 'select',
            keywords: 'av1 codec',
            options: [
              { value: '0', label: tr('stream.automatic') },
              { value: '1', label: tr('encoder.disabled') },
            ],
          },
          {
            key: 'hevc_mode',
            label: tr('encoder.hevc'),
            description: tr('encoder.hevcHint'),
            kind: 'select',
            keywords: 'hevc h265',
            options: [
              { value: '0', label: tr('stream.automatic') },
              { value: '1', label: tr('encoder.disabled') },
            ],
          },
          {
            key: 'max_bitrate',
            label: tr('encoder.maxBitrate'),
            description: tr('encoder.maxBitrateHint'),
            kind: 'number',
            min: 1500,
            max: 250000,
            step: 1,
            keywords: tr('encoder.bitrateKeywords'),
          },
          {
            key: 'fec_percentage',
            label: tr('encoder.redundancy'),
            description: tr('encoder.redundancyHint'),
            kind: 'number',
            min: 1,
            max: 35,
            step: 1,
            keywords: tr('encoder.fecKeywords'),
          },
        ],
      },
      {
        id: 'sec-video-vendors',
        title: tr('encoder.tuning'),
        subtitle: tr('encoder.tuningHint'),
        fields: [
          {
            key: 'nvenc_preset',
            label: tr('encoder.nvencPreset'),
            description: tr('encoder.nvencHint'),
            kind: 'select',
            keywords: 'nvenc nvidia preset p1 p2 p3 p4 p5 p6 p7',
            options: [
              { value: '1', label: tr('encoder.p1') },
              { value: '2', label: 'P2' },
              { value: '3', label: tr('encoder.p3') },
              { value: '4', label: 'P4' },
              { value: '5', label: tr('encoder.p5') },
              { value: '6', label: 'P6' },
              { value: '7', label: tr('encoder.p7') },
            ],
          },
          {
            key: 'qsv_preset',
            label: tr('encoder.qsv'),
            description: tr('encoder.qsvHint'),
            kind: 'select',
            keywords: 'intel qsv arc quicksync',
            options: [
              { value: 'veryfast', label: tr('encoder.fastest') },
              { value: 'faster', label: tr('encoder.faster') },
              { value: 'fast', label: tr('encoder.fast') },
              { value: 'medium', label: tr('encoder.standard') },
              { value: 'slow', label: tr('encoder.slow') },
              { value: 'slower', label: tr('encoder.slower') },
              { value: 'veryslow', label: tr('encoder.slowest') },
            ],
          },
          {
            key: 'amd_quality',
            label: tr('encoder.amf'),
            description: tr('encoder.amfHint'),
            kind: 'select',
            keywords: 'amd amf rdna quality',
            options: [
              { value: 'speed', label: tr('encoder.speed') },
              { value: 'balanced', label: tr('encoder.balanced') },
              { value: 'quality', label: tr('encoder.quality') },
            ],
          },
        ],
      },
    ],
  },
  ...getVibepolloSystemAndIoCategories(),
  ];
}

// A pre-capability daemon cannot apply vendor or input settings. Present
// only its existing controls until a live daemon reports its settings list.
const legacyKeys = [
  'max_bitrate', 'stream_audio', 'vsp_quic_port', 'vsp_zero_tax_dynamic_fec',
  'easytier_enabled', 'easytier_network_name', 'easytier_listener_port', 'easytier_peers', 'sunshine_name',
];

function strings(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((s): s is string => typeof s === 'string') : [];
}

const windowsHardware = new Set(['nvenc', 'qsv', 'amd']);

function gpuOptions(devices: unknown, selected: unknown, vendors: string[]) {
  const cards = new Map<string, { name: string; encoders: string[]; codecMask: number }>();
  if (Array.isArray(devices)) {
    for (const card of devices) {
      if (typeof card?.id !== 'string' || !card.id.trim() || card.id === 'auto' ||
          typeof card.name !== 'string' || !card.name.trim()) continue;
      const encoders = strings(card.encoders).filter(v => windowsHardware.has(v));
      const mask = card.codec_mask;
      const codecMask = Number.isInteger(mask) && mask > 0 && mask <= 0xffffffff ? mask & 7 : 0;
      const slot = typeof card.slot === 'string' ? card.slot.trim() : '';
      const name = slot ? `${card.name.trim()} · ${slot}` : card.name.trim();
      cards.set(card.id, { name, encoders, codecMask });
    }
  }
  const options: NonNullable<DesktopSettingField['options']> = [
    { value: 'auto', label: tr('encoder.auto'), encoders: vendors },
  ];
  if (typeof selected === 'string' && selected && selected !== 'auto' && !cards.has(selected)) {
    options.push({value: selected, label: tr('encoder.renderGpuUnavailable'), disabled: true});
  }
  const totals = new Map<string, number>();
  const indices = new Map<string, number>();
  for (const { name } of cards.values()) totals.set(name, (totals.get(name) ?? 0) + 1);
  for (const [value, { name, encoders, codecMask }] of cards) {
    const index = (indices.get(name) ?? 0) + 1;
    indices.set(name, index);
    const title = totals.get(name) === 1 ? name : `${name} · ${index}`;
    const formats = ['H.264', 'HEVC', 'AV1'].filter((_, i) => codecMask & (1 << i));
    const disabled = !encoders.length || !codecMask;
    const label = disabled ? tr('encoder.optionUnavailable', title) : `${title} · ${formats.join(' / ')}`;
    options.push({ value, label, disabled, encoders, codecMask });
  }
  return options;
}

export function getVibepolloDesktopSettingsCatalog(
  config: Record<string, unknown> = {},
  platform?: string,
): DesktopSettingCategory[] {
  const support = config.vv_host_settings as Record<string, unknown> | undefined;
  const legacyWindowsKeys = [
    'capture',
    'capture_target_mode',
    'capture_window_hwnd',
    'capture_window_title',
    'wgc_direct_encoder_input',
    'vsp_vdd_disconnect_grace_sec',
  ];
  const fallback = !platform || platform === 'windows' ? [...legacyKeys, ...legacyWindowsKeys] : legacyKeys;
  const allowed = new Set(Array.isArray(support?.keys) ? strings(support.keys) : fallback);
  const vendors = strings(support?.encoders);
  const windows = platform === 'windows' || (!platform && allowed.has('render_gpu'));
  const gpus = windows && allowed.has('render_gpu') ? gpuOptions(support?.gpus, config.render_gpu, vendors) : [];
  const selectedGpu = gpus.find(gpu => gpu.value === config.render_gpu && !gpu.disabled);
  const encoders = selectedGpu?.encoders ?? vendors;
  const outputs = strings(support?.outputs);
  const selected = String(config.output_name ?? '');
  return desktopFields().map(category => ({
    ...category,
    groups: category.groups.map(group => ({
      ...group,
      fields: group.fields.filter(field => allowed.has(field.key)).map(field => {
        if (field.key === 'encoder') {
          if (!windows) {
            return {...field, options: field.options?.filter(opt => opt.value === 'auto' || vendors.includes(opt.value))};
          }
          const options = field.options?.filter(opt => opt.value !== 'vaapi').map(opt =>
            opt.value === 'auto' || encoders.includes(opt.value) ? opt :
              { ...opt, disabled: true, label: tr('encoder.optionUnavailable', opt.label) });
          const requiresAutoGpu = !!config.render_gpu && !selectedGpu && allowed.has('render_gpu');
          return { ...field, options, requiresAutoGpu, description: tr(requiresAutoGpu ? 'encoder.fallbackHint' : 'encoder.windowsHint') };
        }
        if (field.key === 'render_gpu') return { ...field, options: gpus };
        const format = field.key === 'av1_mode' ? 4 : field.key === 'hevc_mode' ? 2 : 0;
        if (format && selectedGpu?.codecMask && !(selectedGpu.codecMask & format)) {
          return { ...field, disabled: true, description: tr('encoder.formatUnavailable') };
        }
        if (field.key === 'output_name') {
          const options = [{value: '', label: tr('capture.primary')}];
          if (selected && !outputs.includes(selected)) {
            options.push({value: selected, label: tr('capture.outputUnavailable', selected)});
          }
          return {...field, options: [...options, ...outputs.map(value => ({value, label: value}))]};
        }
        if (field.key === 'controller' && platform === 'linux') {
          return {...field, description: tr('input.gamepadLinuxHint')};
        }
        return field;
      }),
    })).filter(group => group.fields.length),
  })).filter(category => category.groups.length);
}
