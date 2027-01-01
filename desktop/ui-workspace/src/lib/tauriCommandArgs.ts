import type { NetworkPreferences } from '@/lib/networkPreferences';
import type { HostAppEntry, RemoteAppTile, StageLaunchRequest } from '@/lib/tauriBridge';
import type { Channel } from '@tauri-apps/api/core';

export interface PeerReady {
  device_id: string;
  ed25519_pubkey_hex: string;
  endpoint: string;
  rtt_ms: number;
  catalog: { name: string; apps: RemoteAppTile[]; running_app_id: number };
}

export interface HostDebugCaptureStatus {
  phase: 'idle' | 'recording' | 'saving' | 'failed' | 'saved';
  elapsed_ms: number;
  samples: number;
  path: string | null;
  truncated: boolean;
}

type EmptyArgs = Record<string, never>;

/**
 * Canonical Tauri v2 camelCase argument shapes for all registered Rust
 * `#[tauri::command]` handlers in `desktop/src-tauri/src/`.
 *
 * Nested serde struct fields (e.g. `StageLaunchRequest`, `HostAppEntry`,
 * `NetworkPreferences`) stay `snake_case` because Tauri v2 only renames
 * top-level command parameters to `camelCase`.
 */
export interface DesktopCommandArgs {
  answer_desktop_exit: { token: number; confirmed: boolean };
  cached_controller_fleet: EmptyArgs;
  cancel_app_update_download: EmptyArgs;
  cancel_remote_file_transfer: { deviceId: string; transferId: string };
  check_app_update: { manual?: boolean | null; previews?: boolean | null };
  close_remote_terminal: { sessionId: string };
  disconnect_stage_session: { sessionId: string };
  dismiss_stage_security_banner: EmptyArgs;
  cancel_stage_launch: { sessionId?: string };
  create_remote_folder: { deviceId: string; path: string; name: string };
  download_remote_file: { deviceId: string; path: string; directory: boolean; transferId: string };
  ensure_local_host_daemon: EmptyArgs;
  focus_stage_session: { sessionId: string };
  generate_direct_shortcut: {
    targetEndpoint: string;
    pinnedServerEd25519Hex: string;
    appId: number;
  };
  get_app_update_download_status: EmptyArgs;
  get_controller_network: EmptyArgs;
  get_host_runtime_poll: { includeDiagnostics?: boolean | null };
  get_workbench_bootstrap: EmptyArgs;
  host_arm_pairing: {
    highEntropyQr: boolean;
    hostHint: string;
    deviceName?: string | null;
  };
  host_capture_preview: { maxWidth?: number | null; maxHeight?: number | null };
  host_debug_capture_status: EmptyArgs;
  host_delete_app: { id: string };
  host_kick_active_session: EmptyArgs;
  host_push_files_to_controller: { paths: string[] };
  host_recover_virtual_display: { mode: string };
  host_rename_client: { ed25519PubkeyHex: string; deviceName: string };
  host_revoke_client: { ed25519PubkeyHex: string };
  host_save_app: { appEntry: HostAppEntry };
  host_save_config: { patch: Record<string, unknown> };
  host_set_enabled: { enabled: boolean };
  host_set_pause_input: { paused: boolean };
  host_set_privacy_curtain: { enabled: boolean };
  host_submit_controller_pin: { pin: string; deviceName?: string | null };
  host_update_client_permissions: { ed25519PubkeyHex: string; permissionsMask: number };
  install_host_virtual_audio_driver: { confirmed: boolean };
  launch_controller_stage: { request: StageLaunchRequest };
  list_remote_files: { deviceId: string; path: string };
  macos_host_permissions: { request?: 'screen' | 'input' | null };
  open_release_download_page: { url?: string | null };
  open_remote_terminal: { deviceId: string; cols: number; rows: number };
  pair_remote_host: {
    deviceId: string;
    endpoint: string;
    pinCode: string;
    meshOnly?: boolean | null;
  };
  pending_desktop_exit: EmptyArgs;
  pick_transfer_directory: { currentDir: string };
  pick_transfer_files: EmptyArgs;
  pick_transfer_folder: EmptyArgs;
  prewarm_controller_peers: { onPeer?: Channel<PeerReady> };
  probe_mesh_nodes: { deviceId?: string | null };
  pull_remote_clipboard: { endpoint: string; pinnedEd25519Hex?: string | null };
  push_remote_clipboard: { endpoint: string; text: string; pinnedEd25519Hex?: string | null };
  queue_remote_file_transfer: {
    deviceId: string;
    transferId: string;
    fileName: string;
    sourcePath: string;
    pinnedEd25519Hex: string;
  };
  refresh_controller_fleet: EmptyArgs;
  refresh_device_apps: { deviceId: string };
  register_remote_custom_app: {
    deviceId: string;
    pinnedEd25519Hex: string;
    appId: number;
    title: string;
    cmd: string;
  };
  register_remote_host: {
    displayName: string;
    endpoint: string;
    ed25519PubkeyHex: string;
  };
  remove_remote_host: { deviceId: string };
  request_desktop_exit: EmptyArgs;
  resize_remote_terminal: { sessionId: string; cols: number; rows: number };
  reveal_host_debug_bundle: EmptyArgs;
  save_controller_network: { preferences: NetworkPreferences };
  save_controller_settings: { hostKey?: string | null; settings: Record<string, unknown> };
  save_device_wol_mac: { deviceId: string; macAddress: string };
  send_remote_utf8_text: { endpoint: string; text: string; pinnedEd25519Hex?: string | null };
  send_wake_on_lan: { macAddress: string; udpPort?: number | null };
  set_autostart_enabled: { enabled: boolean };
  set_desktop_language: { language: 'system' | 'zh-CN' | 'en' };
  set_desktop_theme: { theme: 'system' | 'light' | 'dark' };
  set_keep_workbench_open: { enabled: boolean };
  upload_queue_page: EmptyArgs;
  set_upload_queue_active: { active: boolean; page: number };
  start_app_update_download: {
    assetName: string;
    version: string;
    build: number;
    previews: boolean;
  };
  start_host_debug_capture: EmptyArgs;
  stop_host_debug_capture: EmptyArgs;
  stream_network_report: {
    enabled?: boolean | null;
    session?: string | null;
    full: boolean;
    controller: boolean;
  };
  sync_updater_preferences: {
    autoCheck: boolean;
    previews: boolean;
    ignoredBuild?: number | null;
  };
  test_controller_network: { preferences: NetworkPreferences };
  validate_easytier_uris: { rawUris: string };
  write_remote_terminal: { sessionId: string; data: string };
}

export type DesktopCommandName = keyof DesktopCommandArgs;

export type DesktopCommandCall = {
  [K in DesktopCommandName]: {} extends DesktopCommandArgs[K]
    ? [cmd: K, args?: DesktopCommandArgs[K]]
    : [cmd: K, args: DesktopCommandArgs[K]];
}[DesktopCommandName];
