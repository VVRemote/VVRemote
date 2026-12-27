import { tr } from '@/i18n';
import {
  DEFAULT_VDD_DISCONNECT_GRACE_SEC,
  VDD_GRACE_MAX_SEC,
} from '@/generated/vspConstants';
import { getVibepolloSystemAndIoCategories } from '@/features/host/vibepolloSystemCategories';

export type SettingControlKind = 'boolean' | 'number' | 'text' | 'select';

export interface DesktopSettingField {
  key: string;
  label: string;
  description: string;
  kind: SettingControlKind;
  keywords: string;
  min?: number;
  max?: number;
  step?: number;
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

export function getVibepolloDesktopSettingsCatalog(): DesktopSettingCategory[] {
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
              { value: 'vt', label: 'Apple VideoToolbox' },
              { value: 'vaapi', label: 'Linux VAAPI' },
              { value: 'sw', label: tr('encoder.software') },
            ],
          },
          {
            key: 'av1_mode',
            label: tr('encoder.av1'),
            description: tr('encoder.av1Hint'),
            kind: 'select',
            keywords: 'av1 10bit hdr codec',
            options: [
              { value: '0', label: tr('stream.automatic') },
              { value: '1', label: tr('encoder.disabled') },
              { value: '2', label: tr('encoder.sdr') },
              { value: '3', label: tr('encoder.hdr') },
            ],
          },
          {
            key: 'hevc_mode',
            label: tr('encoder.hevc'),
            description: tr('encoder.hevcHint'),
            kind: 'select',
            keywords: 'hevc h265 10bit hdr',
            options: [
              { value: '0', label: tr('stream.automatic') },
              { value: '1', label: tr('encoder.disabled') },
              { value: '2', label: tr('encoder.sdr') },
              { value: '3', label: tr('encoder.hdr') },
            ],
          },
          {
            key: 'max_bitrate',
            label: tr('encoder.maxBitrate'),
            description: tr('encoder.maxBitrateHint'),
            kind: 'number',
            min: 1500,
            max: 250000,
            step: 1000,
            keywords: tr('encoder.bitrateKeywords'),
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
            keywords: 'nvenc nvidia preset p1 p3 p5 p7',
            options: [
              { value: '1', label: tr('encoder.p1') },
              { value: '3', label: tr('encoder.p3') },
              { value: '5', label: tr('encoder.p5') },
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
              { value: 'faster', label: tr('encoder.fast') },
              { value: 'medium', label: tr('encoder.standard') },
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

export const VIBEPOLLO_DESKTOP_SETTINGS_CATALOG = getVibepolloDesktopSettingsCatalog();
