import { DEFAULT_TARGET_MAX_BITRATE_KBPS } from '@/generated/vspConstants';
import type { MeshJoinProgress } from '@/lib/meshInvitation';
import type { NetworkSnapshot } from '@/lib/networkPreferences';
import type { DisplayError } from '@/lib/uiErrors';
import {
  hasTauriInternals,
  type ArmedPairingTicket, type AutostartStatus, type ClipboardSyncResult, type EasyTierUriValidationReport,
  type FileTransferDispatchResult, type FleetDeviceCard, type HostAppEntry,
  type HostAudioDriverInstallResult, type HostAudioDriverStatus, type HostDiagnosticsSnapshot,
  type HostPinSubmitResult, type HostStatusSnapshot, type MeshNodeProbeMetric,
  type MeshProbeResponse, type NatDiagnosticsReport, type PairRemoteHostResult, type PairedClientRecord,
  type PickedFileEntry, type RemoteAppTile, type RemoteTextResult, type StageLaunchRequest,
  type StageSupervisorStatus, type WakeOnLanDispatchResult,
} from '@/lib/tauriBridge';

export interface StageLaunchTarget {
  cancelling?: boolean;
  sessionId?: string;
  deviceId: string;
  displayName: string;
  pinnedEd25519Hex: string;
  appId: number;
}

export type WorkbenchSection = 'controller' | 'host' | 'network' | 'settings';
export type FleetViewMode = 'cards' | 'compact';
export type UiScalePreset = 'auto' | '0.9' | '1.0' | '1.1' | '1.25';

export interface CustomRemoteAppEntry {
  appId: number;
  title: string;
  cmd: string;
}

export interface DeviceSubViewState {
  mode: 'none' | 'apps' | 'transfer' | 'terminal' | 'settings';
  deviceId: string | null;
}

export type TierResolutionChoice = 'lan' | StreamPresetState['resolution'];
export type TierFpsChoice = -1 | 0 | 30 | 60 | 90 | 120 | 144 | 165 | 240;
export type ViewportModeChoice = 'auto' | 'fit' | 'actual' | 'stretch' | 'custom';

export interface StreamPresetState {
  resolution: '3840x2160' | '2560x1440' | '1920x1080' | '1280x720' | 'native' | 'host';
  fps: 0 | 30 | 60 | 90 | 120 | 144 | 165 | 240;
  bitrateKbps: number;
  p2pResolution: TierResolutionChoice;
  p2pFps: TierFpsChoice;
  p2pBitrateKbps: number;
  relayResolution: TierResolutionChoice;
  relayFps: TierFpsChoice;
  relayBitrateKbps: number;
  codec: 'auto' | 'av1' | 'hevc' | 'h264';
  displayMode: 'virtual' | 'physical' | 'mirror';
  audioOutputMode: 'controller' | 'host' | 'both';
  asSecondary: boolean;
  stretchToFit: boolean;
  viewportMode: ViewportModeChoice;
  viewportZoomPercent: number;
  renderCursor: boolean;
  directTouch: boolean;
  gamepadInput: boolean;
  streamWarnings: boolean;
  privacyCurtain: boolean;
  privacyScreen: boolean;
  showStats: boolean;
  experimentRequests: number;
  virtualScale: number;
  physicalScale: number;
  enableHdr10: boolean;
  requestYuv444: boolean;
  enableDuplexMic: boolean;
  autoSyncClipboard: boolean;
  dragDropTransfer: boolean;
  downloadDir: string;
}

// The download directory is local to the controller. The player remembers
// Windows display scales separately for each paired host and display kind.
export type DeviceSetting = Exclude<keyof StreamPresetState, 'downloadDir' | 'virtualScale' | 'physicalScale'>;

export type ThemeChoice = 'system' | 'dark' | 'light';
export type SettingsTab = 'general' | 'streaming' | 'advanced';

export interface WorkbenchStore {
  ready: boolean;
  controllerReady: boolean;
  bootstrapping: boolean;
  bootstrapError: string | null;
  bootstrapWarnings: string[];
  prewarmEnabled: boolean;
  controllerNetwork: NetworkSnapshot | null;
  refreshControllerNetwork: (prewarm?: boolean) => Promise<void>;
  refreshControllerAdapterSnapshot: () => Promise<NetworkSnapshot | null>;
  syncDeviceCatalog: (
    deviceId: string,
    pin: string,
    apps: RemoteAppTile[],
    runningAppId: number,
  ) => void;
  refreshDynamicLocaleState: () => Promise<void>;
  activeSection: WorkbenchSection;
  settingsTab: SettingsTab;
  fleetViewMode: FleetViewMode;
  deviceSubView: DeviceSubViewState;
  sidebarCollapsed: boolean;
  theme: ThemeChoice;
  uiScale: UiScalePreset;
  hostStatus: HostStatusSnapshot | null;
  hostDiagnostics: HostDiagnosticsSnapshot | null;
  hostConfig: Record<string, unknown>;
  dirtyConfigPatch: Record<string, unknown>;
  hostMutationPending: Record<string, boolean>;
  hostMutationError: string | null;
  pairedClients: PairedClientRecord[];
  hostApps: HostAppEntry[];
  telemetry: Record<string, number>;
  fleet: FleetDeviceCard[];
  runningAppIds: Record<string, number>;
  wolMacs: Record<string, string>;
  localPreviewDataUri: string | null;
  nodeProbeMetrics: Record<string, MeshNodeProbeMetric>;
  lastProbeLabel: string;
  natDiagnostics: NatDiagnosticsReport | null;
  stageStatus: StageSupervisorStatus | null;
  keepWorkbenchOpen: boolean;
  pendingLaunches: StageLaunchTarget[];
  stageCommandError: DisplayError | null;
  savingKeepWorkbenchOpen: boolean;
  lastFailedLaunch: StageLaunchTarget | null;
  autostartStatus: AutostartStatus | null;
  hostAudioDriver: HostAudioDriverStatus | null;
  pairingTicket: ArmedPairingTicket | null;
  pairingDeviceName: string;
  issuingInvitation: boolean;
  invitationResult: 'paired' | 'expired' | 'error' | null;
  streamPreset: StreamPresetState;
  devicePresets: Record<string, StreamPresetState>;
  deviceOverrides: Record<string, DeviceSetting[]>;
  deviceCapabilities: Record<string, number>;
  settingsTarget: string | null;
  settingsError: (DisplayError & { hostKey?: string | null }) | null;
  editControllerSettings: (hostKey: string | null) => void;
  shortcutPreview: string | null;
  customAppsByHost: Record<string, CustomRemoteAppEntry[]>;

  setActiveSection: (section: WorkbenchSection) => void;
  setSettingsTab: (tab: SettingsTab) => void;
  setFleetViewMode: (mode: FleetViewMode) => void;
  openDeviceSubView: (deviceId: string, mode: 'apps' | 'transfer' | 'terminal') => void;
  closeDeviceSubView: () => void;
  setSidebarCollapsed: (collapsed: boolean) => void;
  setTheme: (theme: ThemeChoice) => void;
  setUiScale: (scale: UiScalePreset) => void;
  hydratePreferences: () => void;
  updateStreamPreset: (patch: Partial<Pick<StreamPresetState, DeviceSetting>>, hostKey?: string | null) => void;
  resetStreamPresetDefaults: (fields?: DeviceSetting[], hostKey?: string | null) => void;
  saveDownloadDirectory: (path: string) => Promise<DisplayError | null>;
  bootstrap: (reason?: 'changed') => Promise<void>;
  dismissBootstrapWarnings: () => void;
  clearBootstrapError: () => void;
  pollHostRuntimeState: (reason?: 'changed') => Promise<void>;
  ensureLocalHostDaemon: () => Promise<boolean>;
  toggleAutostart: (enabled: boolean) => Promise<AutostartStatus>;
  installHostVirtualAudioDriver: (confirmed: boolean) => Promise<HostAudioDriverInstallResult>;
  captureLocalHostPreview: () => Promise<string | null>;
  toggleHostMasterSwitch: (enabled: boolean) => Promise<void>;
  stageConfigField: (key: string, value: unknown) => void;
  resetDirtyConfig: () => void;
  commitConfigPatch: () => Promise<void>;
  commitScopedConfigPatch: (patch: Record<string, unknown>, errorScope?: 'shared' | 'local') => Promise<void>;
  armCpacePairing: (highEntropyQr?: boolean) => Promise<void>;
  submitControllerPin: (pin: string) => Promise<HostPinSubmitResult>;
  renameClient: (ed25519Hex: string, name: string) => Promise<boolean>;
  updateClientPermissions: (ed25519Hex: string, mask: number) => Promise<void>;
  revokePairedClient: (ed25519Hex: string) => Promise<void>;
  kickActiveRemoteClient: (reason?: string) => Promise<void>;
  togglePauseRemoteInput: (paused: boolean) => Promise<void>;
  togglePrivacyCurtain: (enabled: boolean) => Promise<void>;
  saveHostApp: (entry: HostAppEntry) => Promise<void>;
  deleteHostApp: (id: string) => Promise<void>;
  recoverVirtualDisplay: (mode?: string) => Promise<void>;
  validateBootstrapUris: (rawUris: string) => Promise<EasyTierUriValidationReport>;
  registerRemoteHost: (displayName: string, endpoint: string, ed25519PubkeyHex: string) => Promise<FleetDeviceCard>;
  removeRemoteHost: (deviceId: string) => Promise<void>;
  pairRemoteDevice: (
    deviceId: string, endpoint: string, pinCode: string, onProgress?: (progress: MeshJoinProgress) => void,
  ) => Promise<PairRemoteHostResult>;
  probeMeshNodes: (deviceId?: string) => Promise<MeshProbeResponse>;
  pickTransferDirectory: (currentDir: string) => Promise<{ ok: boolean; cancelled: boolean; path: string }>;
  pickTransferFiles: () => Promise<PickedFileEntry[]>;
  saveDeviceWolMac: (deviceId: string, macAddress: string) => Promise<void>;
  sendRemoteUtf8Text: (endpoint: string, text: string, pinnedHex?: string) => Promise<RemoteTextResult>;
  queueRemoteFileTransfer: (
    deviceId: string, fileName: string, sourcePath: string, pinnedEd25519Hex: string, transferId: string,
  ) => Promise<FileTransferDispatchResult>;
  pushRemoteClipboard: (endpoint: string, text: string, pinnedHex?: string) => Promise<ClipboardSyncResult>;
  pullRemoteClipboard: (endpoint: string, pinnedHex?: string) => Promise<ClipboardSyncResult>;
  addCustomRemoteApp: (deviceId: string, pinnedEd25519Hex: string, title: string, cmd: string) => Promise<void>;
  connectToRemoteDevice: (device: FleetDeviceCard, appId?: number) => Promise<void>;
  setKeepWorkbenchOpen: (keep: boolean) => Promise<void>;
  focusStageSession: (sessionId: string) => Promise<void>;
  disconnectStageSession: (sessionId: string) => Promise<void>;
  cancelStageLaunch: (target: StageLaunchTarget) => Promise<void>;
  retryLastStageLaunch: () => Promise<void>;
  buildShortcutCommand: (device: FleetDeviceCard, appId?: number) => Promise<void>;
  sendWakeOnLan: (macAddress: string) => Promise<WakeOnLanDispatchResult>;
  dismissSecurityBanner: () => Promise<void>;
}

export const DEFAULT_STREAM_PRESET: StreamPresetState = {
  resolution: 'native',
  fps: 240,
  bitrateKbps: DEFAULT_TARGET_MAX_BITRATE_KBPS,
  p2pResolution: 'lan',
  p2pFps: -1,
  p2pBitrateKbps: 0,
  relayResolution: 'lan',
  relayFps: -1,
  relayBitrateKbps: 0,
  codec: 'auto',
  displayMode: 'virtual',
  audioOutputMode: 'controller',
  asSecondary: false,
  stretchToFit: false,
  viewportMode: 'auto',
  viewportZoomPercent: 100,
  renderCursor: true,
  directTouch: true,
  gamepadInput: true,
  streamWarnings: true,
  showStats: false,
  privacyCurtain: false,
  privacyScreen: false,
  experimentRequests: 0,
  virtualScale: 0,
  physicalScale: 0,
  enableHdr10: false,
  requestYuv444: false,
  enableDuplexMic: false,
  autoSyncClipboard: true,
  dragDropTransfer: true,
  downloadDir: hasTauriInternals() ? '' : 'C:\\Users\\Studio\\Downloads\\VVRemote',
};

export function buildInitialProbeMap(
  fleet: FleetDeviceCard[],
): Record<string, MeshNodeProbeMetric> {
  if (hasTauriInternals()) {
    return {};
  }
  const map: Record<string, MeshNodeProbeMetric> = {};
  for (const c of fleet) {
    if (c.is_self_host) continue;
    const isLan = c.route_badge === 'lan_direct';
    const isP2p = c.route_badge === 'p2p_hole_punched';
    map[c.device_id] = {
      device_id: c.device_id,
      display_name: c.display_name,
      endpoint: c.endpoint,
      rtt_ms: c.rtt_ms,
      jitter_ms: isLan
        ? 0.2
        : isP2p
          ? Math.round(Math.min(3.2, Math.max(0.4, c.rtt_ms * 0.08)) * 10) / 10
          : Math.round(Math.min(6.5, Math.max(1.5, c.rtt_ms * 0.11)) * 10) / 10,
      loss_pct: isLan || isP2p ? 0.0 : 0.1,
    };
  }
  return map;
}

function detectNativePhysicalResolution(): string {
  if (typeof window !== 'undefined' && window.screen?.width && window.screen?.height) {
    const dpr = Number.isFinite(window.devicePixelRatio) && window.devicePixelRatio > 0
      ? window.devicePixelRatio
      : 1;
    const rawW = Math.round(window.screen.width * dpr);
    const rawH = Math.round(window.screen.height * dpr);
    const evenW = Math.min(7680, Math.max(1280, rawW - (rawW % 2)));
    const evenH = Math.min(4320, Math.max(720, rawH - (rawH % 2)));
    return `${evenW}x${evenH}`;
  }
  return '1920x1080';
}

export function buildStageRequest(
  preset: StreamPresetState,
  endpoint: string,
  pinnedHex: string,
  appId: number,
  hdrCapable = true,
  routeBadge?: string,
): StageLaunchRequest {
  const ep = endpoint.trim();
  const isRelay =
    routeBadge === 'relay_fallback' ||
    routeBadge === 'relay_pending_auth' ||
    routeBadge === 'socks5';
  const isP2p =
    !isRelay &&
    (routeBadge === 'p2p_hole_punched' ||
      ep.startsWith('10.144.') ||
      ep.startsWith('10.126.') ||
      ep.startsWith('[fd56:5350:0100:'));
  const rawRes = isRelay
    ? preset.relayResolution
    : isP2p
      ? preset.p2pResolution
      : preset.resolution;
  const effRes = !rawRes || rawRes === 'lan' ? preset.resolution : rawRes;
  const rawFps = isRelay ? preset.relayFps : isP2p ? preset.p2pFps : preset.fps;
  const effFps = rawFps === undefined || rawFps < 0 ? preset.fps : rawFps;
  const rawBr = isRelay
    ? preset.relayBitrateKbps
    : isP2p
      ? preset.p2pBitrateKbps
      : preset.bitrateKbps;
  const effBr = rawBr && rawBr > 0 ? rawBr : preset.bitrateKbps;
  const resolvedRes =
    ['native', 'host'].includes(effRes) ? detectNativePhysicalResolution() : effRes;
  const [wStr, hStr] = resolvedRes.split('x');
  return {
    target_endpoint: ep,
    client_ed25519_pubkey_hex: '',
    pinned_server_ed25519_hex: pinnedHex.trim(),
    app_id: appId,
    width: Number(wStr),
    height: Number(hStr),
    fps_x100: (effFps || 60) * 100,
    target_max_bitrate_kbps: effBr,
    display_index: 0,
    enable_hdr10: preset.enableHdr10 && hdrCapable && preset.codec !== 'h264',
    enable_duplex_mic: preset.enableDuplexMic,
    target_supports_vsp1: true,
  };
}

export function themeChoice(value: unknown): ThemeChoice {
  return value === 'light' || value === 'dark' ? value : 'system';
}

export function paintTheme(choice: ThemeChoice, light = window.matchMedia?.('(prefers-color-scheme: light)').matches) {
  const dark = choice === 'system' ? !light : choice === 'dark';
  document.documentElement.classList.toggle('dark', dark);
  document.documentElement.style.colorScheme = dark ? 'dark' : 'light';
}

export function applyThemeToDom(choice: ThemeChoice) {
  paintTheme(choice);
  try {
    if (window.__VV_APPEARANCE__ !== undefined) {
      // A webview reload replays its original initialization script. The
      // current window may have changed the native preference since opening.
      sessionStorage.setItem('vvremote-theme', choice);
    } else {
      localStorage.setItem('vvremote-theme', choice);
    }
  } catch {
    // A locked-down webview can still use in-memory preferences.
  }
}

declare global {
  interface Window { __VV_APPEARANCE__?: ThemeChoice }
}

export function readThemeChoice(): ThemeChoice {
  try {
    return themeChoice(window.__VV_APPEARANCE__ !== undefined
      ? sessionStorage.getItem('vvremote-theme') ?? window.__VV_APPEARANCE__
      : localStorage.getItem('vvremote-theme'));
  } catch {
    return themeChoice(window.__VV_APPEARANCE__);
  }
}

export function applyUiScaleToDom(scale: UiScalePreset) {
  if (typeof document !== 'undefined') {
    document.documentElement.style.setProperty('--vd-ui-scale', scale === 'auto' ? '1' : scale);
  }
  try {
    localStorage.setItem('vvremote-ui-scale', scale);
  } catch {
    // ignore storage errors
  }
}
