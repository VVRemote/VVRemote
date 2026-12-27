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
            key: 'virtual_display_mode',
            label: tr('display.virtualMode'),
            description: tr('display.virtualModeHint'),
            kind: 'select',
            keywords: tr('display.virtualKeywords'),
            options: [
              { value: 'disabled', label: tr('display.existingOnly') },
              { value: 'shared', label: tr('display.shared') },
              { value: 'per_client', label: tr('display.perDevice') },
            ],
          },
          {
            key: 'virtual_display_layout',
            label: tr('display.layout'),
            description: tr('display.layoutHint'),
            kind: 'select',
            keywords: tr('display.layoutKeywords'),
            options: [
              { value: 'exclusive', label: tr('display.exclusive') },
              { value: 'extended', label: tr('display.extend') },
              { value: 'extended_primary', label: tr('display.extendPrimary') },
            ],
          },
          {
            key: 'dd_use_sunshine_virtual_display_driver',
            label: tr('display.driver'),
            description: tr('display.driverHint'),
            kind: 'boolean',
            keywords: 'sudovda driver windows virtual display',
          },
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
      {
        id: 'sec-display-hdr',
        title: tr('display.match'),
        subtitle: tr('display.matchHint'),
        fields: [
          {
            key: 'dd_resolution_option',
            label: tr('display.resolution'),
            description: tr('display.resolutionHint'),
            kind: 'select',
            keywords: tr('display.resolutionKeywords'),
            options: [
              { value: 'auto', label: tr('display.requestedResolution') },
              { value: 'disabled', label: tr('display.currentResolution') },
              { value: 'manual', label: tr('display.fixedResolution') },
            ],
          },
          {
            key: 'dd_refresh_rate_option',
            label: tr('display.refreshRate'),
            description: tr('display.refreshHint'),
            kind: 'select',
            keywords: tr('display.refreshKeywords'),
            options: [
              { value: 'auto', label: tr('display.matchRate') },
              { value: 'prefer_highest', label: tr('display.peakRate') },
              { value: 'disabled', label: tr('display.currentRate') },
            ],
          },
          {
            key: 'dd_hdr_option',
            label: tr('display.hdr'),
            description: tr('display.hdrHint'),
            kind: 'select',
            keywords: 'hdr hdr10 10bit',
            options: [
              { value: 'auto', label: tr('display.hdrFollow') },
              { value: 'disabled', label: tr('display.hdrKeep') },
            ],
          },
          {
            key: 'dd_config_revert_on_disconnect',
            label: tr('display.restore'),
            description: tr('display.restoreHint'),
            kind: 'boolean',
            keywords: tr('display.restoreKeywords'),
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
              { value: 'vk', label: 'Vulkan Video' },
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
            max: 300000,
            step: 1000,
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
            keywords: 'nvenc nvidia preset p1 p3 p5 p7',
            options: [
              { value: '1', label: tr('encoder.p1') },
              { value: '3', label: tr('encoder.p3') },
              { value: '5', label: tr('encoder.p5') },
              { value: '7', label: tr('encoder.p7') },
            ],
          },
          {
            key: 'nvenc_realtime_hags',
            label: tr('encoder.highPriority'),
            description: tr('encoder.highPriorityHint'),
            kind: 'select',
            keywords: tr('encoder.priorityKeywords'),
            options: [
              { value: 'enabled', label: tr('encoder.enabled') },
              { value: 'disabled', label: tr('connection.close') },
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
          {
            key: 'vt_realtime',
            label: tr('encoder.videotoolbox'),
            description: tr('encoder.videotoolboxHint'),
            kind: 'select',
            keywords: 'apple macos videotoolbox',
            options: [
              { value: 'enabled', label: tr('encoder.enabled') },
              { value: 'disabled', label: tr('connection.close') },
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
