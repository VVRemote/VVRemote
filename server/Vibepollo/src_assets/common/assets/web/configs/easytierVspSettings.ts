/**
 * Web UI Single Source of Truth (SSOT) schema and defaults for Route A+ EasyTier P2P Raw-Frame
 * Pipe and VSP/1 v1.2 single-port QUIC settings.
 *
 * Mirrors C++ SSOT `vibe::policy::*` (`src/vsp_network_policy.h`) and `config::easytier_vsp_t`
 * (`src/config_easytier.h`) 1:1.
 */
import type { SettingsField, SettingsGroup } from './settingsSchemaHelpers.ts';

export const VSP_PORT_MIN = 1024;
export const EASYTIER_LISTENER_PORT_MAX = 65534;
export const VSP_QUIC_PORT_MAX = 65535;
export const DEFAULT_EASYTIER_LISTENER_PORT = 11010;
export const DEFAULT_VSP_QUIC_PORT = 47999;
export const DEFAULT_EASYTIER_BOOTSTRAP_PEER = 'tcp://public.easytier.top:11010';
export const VSP_OBSERVABILITY_INTERVAL_MIN = 1;
export const VSP_OBSERVABILITY_INTERVAL_MAX = 120;
export const DEFAULT_VSP_OBSERVABILITY_INTERVAL = 1;
export const VSP_VDD_GRACE_MIN = 0;
export const VSP_VDD_GRACE_MAX = 3600;
export const DEFAULT_VSP_VDD_DISCONNECT_GRACE_SEC = 300;

const boolField = (key: string, extra: Partial<SettingsField> = {}): SettingsField => ({
  key,
  kind: 'boolean',
  ...extra,
});
const numField = (key: string, extra: Partial<SettingsField> = {}): SettingsField => ({
  key,
  kind: 'number',
  ...extra,
});
const txtField = (key: string, extra: Partial<SettingsField> = {}): SettingsField => ({
  key,
  kind: 'text',
  ...extra,
});

export const easytierP2pGroup: SettingsGroup = {
  id: 'network_easytier_p2p',
  fields: [
    boolField('easytier_enabled', { recommended: true }),
    txtField('easytier_network_name', {
      monospace: true,
      stacked: true,
      visibleWhen: { key: 'easytier_enabled', equals: true },
    }),
    txtField('easytier_network_secret', {
      monospace: true,
      stacked: true,
      visibleWhen: { key: 'easytier_enabled', equals: true },
    }),
    txtField('easytier_peers', {
      monospace: true,
      stacked: true,
      visibleWhen: { key: 'easytier_enabled', equals: true },
    }),
    numField('easytier_listener_port', {
      min: VSP_PORT_MIN,
      max: EASYTIER_LISTENER_PORT_MAX,
      step: 1,
      visibleWhen: { key: 'easytier_enabled', equals: true },
    }),
    boolField('easytier_need_p2p', {
      recommended: true,
      visibleWhen: { key: 'easytier_enabled', equals: true },
    }),
    boolField('easytier_enable_upnp', {
      recommended: true,
      visibleWhen: { key: 'easytier_enabled', equals: true },
    }),
    boolField('easytier_sym_hole_punching', {
      recommended: true,
      visibleWhen: { key: 'easytier_enabled', equals: true },
    }),
    boolField('easytier_p2p_only', {
      visibleWhen: { key: 'easytier_enabled', equals: true },
    }),
    boolField('easytier_enable_ipv6', {
      recommended: true,
      visibleWhen: { key: 'easytier_enabled', equals: true },
    }),
    boolField('easytier_latency_first', {
      recommended: true,
      visibleWhen: { key: 'easytier_enabled', equals: true },
    }),
  ],
};

export const vspProtocolGroup: SettingsGroup = {
  id: 'network_vsp1_protocol',
  fields: [
    boolField('vsp_quic_enabled', { recommended: true }),
    numField('vsp_quic_port', {
      min: VSP_PORT_MIN,
      max: VSP_QUIC_PORT_MAX,
      step: 1,
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    }),
    {
      key: 'vsp_authorized_keys',
      kind: 'textarea',
      monospace: true,
      stacked: true,
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    },
    boolField('vsp_zero_tax_dynamic_fec', {
      recommended: true,
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    }),
    boolField('vsp_ltr_frame_repair', {
      recommended: true,
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    }),
    boolField('vsp_dynamic_hdr_sideband', {
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    }),
    boolField('vsp_npu_mv_assist', {
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    }),
    boolField('vsp_duplex_mic_aec', {
      recommended: true,
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    }),
    boolField('vsp_spatial_audio_objects', {
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    }),
    boolField('vsp_allow_winlogon_secure_desktop', {
      platform: 'windows',
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    }),
    boolField('vsp_privacy_curtain_enabled', {
      platform: 'windows',
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    }),
    numField('vsp_vdd_disconnect_grace_sec', {
      min: VSP_VDD_GRACE_MIN,
      max: VSP_VDD_GRACE_MAX,
      step: 1,
      platform: 'windows',
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    }),
    boolField('vsp_wire_e2e_timestamps', {
      visibleWhen: { key: 'vsp_quic_enabled', equals: true },
    }),
    numField('vsp_observability_interval', {
      min: VSP_OBSERVABILITY_INTERVAL_MIN,
      max: VSP_OBSERVABILITY_INTERVAL_MAX,
      step: 1,
      visibleWhen: [
        { key: 'vsp_quic_enabled', equals: true },
        { key: 'vsp_wire_e2e_timestamps', equals: true },
      ],
    }),
  ],
};

export const easytierVspDefaults: Record<string, unknown> = {
  easytier_enabled: false,
  easytier_network_name: '',
  easytier_network_secret: '',
  easytier_peers: DEFAULT_EASYTIER_BOOTSTRAP_PEER,
  easytier_listener_port: DEFAULT_EASYTIER_LISTENER_PORT,
  easytier_need_p2p: true,
  easytier_p2p_only: false,
  easytier_sym_hole_punching: true,
  easytier_enable_upnp: true,
  easytier_enable_ipv6: true,
  easytier_latency_first: true,
  vsp_quic_enabled: true,
  vsp_quic_port: DEFAULT_VSP_QUIC_PORT,
  vsp_authorized_keys: '',
  vsp_zero_tax_dynamic_fec: true,
  vsp_ltr_frame_repair: true,
  vsp_dynamic_hdr_sideband: true,
  vsp_npu_mv_assist: false,
  vsp_duplex_mic_aec: true,
  vsp_spatial_audio_objects: true,
  vsp_allow_winlogon_secure_desktop: false,
  vsp_privacy_curtain_enabled: false,
  vsp_vdd_disconnect_grace_sec: DEFAULT_VSP_VDD_DISCONNECT_GRACE_SEC,
  vsp_wire_e2e_timestamps: false,
  vsp_observability_interval: DEFAULT_VSP_OBSERVABILITY_INTERVAL,
};
