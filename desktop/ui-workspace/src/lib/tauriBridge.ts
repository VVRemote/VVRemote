import { DEFAULT_EASYTIER_LISTENER_PORT, SUPPORTED_EASYTIER_PIPE_SCHEMES } from '@/generated/vspConstants';
import type { DesktopCommandArgs, DesktopCommandCall, DesktopCommandName, HostDebugCaptureStatus } from '@/lib/tauriCommandArgs';
import type { UiErrorPayload } from '@/lib/uiErrors';

export type { DesktopCommandArgs, DesktopCommandCall, DesktopCommandName, HostDebugCaptureStatus };
export type { UiErrorPayload };

export type FleetRouteBadge =
  | 'lan_direct'
  | 'socks5'
  | 'p2p_hole_punched'
  | 'mesh_pending'
  | 'relay_pending_auth'
  | 'self_local_host';

export interface RemoteAppTile {
  app_id: number;
  title: string;
  category: string;
  supports_hdr10: boolean;
  cmd?: string;
}

export interface FleetDeviceCard {
  device_id: string;
  display_name: string;
  os_family: string;
  endpoint: string;
  ed25519_pubkey_hex: string;
  route_badge: FleetRouteBadge;
  rtt_ms: number;
  gpu_encoder: string;
  max_resolution: string;
  max_fps: number;
  hdr10_capable: boolean;
  paired: boolean;
  is_self_host: boolean;
  connectable: boolean;
  online?: boolean;
  apps: RemoteAppTile[];
}

export interface MeshNodeProbeMetric {
  device_id: string;
  display_name: string;
  endpoint: string;
  reachable?: boolean;
  rtt_ms: number;
  jitter_ms: number;
  loss_pct: number;
}

export interface EasyTierMeshPeerInfo {
  peer_id: number;
  hostname: string;
  virtual_ipv4: string;
  ula_endpoint?: string;
  link_kind: string;
  cost?: number;
  rtt_us?: number;
  tunnel_proto?: string;
}

export interface HostDiagnosticsSnapshot {
  udp_quic_listening: boolean;
  quic_bound_port: number;
  lan_ip: string;
  mapped_wan_endpoint: string;
  hw_encoder: string;
  capture_backend: string;
  easytier_running: boolean;
  easytier_connected?: boolean;
  easytier_route_sync_pending?: boolean;
  easytier_route_sync_stalled?: boolean;
  easytier_bootstrap_rtt_us?: number;
  easytier_server_rtt_us?: Record<string, number>;
  easytier_local_ipv4?: string;
  easytier_nat_type?: string;
  easytier_error?: string;
  easytier_peers?: EasyTierMeshPeerInfo[];
  download_dir: string;
  received_files: string[];
}

export interface HostRuntimePollPayload {
  host_status: HostStatusSnapshot;
  paired_clients: PairedClientRecord[];
  host_diagnostics?: HostDiagnosticsSnapshot | null;
  telemetry?: Record<string, number> | null;
  stage_status?: StageSupervisorStatus;
}

export interface PickedFileEntry {
  path: string;
  file_name: string;
  size_bytes: number;
  size_label: string;
}

export interface FileTransferDispatchResult {
  ok: boolean;
  transfer_id?: string; cancelled?: boolean;
  file_name: string;
  bytes_sent?: number;
  size_label?: string;
  throughput_mb_s?: number;
  message?: string;
  error?: UiErrorPayload;
}

export interface PairRemoteHostResult {
  ok: boolean;
  endpoint?: string;
  message: string;
  error?: UiErrorPayload;
}

export interface RemoteTextResult {
  ok: boolean;
  bytes_committed: number;
  message?: string;
  error?: UiErrorPayload;
}

export interface ClipboardSyncResult {
  ok: boolean;
  text: string;
  message?: string;
  error?: UiErrorPayload;
}

export interface MeshProbeResponse {
  ok: boolean;
  note?: string;
  nat?: NatDiagnosticsReport | null;
  probed_count: number;
  nodes: MeshNodeProbeMetric[];
}

export interface HostPinPairing {
  attempt_id: string;
  state: 'idle' | 'waiting' | 'verifying' | 'paired' | 'failed' | 'cancelled' | 'expired';
}

export interface HostPinSubmitResult {
  ok: boolean;
  attempt_id?: string;
  reason?: 'not_waiting' | 'busy' | 'unavailable';
  error?: string;
}

export function normalizeControllerPin(value: string): string | null {
  const digits = value.replace(/[\s-]/g, '');
  return /^[0-9]{0,6}$/.test(digits) ? digits : null;
}

export interface HostStatusSnapshot {
  clients_ready?: boolean;
  pin_pairing?: HostPinPairing;
  invitation_pairing?: HostPinPairing;
  ipc_connected: boolean;
  os_family?: string;
  host_enabled: boolean;
  quic_running: boolean;
  quic_bound_port: number;
  host_ed25519_pubkey_hex: string;
  host_name: string;
  gateway_port_mapper_active: boolean;
  mapped_wan_endpoint: string;
  client_connected: boolean;
  active_client_name?: string;
  active_client_transport?: string;
  active_client_bitrate_kbps?: number;
  active_client_permissions: number;
  input_paused: boolean;
  privacy_curtain_active: boolean;
  privacy_curtain_configured?: boolean;
  privacy_screen_locked?: boolean;
  vdd_disconnect_grace_sec: number;
  vdd_phase: number;
  easytier_enabled: boolean;
}

export interface PairedClientRecord {
  ed25519_pubkey_hex: string;
  display_name: string;
  permissions_mask: number;
  currently_connected: boolean;
  last_seen_unix_sec: number;
}

export interface HostAppEntry {
  id: string;
  name: string;
  cmd: string;
  working_dir: string;
  image_path: string;
  allow_virtual_display: boolean;
  force_hdr10: boolean;
}

export interface ArmedPairingTicket {
  expiresAt?: number;
  invitation_id?: string;
  armedName?: string;
  short_pin: string;
  enrollment_uri: string;
  host_ed25519_pubkey_hex: string;
  ttl_seconds: number;
}

export interface EasyTierUriValidationReport {
  valid_uris: string[];
  stripped_loopback_or_synthetic: string[];
  rejected_entries: string[];
}

export interface NatDiagnosticsReport {
  nat_tier_code: number;
  nat_tier_label: string;
  detected_port_stride: number;
  punch_strategy: string;
  upnp_pcp_status: string;
  ipv6_global_available: boolean;
  fallback_recommended?: boolean;
  recommended_transport_mode?: string | null;
}

export interface WakeOnLanDispatchResult {
  ok: boolean;
  normalized_mac: string;
  bytes_sent: number;
  broadcast_target: string;
  message: string;
}

export interface StageSessionEntry {
  session_id: string; host_pubkey_hex: string; target_endpoint: string;
  app_id: number; pid: number | null; phase: StageSupervisorStatus['phase'];
}

export interface P2pStartupDiagnostic {
  outcome: number; race_us: number; stun_us?: number | null; mapped_rpc_us?: number | null;
  mapping_source?: number | null; remote_candidates?: number | null; handshake_us?: number | null;
  strict_p2p_only?: boolean; connect_error_kind?: number;
}
export interface StageSupervisorStatus {
  revision?: number;
  phase: 'idle' | 'handshaking' | 'streaming_zero_webview' | 'exited_cleanly' | 'security_pin_rejected' | 'self_loopback_blocked' | 'failed';
  active_worker_pid: number | null;
  last_exit_code: number;
  security_alert_banner: string | null;
  pairing_target?: FleetDeviceCard | null;
  retry_target?: [string, number] | null;
  webview_destroyed_for_zero_ram: boolean;
  active_sessions?: StageSessionEntry[];
  keep_workbench_open?: boolean;
  progress?: { phase: string; elapsed_ms: number } | null;
  abort_reason?: string | null;
  p2p_startup?: P2pStartupDiagnostic | null;
}

export interface AutostartStatus {
  enabled: boolean;
  service_registered: boolean;
  user_logon_registered: boolean;
}

export interface HostAudioDriverStatus {
  supported_os: boolean;
  physical_render_count: number;
  virtual_sink_installed: boolean;
  virtual_sink_name: string;
}

export interface HostAudioDriverInstallResult {
  ok: boolean;
  status: HostAudioDriverStatus;
  message: string;
}

export type { AppUpdateCheckReport, AppUpdateDownloadStatus } from '@/lib/updateTypes';

export type SavedControllerProfile = Omit<import('@/store/workbenchTypes').StreamPresetState, 'downloadDir'>;

export interface WorkbenchBootstrapPayload {
  controller_profiles?: {
    keep_workbench_open?: boolean;
    defaults: SavedControllerProfile;
    devices: Record<string, SavedControllerProfile>;
    overrides?: Record<string, import('@/store/workbenchTypes').DeviceSetting[]>;
    capabilities?: Record<string, number>;
  };
  p2p_prewarm?: boolean;
  ipc_endpoint: string;
  host_status: HostStatusSnapshot;
  host_config: Record<string, unknown>;
  host_diagnostics?: HostDiagnosticsSnapshot;
  paired_clients: PairedClientRecord[];
  host_apps: HostAppEntry[];
  telemetry: Record<string, number>;
  fleet: FleetDeviceCard[];
  running_app_ids?: Record<string, number>;
  wol_macs?: Record<string, string>;
  default_download_dir?: string;
  controller_ed25519_pubkey_hex?: string;
  nat_diagnostics: NatDiagnosticsReport;
  stage_status: StageSupervisorStatus;
  autostart_status?: AutostartStatus | null;
  host_audio_driver?: HostAudioDriverStatus;
  bootstrap_warnings?: string[];
}

export interface StageLaunchRequest {
  target_endpoint: string;
  client_ed25519_pubkey_hex: string;
  pinned_server_ed25519_hex: string;
  app_id: number;
  width: number;
  height: number;
  fps_x100: number;
  target_max_bitrate_kbps: number;
  display_index: number;
  enable_hdr10: boolean;
  enable_duplex_mic: boolean;
  target_supports_vsp1: boolean;
}

export function hasTauriInternals(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export function validateEasyTierUrisLocal(rawInput: string): EasyTierUriValidationReport {
  const valid_uris: string[] = [];
  const stripped_loopback_or_synthetic: string[] = [];
  const rejected_entries: string[] = [];
  const allowed = new Set<string>(SUPPORTED_EASYTIER_PIPE_SCHEMES);

  for (const tok of rawInput.split(/[,\n;]+/).map((s) => s.trim()).filter(Boolean)) {
    const candidate = tok.includes('://') ? tok : `udp://${tok}`;
    const m = /^([a-zA-Z0-9+.-]+):\/\/(\[[^\]]+\]|[^/:?#]+)(?::(\d+))?$/.exec(candidate);
    if (!m) {
      rejected_entries.push(tok);
      continue;
    }
    const scheme = m[1].toLowerCase();
    if (!allowed.has(scheme)) {
      rejected_entries.push(tok);
      continue;
    }
    const host = m[2].toLowerCase();
    const clean = host.replace(/^\[|\]$/g, '');
    if (
      clean === 'localhost' ||
      clean.startsWith('127.') ||
      clean === '::1' ||
      clean === '0.0.0.0' ||
      clean.startsWith('198.19.254.') ||
      clean.startsWith('fd56:5350:0100:') ||
      clean.startsWith('fd56:5350:100:')
    ) {
      stripped_loopback_or_synthetic.push(tok);
      continue;
    }
    if (scheme === 'txt' || scheme === 'srv') {
      valid_uris.push(`${scheme}://${host}`);
      continue;
    }
    const defPort =
      scheme === 'ws' || scheme === 'http'
        ? 80
        : scheme === 'wss' || scheme === 'https'
          ? 443
          : DEFAULT_EASYTIER_LISTENER_PORT;
    const port = m[3] ? Number(m[3]) : defPort;
    if ((port < 1024 || port > 65534) && port !== 80 && port !== 443) {
      rejected_entries.push(tok);
      continue;
    }
    valid_uris.push(`${scheme}://${host}:${port}`);
  }
  return { valid_uris, stripped_loopback_or_synthetic, rejected_entries };
}

export function invokeDesktopCommand<T = unknown>(...call: DesktopCommandCall): Promise<T>;
export function invokeDesktopCommand<T = unknown>(cmd: DesktopCommandName, args: never): Promise<T>;
export async function invokeDesktopCommand<T = unknown>(
  cmd: DesktopCommandName,
  args: Record<string, unknown> = {},
): Promise<T> {
  if (hasTauriInternals()) {
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke<T>(cmd, args);
  }
  const { invokeMockDesktopCommand } = await import('@/lib/tauriMockHandlers');
  return invokeMockDesktopCommand<T>(cmd, args);
}
