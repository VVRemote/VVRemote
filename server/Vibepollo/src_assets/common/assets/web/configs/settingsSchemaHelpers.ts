import { extendedDefaults } from './extendedSettings.ts';
import { easytierVspDefaults } from './easytierVspSettings.ts';

export type SettingsFieldKind =
  | 'boolean'
  | 'number'
  | 'select'
  | 'duration'
  | 'text'
  | 'integration-path'
  | 'textarea'
  | 'mode-remapping'
  | 'display-recovery'
  | 'command-preparations'
  | 'server-commands';

export interface SettingsOption {
  labelKey: string;
  value: string;
}

export interface SettingsVisibility {
  key: string;
  equals?: string | boolean;
  notEquals?: string | boolean;
}

export interface SettingsField {
  key: string;
  kind: SettingsFieldKind;
  labelKey?: string;
  descriptionKey?: string;
  warningKey?: string;
  options?: SettingsOption[];
  min?: number;
  max?: number;
  step?: number;
  placeholderKey?: string;
  monospace?: boolean;
  restartRequired?: boolean;
  stacked?: boolean;
  recommended?: boolean;
  simple?: boolean;
  platform?: 'windows' | 'linux' | 'macos' | Array<'windows' | 'linux' | 'macos'>;
  visibleWhen?: SettingsVisibility | SettingsVisibility[];
  source?: 'gpu';
  encoderFamily?: 'nvidia' | 'intel' | 'amd' | 'vaapi' | 'vulkan' | 'videotoolbox' | 'software';
  integration?: 'rtss' | 'lossless';
}

// Keep this list aligned with config::is_allowed_override_key(). The global
// settings schema also contains network, filesystem, identity, and updater
// fields that must never be offered as per-client runtime overrides.
export const clientOverrideableKeys = new Set([
  'controller',
  'gamepad',
  'ds4_back_as_touchpad_click',
  'motion_as_ds4',
  'touchpad_as_ds4',
  'back_button_timeout',
  'guide_button_key',
  'guide_button_controller',
  'keyboard',
  'key_repeat_delay',
  'key_repeat_frequency',
  'always_send_scancodes',
  'key_rightalt_to_key_win',
  'mouse',
  'high_resolution_scrolling',
  'native_pen_touch',
  'keybindings',
  'ds5_inputtino_randomize_mac',
  'proton_dualsense_compatibility',
  'dualsense_haptics_gain',
  'audio_sink',
  'audio_sink_capture_only',
  'virtual_sink',
  'stream_audio',
  'adapter_name',
  'adapter_pnp_id',
  'dd_configuration_option',
  'dd_resolution_option',
  'dd_manual_resolution',
  'dd_refresh_rate_option',
  'dd_manual_refresh_rate',
  'dd_hdr_option',
  'dd_hdr_request_override',
  'dd_config_revert_delay',
  'dd_config_revert_on_disconnect',
  'dd_paused_virtual_display_timeout_secs',
  'dd_always_restore_from_golden',
  'dd_display_helper_engine',
  'dd_snapshot_exclude_devices',
  'dd_snapshot_restore_hotkey',
  'dd_snapshot_restore_hotkey_modifiers',
  'dd_use_sunshine_virtual_display_driver',
  'dd_activate_virtual_display',
  'dd_virtual_display_scale',
  'dd_virtual_display_permanent_count',
  'virtual_display_outputs',
  'dd_mode_remapping',
  'dd_wa_dummy_plug_hdr10',
  'max_bitrate',
  'minimum_fps_target',
  'fec_percentage',
  'video_max_batch_size_kb',
  'pyrowave_critical_fec_percentage',
  'qp',
  'min_threads',
  'hevc_mode',
  'av1_mode',
  'capture',
  'encoder',
  'frame_limiter_enable',
  'frame_limiter_provider',
  'frame_limiter_fps_limit',
  'frame_limiter_auto_virtual_framegen',
  'rtss_frame_limit_type',
  'frame_limiter_disable_vsync',
  'nvenc_preset',
  'nvenc_twopass',
  'nvenc_spatial_aq',
  'nvenc_split_encode',
  'nvenc_vbv_increase',
  'nvenc_realtime_hags',
  'nvenc_latency_over_power',
  'nvenc_opengl_vulkan_on_dxgi',
  'nvenc_h264_cavlc',
  'qsv_preset',
  'qsv_coder',
  'qsv_slow_hevc',
  'amd_usage',
  'amd_rc',
  'amd_qvbr_quality_level',
  'amd_enforce_hrd',
  'amd_quality',
  'amd_preanalysis',
  'amd_vbaq',
  'amd_coder',
  'amd_ltr_frames',
  'amd_input_queue_size',
  'amd_smart_access_video',
  'amd_lowlatency_mode',
  'amd_high_motion_quality_boost',
  'amd_av1_screen_content',
  'amd_av1_latency_mode',
  'vt_coder',
  'vt_software',
  'vt_realtime',
  'vaapi_strict_rc_buffer',
  'vk_tune',
  'vk_rc_mode',
  'rtx_hdr',
  'rtx_hdr_force_sdr',
  'rtx_hdr_sdr_brightness',
  'rtx_hdr_contrast',
  'rtx_hdr_saturation',
  'rtx_hdr_middle_gray',
  'rtx_hdr_peak_brightness',
  'sw_preset',
  'sw_tune',
]);

export interface SettingsGroup {
  id: string;
  fields: SettingsField[];
  collapsed?: boolean;
  platform?: SettingsField['platform'];
  link?: string;
  linkLabelKey?: string;
  visibleWhen?: SettingsVisibility;
}

export interface SettingsCategory {
  id: string;
  groups: SettingsGroup[];
}

const option = (value: string, labelKey: string): SettingsOption => ({ value, labelKey });
const boolean = (key: string, extra: Partial<SettingsField> = {}): SettingsField => ({
  key,
  kind: 'boolean',
  ...extra,
});
const number = (key: string, extra: Partial<SettingsField> = {}): SettingsField => ({
  key,
  kind: 'number',
  ...extra,
});
const text = (key: string, extra: Partial<SettingsField> = {}): SettingsField => ({
  key,
  kind: 'text',
  ...extra,
});
const select = (
  key: string,
  options: SettingsOption[],
  extra: Partial<SettingsField> = {},
): SettingsField => ({ key, kind: 'select', options, ...extra });
const duration = (
  key: string,
  options: SettingsOption[],
  extra: Partial<SettingsField> = {},
): SettingsField => ({ key, kind: 'duration', options, ...extra });
const modeRemapping = (extra: Partial<SettingsField> = {}): SettingsField => ({
  key: 'dd_mode_remapping',
  kind: 'mode-remapping',
  stacked: true,
  ...extra,
});
const displayRecovery = (): SettingsField => ({
  key: 'dd_snapshot_restore_hotkey',
  kind: 'display-recovery',
  platform: 'windows',
  stacked: true,
});

const virtualDisplayOptions = [
  option('disabled', 'ui.settings.options.virtual_display_mode.physical'),
  option('per_client', 'ui.settings.options.virtual_display_mode.per_client'),
  option('shared', 'ui.settings.options.virtual_display_mode.shared'),
];

const virtualLayoutOptions = [
  option('exclusive', 'ui.settings.options.virtual_display_layout.exclusive'),
  option('extended', 'ui.settings.options.virtual_display_layout.extended'),
  option('extended_primary', 'ui.settings.options.virtual_display_layout.extended_primary'),
  option('extended_isolated', 'ui.settings.options.virtual_display_layout.extended_isolated'),
  option(
    'extended_primary_isolated',
    'ui.settings.options.virtual_display_layout.extended_primary_isolated',
  ),
];

const virtualScaleOptions = [
  option('-1', 'ui.settings.options.virtual_scale.recommended'),
  option('0', 'ui.settings.options.virtual_scale.preserve'),
  ...[100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500].map((scale) =>
    option(String(scale), 'ui.settings.options.virtual_scale.percent'),
  ),
];

const captureOptions = [
  option('', '_common.auto'),
  option('wgc', 'ui.settings.options.capture.wgc'),
  option('wgcc', 'ui.settings.options.capture.wgcc'),
  option('ddx', 'ui.settings.options.capture.ddx'),
  option('kms', 'ui.settings.options.capture.kms'),
  option('kwin', 'ui.settings.options.capture.kwin'),
  option('gamescope', 'ui.settings.options.capture.gamescope'),
  option('portal', 'ui.settings.options.capture.portal'),
  option('wlr', 'ui.settings.options.capture.wlr'),
  option('x11', 'ui.settings.options.capture.x11'),
  option('nvfbc', 'ui.settings.options.capture.nvfbc'),
];

export function captureOptionsForPlatform(platform: string): SettingsOption[] {
  const normalized = platform.toLocaleLowerCase();
  const supportedValues = normalized.includes('windows')
    ? new Set(['', 'wgc', 'wgcc', 'ddx'])
    : normalized.includes('linux')
      ? new Set(['', 'kms', 'kwin', 'gamescope', 'portal', 'wlr', 'x11', 'nvfbc'])
      : new Set(['']);
  return captureOptions.filter((candidate) => supportedValues.has(candidate.value));
}

const gamepadOptions = [
  option('auto', '_common.auto'),
  option('x360', 'config.gamepad_x360'),
  option('xone', 'config.gamepad_xone'),
  option('ds4', 'config.gamepad_ds4'),
  option('ds5', 'config.gamepad_ds5'),
  option('switch', 'config.gamepad_switch'),
  option('vhf', 'config.gamepad_vhf'),
  option('vhf_xbox', 'config.gamepad_vhf_xbox'),
  option('vhf_xbox_one', 'config.gamepad_vhf_xbox_one'),
  option('vhf_ds4', 'config.gamepad_vhf_ds4'),
  option('vhf_ds5', 'config.gamepad_vhf_ds5'),
  option('usbip_ds5', 'config.gamepad_usbip_ds5'),
  option('vhf_switch', 'config.gamepad_vhf_switch'),
  option('vhf_steam', 'config.gamepad_vhf_steam'),
];

export function gamepadOptionsForPlatform(platform: string): SettingsOption[] {
  const normalized = platform.toLocaleLowerCase();
  const supportedValues = normalized.includes('windows')
    ? new Set([
        'auto',
        'x360',
        'ds4',
        'vhf',
        'vhf_xbox',
        'vhf_xbox_one',
        'vhf_ds4',
        'vhf_ds5',
        'usbip_ds5',
        'vhf_switch',
        'vhf_steam',
      ])
    : normalized.includes('linux')
      ? new Set(['auto', 'xone', 'ds4', 'ds5', 'switch'])
      : new Set(['auto']);
  return gamepadOptions.filter((candidate) => supportedValues.has(candidate.value));
}

const frameLimiterOptions = [
  option('auto', '_common.auto'),
  option('rtss', 'ui.settings.options.frame_limiter_provider.rtss'),
  option('nvidia-control-panel', 'ui.settings.options.frame_limiter_provider.nvidia'),
  option('proton', 'ui.settings.options.frame_limiter_provider.proton'),
  option('mangohud-proton', 'ui.settings.options.frame_limiter_provider.mangohudProton'),
  option('none', 'ui.settings.options.frame_limiter_provider.none'),
];

// Fastest to slowest virtual-screen refresh; VRR is Windows only.
const frameGenerationOptions = [
  option('vrr', 'ui.settings.options.frame_generation.vrr'),
  option('enabled', 'ui.settings.options.frame_generation.automatic'),
  option('legacy', 'ui.settings.options.frame_generation.compatibility'),
  option('disabled', 'ui.settings.options.frame_generation.off'),
];

export function frameGenerationOptionsForPlatform(platform: string): SettingsOption[] {
  if (!platform.toLocaleLowerCase().includes('linux')) return frameGenerationOptions;
  return [
    option('enabled', 'ui.settings.options.frame_generation.automatic_linux'),
    option('legacy', 'ui.settings.options.frame_generation.compatibility_linux'),
    option('disabled', 'ui.settings.options.frame_generation.off_linux'),
  ];
}

const integrationPath = (
  key: string,
  integration: SettingsField['integration'],
  extra: Partial<SettingsField> = {},
): SettingsField => ({
  key,
  kind: 'integration-path',
  integration,
  monospace: true,
  platform: 'windows',
  stacked: true,
  ...extra,
});


export const settingsDefaults: Record<string, unknown> = {
  ...extendedDefaults,
  ...easytierVspDefaults,
  gamepad: 'auto',
  virtual_display_mode: 'per_client',
  virtual_display_layout: 'exclusive',
  virtual_display_max_clients: 4,
  remote_monitor_mute_audio: false,
  remote_monitor_disconnect_on_stream_end: false,
  remote_monitor_disconnect_on_client_disconnect: false,
  remote_monitor_terminate_on_first_request: false,
  remote_monitor_confirm_app_replacement: true,
  dd_virtual_display_scale: 0,
  frame_limiter_enable: false,
  frame_limiter_provider: 'auto',
  frame_limiter_fps_limit: 0,
  mangohud_limiter_method: 'late',
  mangohud_preset: 'custom',
  mangohud_always_show_graph: false,
  frame_limiter_auto_virtual_framegen: 'enabled',
  frame_limiter_disable_vsync: false,
  rtss_allow_virtual_display_override: false,
  capture: '',
  stream_audio: true,
  controller: true,
  origin_web_ui_allowed: 'lan',
  upnp: false,
  output_name: '',
  adapter_name: '',
  adapter_pnp_id: '',
  dd_configuration_option: 'verify_only',
  dd_resolution_option: 'auto',
  dd_manual_resolution: '',
  dd_refresh_rate_option: 'auto',
  dd_manual_refresh_rate: '',
  dd_hdr_option: 'auto',
  dd_hdr_request_override: 'auto',
  dd_mode_remapping: {
    mixed: [],
    resolution_only: [],
    refresh_rate_only: [],
  },
  dd_use_sunshine_virtual_display_driver: true,
  dd_activate_virtual_display: false,
  dd_virtual_display_permanent_count: 0,
  virtual_display_outputs: '',
  dd_display_helper_engine: 'auto',
  vulkan_hdr_layer: true,
  dd_wa_dummy_plug_hdr10: false,
  wayland_hdr_compatibility: false,
  dd_remove_virtual_display_after_restore: false,
  dd_config_revert_on_disconnect: false,
  dd_config_revert_delay: 3000,
  dd_always_restore_from_golden: true,
  dd_paused_virtual_display_timeout_secs: 7200,
  end_stream_hotkey: '',
  end_stream_hotkey_modifiers: 'ctrl+alt+shift',
  dd_snapshot_restore_hotkey: '',
  dd_snapshot_restore_hotkey_modifiers: 'ctrl+alt+shift',
  keyboard: true,
  mouse: true,
  keyboard_mouse_backend: 'auto',
  proton_dualsense_compatibility: true,
  dualsense_haptics_gain: 1,
  motion_as_ds4: true,
  touchpad_as_ds4: true,
  ds4_back_as_touchpad_click: true,
  always_send_scancodes: true,
  high_resolution_scrolling: true,
  native_pen_touch: true,
  key_repeat_delay: 500,
  key_repeat_frequency: 24.9,
  install_steam_audio_drivers: true,
  audio_format: 'opus',
  high_quality_audio: false,
  audio_sink: '',
  audio_sink_capture_only: false,
  virtual_sink: '',
  encoder: '',
  enable_pairing: true,
  enable_discovery: true,
  hide_tray_controls: false,
  enable_input_only_mode: false,
  forward_rumble: true,
  keep_sink_default: true,
  auto_capture_sink: true,
  fallback_mode: '1920x1080x60',
  limit_framerate: true,
  envvar_compatibility_mode: false,
  legacy_ordering: false,
  ignore_encoder_probe_failure: false,
  nvenc_preset: 1,
  qsv_preset: 'medium',
  amd_quality: 'speed',
  wgc_pacing_smoothing: true,
  wgc_direct_encoder_input: true,
  hevc_mode: 0,
  av1_mode: 0,
  pyrowave: true,
  max_bitrate: 0,
  minimum_fps_target: 20,
  qp: 28,
  fec_percentage: 20,
  video_max_batch_size_kb: 64,
  pyrowave_critical_fec_percentage: 20,
  rtss_install_path: '',
  rtss_frame_limit_type: 'async',
  lossless_scaling_path: '',
  lossless_scaling_legacy_auto_detect: false,
  address_family: 'ipv4',
  port: 47989,
  bind_address: '',
  external_ip: '',
  ping_timeout: 10000,
  control_peer_timeout: 0,
  lan_encryption_mode: 0,
  wan_encryption_mode: 1,
  csrf_allowed_origins: '',
  system_tray: true,
  notify_pre_releases: true,
  min_log_level: 2,
  global_prep_cmd: [],
  session_history_enabled: true,
  session_history_ttl_days: 0,
  session_history_db_size_limit_mb: 0,
  hardware_metrics: false,
  hardware_metrics_interval: 1000,
  realtime_stats_enabled: true,
  realtime_stats_poll_interval_ms: 2000,
};


export function matchesPlatform(
  field: { platform?: SettingsField['platform'] },
  platform: string,
): boolean {
  if (!field.platform) return true;
  const normalized = platform.toLowerCase().replace('darwin', 'macos');
  const supported = Array.isArray(field.platform) ? field.platform : [field.platform];
  return supported.some((value) => normalized.includes(value === 'macos' ? 'mac' : value));
}

export function encoderFamilyFor(encoder: string): SettingsField['encoderFamily'] | undefined {
  if (encoder.startsWith('nvenc')) return 'nvidia';
  if (encoder.startsWith('amdvce')) return 'amd';
  if (encoder === 'quicksync') return 'intel';
  if (['vaapi', 'vulkan', 'videotoolbox', 'software'].includes(encoder))
    return encoder as SettingsField['encoderFamily'];
  return undefined;
}

export function encoderOptionsForPlatform(platform: string): SettingsOption[] {
  const p = platform.toLowerCase();
  const encoders = p.includes('windows')
    ? ['nvenc', 'quicksync', 'amdvce_ffmpeg', 'amdvce_experimental', 'mediafoundation', 'software']
    : p.includes('linux')
      ? ['nvenc', 'nvenc_legacy', 'vulkan', 'vaapi', 'software']
      : p.includes('mac')
        ? ['videotoolbox', 'software']
        : [];
  return [
    option('', 'ui.settings.options.encoder.auto'),
    ...encoders.map((value) => option(value, `ui.settings.options.encoder.${value}`)),
  ];
}

export function optionsForPlatform(field: SettingsField, platform: string): SettingsOption[] {
  if (field.key === 'encoder') return encoderOptionsForPlatform(platform);
  if (field.key === 'capture') return captureOptionsForPlatform(platform);
  if (field.key === 'gamepad') return gamepadOptionsForPlatform(platform);
  if (field.key === 'frame_limiter_auto_virtual_framegen')
    return frameGenerationOptionsForPlatform(platform);
  if (field.key === 'virtual_display_mode' && platform.toLowerCase().includes('linux'))
    return [
      option('per_client', 'ui.settings.linux.per_client'),
      option('shared', 'ui.settings.linux.shared'),
      option('disabled', 'ui.settings.options.virtual_display_mode.physical'),
    ];
  if (field.key === 'frame_limiter_provider' && platform.toLowerCase().includes('linux'))
    return [
      option('auto', 'ui.settings.options.frame_limiter_provider.autoLinux'),
      ...['mangohud', 'proton', 'mangohud-proton', 'none'].map((value) =>
        option(
          value,
          `ui.settings.options.frame_limiter_provider.${value === 'mangohud-proton' ? 'mangohudProton' : value}`,
        ),
      ),
    ];
  if (field.key === 'frame_limiter_provider' && platform.toLowerCase().includes('windows'))
    return (field.options ?? []).filter(
      (choice) => !['proton', 'mangohud-proton'].includes(choice.value),
    );
  return field.options ?? [];
}


export function fieldForPlatform(field: SettingsField, platform: string): SettingsField {
  return field.source === 'gpu' && !platform.toLowerCase().includes('windows')
    ? { ...field, kind: 'text', source: undefined, monospace: true }
    : field;
}

export { option, boolean, number, text, select, duration, modeRemapping, displayRecovery, integrationPath };
export { virtualDisplayOptions, virtualLayoutOptions, virtualScaleOptions, frameLimiterOptions, frameGenerationOptions, captureOptions, gamepadOptions };
