import { tr } from '@/i18n';
import {
  DEFAULT_EASYTIER_LISTENER_PORT,
  DEFAULT_VSP_QUIC_PORT,
  EASYTIER_LISTENER_PORT_MAX,
  VSP_PORT_MIN,
  VSP_QUIC_PORT_MAX,
} from '@/generated/vspConstants';
import type { DesktopSettingCategory } from '@/features/host/vibepolloSettingsCatalog';

export function getVibepolloSystemAndIoCategories(): DesktopSettingCategory[] {
  return [
  {
    id: 'pacing',
    label: tr('capture.section'),
    groups: [
      {
        id: 'sec-pacing-capture',
        title: tr('capture.method'),
        subtitle: tr('capture.hint'),
        fields: [
          {
            key: 'capture',
            label: tr('capture.api'),
            description: tr('capture.apiHint'),
            kind: 'select',
            keywords: tr('capture.keywords'),
            options: [
              { value: 'auto', label: tr('encoder.auto') },
              { value: 'ddx', label: tr('capture.dda') },
              { value: 'wgc', label: tr('capture.wgc') },
              { value: 'kms', label: 'Linux KMS / X11' },
            ],
          },
          {
            key: 'wgc_direct_encoder_input',
            label: tr('capture.gpuDirect'),
            description: tr('capture.gpuDirectHint'),
            kind: 'boolean',
            keywords: tr('capture.gpuKeywords'),
          },
          {
            key: 'frame_limiter_enable',
            label: tr('capture.limit'),
            description: tr('capture.limitHint'),
            kind: 'boolean',
            keywords: tr('capture.limitKeywords'),
          },
        ],
      },
    ],
  },
  {
    id: 'audio',
    label: tr('audio.section'),
    groups: [
      {
        id: 'sec-audio-duplex',
        title: tr('audio.playback'),
        subtitle: tr('audio.hint'),
        fields: [
          {
            key: 'stream_audio',
            label: tr('audio.system'),
            description: tr('audio.systemHint'),
            kind: 'boolean',
            keywords: tr('audio.soundKeywords'),
          },
          {
            key: 'audio_format',
            label: tr('audio.codec'),
            description: tr('audio.codecHint'),
            kind: 'select',
            keywords: tr('audio.codecKeywords'),
            options: [
              { value: 'opus', label: tr('audio.opus') },
              { value: 'ac3', label: 'Dolby AC-3' },
              { value: 'eac3', label: 'Dolby E-AC-3' },
            ],
          },
          {
            key: 'vsp_duplex_mic_aec',
            label: tr('audio.microphone'),
            description: tr('audio.microphoneHint'),
            kind: 'boolean',
            keywords: tr('audio.micKeywords'),
          },
          {
            key: 'vsp_spatial_audio_objects',
            label: tr('audio.surround'),
            description: tr('audio.surroundHint'),
            kind: 'boolean',
            keywords: tr('audio.surroundKeywords'),
          },
        ],
      },
    ],
  },
  {
    id: 'input',
    label: tr('input.section'),
    groups: [
      {
        id: 'sec-input-all',
        title: tr('input.devices'),
        subtitle: tr('input.hint'),
        fields: [
          {
            key: 'keyboard_mouse_backend',
            label: tr('input.driver'),
            description: tr('input.driverHint'),
            kind: 'select',
            keywords: tr('input.keywords'),
            options: [
              { value: 'auto', label: tr('encoder.auto') },
              { value: 'sendinput', label: tr('input.system') },
              { value: 'vhf', label: tr('input.virtual') },
            ],
          },
          {
            key: 'controller',
            label: tr('input.gamepad'),
            description: tr('input.gamepadHint'),
            kind: 'boolean',
            keywords: tr('input.gamepadKeywords'),
          },
          {
            key: 'high_resolution_scrolling',
            label: tr('input.smooth'),
            description: tr('input.smoothHint'),
            kind: 'boolean',
            keywords: tr('input.scrollKeywords'),
          },
          {
            key: 'native_pen_touch',
            label: tr('input.touch'),
            description: tr('input.touchHint'),
            kind: 'boolean',
            keywords: tr('input.penKeywords'),
          },
        ],
      },
    ],
  },
  {
    id: 'network',
    label: tr('security.section'),
    groups: [
      {
        id: 'sec-net-vsp1',
        title: tr('security.permissions'),
        subtitle: tr('security.hint'),
        fields: [
          {
            key: 'vsp_quic_port',
            label: tr('security.port'),
            description: tr('security.portHint', VSP_PORT_MIN, VSP_QUIC_PORT_MAX, DEFAULT_VSP_QUIC_PORT),
            kind: 'number',
            min: VSP_PORT_MIN,
            max: VSP_QUIC_PORT_MAX,
            step: 1,
            keywords: tr('security.portKeywords'),
          },
          {
            key: 'vsp_external_wan_host',
            label: tr('security.wanHost'),
            description: tr('security.wanHostHint'),
            kind: 'text',
            monospace: true,
            keywords: tr('security.wanHostKeywords'),
          },
          {
            key: 'vsp_external_wan_port',
            label: tr('security.wanPort'),
            description: tr('security.wanPortHint', VSP_PORT_MIN, VSP_QUIC_PORT_MAX),
            kind: 'number',
            min: VSP_PORT_MIN,
            max: VSP_QUIC_PORT_MAX,
            step: 1,
            allowZero: true,
            keywords: tr('security.wanPortKeywords'),
          },
          {
            key: 'vsp_zero_tax_dynamic_fec',
            label: tr('security.adaptiveFec'),
            description: tr('security.adaptiveFecHint'),
            kind: 'boolean',
            keywords: tr('security.fecKeywords'),
          },
        ],
      },
      {
        id: 'sec-net-easytier',
        title: tr('mesh.title'),
        subtitle: tr('mesh.hint'),
        fields: [
          {
            key: 'easytier_enabled',
            label: tr('mesh.enable'),
            description: tr('mesh.enableHint'),
            kind: 'boolean',
            keywords: tr('mesh.keywords'),
          },
          {
            key: 'easytier_network_name',
            label: tr('mesh.name'),
            description: tr('mesh.nameHint'),
            kind: 'text',
            monospace: true,
            keywords: tr('mesh.nameKeywords'),
          },
          {
            key: 'easytier_listener_port',
            label: tr('mesh.port'),
            description: tr('security.portHint', VSP_PORT_MIN, EASYTIER_LISTENER_PORT_MAX, DEFAULT_EASYTIER_LISTENER_PORT),
            kind: 'number',
            min: VSP_PORT_MIN,
            max: EASYTIER_LISTENER_PORT_MAX,
            step: 1,
            keywords: 'easytier port 11010',
          },
          {
            key: 'easytier_peers',
            label: tr('mesh.servers'),
            description: tr('mesh.serversHint'),
            kind: 'text',
            monospace: true,
            keywords: tr('mesh.serverKeywords'),
          },
        ],
      },
    ],
  },
  {
    id: 'system',
    label: tr('logs.section'),
    groups: [
      {
        id: 'sec-sys-identity',
        title: tr('logs.general'),
        subtitle: tr('logs.hint'),
        fields: [
          {
            key: 'sunshine_name',
            label: tr('logs.hostName'),
            description: tr('logs.hostNameHint'),
            kind: 'text',
            keywords: tr('logs.nameKeywords'),
          },
          {
            key: 'vsp_wire_e2e_timestamps',
            label: tr('logs.stats'),
            description: tr('logs.statsHint'),
            kind: 'boolean',
            keywords: tr('logs.statsKeywords'),
          },
          {
            key: 'min_log_level',
            label: tr('logs.level'),
            description: tr('logs.levelHint'),
            kind: 'select',
            keywords: tr('logs.keywords'),
            options: [
              { value: '1', label: tr('logs.debug') },
              { value: '2', label: tr('logs.info') },
              { value: '3', label: tr('logs.warning') },
            ],
          },
        ],
      },
    ],
  },
  ];
}

export const VIBEPOLLO_SYSTEM_AND_IO_CATEGORIES = getVibepolloSystemAndIoCategories();
