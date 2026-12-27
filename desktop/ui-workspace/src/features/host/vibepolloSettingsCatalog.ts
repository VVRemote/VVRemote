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
  options?: Array<{ value: string; label: string }>;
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
  const outputs = strings(support?.outputs);
  const selected = String(config.output_name ?? '');
  return desktopFields().map(category => ({
    ...category,
    groups: category.groups.map(group => ({
      ...group,
      fields: group.fields.filter(field => allowed.has(field.key)).map(field => {
        if (field.key === 'encoder') {
          return {...field, options: field.options?.filter(opt => opt.value === 'auto' || vendors.includes(opt.value))};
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
