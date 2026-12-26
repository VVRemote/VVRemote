import { tr, openLanguageSettings } from '@/i18n';
import { create } from 'zustand';
import { VSP_PERM_ALL_DEFAULT } from '@/generated/vspConstants';
import { createProfileActions, pendingPreferences, restoreProfiles } from './controllerPreferences';
import {
  type ArmedPairingTicket,
  type FleetDeviceCard,
  type RemoteAppTile,
  type NatDiagnosticsReport,
  hasTauriInternals,
  type AutostartStatus,
  type HostAudioDriverInstallResult,
  type HostRuntimePollPayload,
  invokeDesktopCommand,
  validateEasyTierUrisLocal,
  type WorkbenchBootstrapPayload,
} from '@/lib/tauriBridge';
import { createControllerActionsSlice } from '@/store/controllerStoreSlice';
import {
  applyThemeToDom,
  readThemeChoice,
  paintTheme,
  applyUiScaleToDom,
  buildInitialProbeMap,
  type CustomRemoteAppEntry,
  DEFAULT_STREAM_PRESET,
  type DeviceSubViewState,
  type FleetViewMode,
  type StreamPresetState,
  type UiScalePreset,
  type WorkbenchSection,
  type WorkbenchStore,
} from '@/store/workbenchTypes';

export type {
  DeviceSubViewState,
  FleetViewMode,
  StreamPresetState,
  UiScalePreset,
  WorkbenchSection,
};

let networkGeneration = 0;
let bootstrapGeneration = 0;
let hostPollGeneration = 0;
let latestHostPoll = 0;

export const useWorkbenchStore = create<WorkbenchStore>((set, get, api) => ({
  ready: false,
  controllerReady: false,
  prewarmEnabled: false,
  activeSection: openLanguageSettings() ? 'settings' : 'controller',
  fleetViewMode: 'cards',
  deviceSubView: { mode: 'none', deviceId: null },
  sidebarCollapsed: false,
  theme: 'system',
  uiScale: 'auto',
  ipcEndpoint: '',
  hostStatus: null,
  hostDiagnostics: null,
  hostConfig: {},
  dirtyConfigPatch: {},
  pairedClients: [],
  hostApps: [],
  telemetry: {},
  fleet: [],
  runningAppIds: {},
  wolMacs: {},
  localPreviewDataUri: null,
  nodeProbeMetrics: {},
  lastProbeLabel: tr('errors.notChecked'),
  natDiagnostics: null,
  stageStatus: null,
  autostartStatus: null,
  hostAudioDriver: null,
  pairingTicket: null,
  uriReport: { valid_uris: [], stripped_loopback_or_synthetic: [], rejected_entries: [] },
  streamPreset: { ...DEFAULT_STREAM_PRESET },
  devicePresets: {},
  deviceCapabilities: {},
  settingsTarget: null,
  settingsError: null,
  ...createProfileActions(set, get, api),
  shortcutPreview: null,
  customAppsByHost: {},

  setActiveSection: (activeSection) =>
    set({ activeSection, settingsTarget: null, deviceSubView: { mode: 'none', deviceId: null } }),
  setFleetViewMode: (fleetViewMode) => set({ fleetViewMode }),
  openDeviceSubView: (deviceId, mode) =>
    set({ activeSection: 'controller', settingsTarget: null, deviceSubView: { mode, deviceId } }),
  closeDeviceSubView: () => set({ settingsTarget: null, deviceSubView: { mode: 'none', deviceId: null } }),
  setSidebarCollapsed: (sidebarCollapsed) => set({ sidebarCollapsed }),

  setTheme: (choice) => {
    const previous = get().theme;
    if (previous === choice) return;
    applyThemeToDom(choice);
    set({ theme: choice });
    if (hasTauriInternals()) void invokeDesktopCommand('set_desktop_theme', { theme: choice })
      .catch((error) => {
        if (get().theme !== choice) return;
        applyThemeToDom(previous);
        set({ theme: previous, settingsError: String(error) });
      });
  },

  setUiScale: (uiScale) => {
    applyUiScaleToDom(uiScale);
    set({ uiScale });
  },

  hydratePreferences: () => {
    const savedTheme = readThemeChoice();
    let savedScale: UiScalePreset = 'auto';
    let savedCustomApps: Record<string, CustomRemoteAppEntry[]> = {};
    try {
      const sc = localStorage.getItem('vvremote-ui-scale');
      if (sc === 'auto' || sc === '0.9' || sc === '1.0' || sc === '1.1' || sc === '1.25') {
        savedScale = sc;
      }
      const rawApps = localStorage.getItem('vvremote-custom-remote-apps');
      if (rawApps) savedCustomApps = JSON.parse(rawApps) as Record<string, CustomRemoteAppEntry[]>;
    } catch {
      // ignore
    }
    paintTheme(savedTheme);
    applyUiScaleToDom(savedScale);
    set({ theme: savedTheme, uiScale: savedScale, customAppsByHost: savedCustomApps });
  },

  refreshControllerNetwork: async (enabled = get().prewarmEnabled) => {
    const generation = ++networkGeneration;
    set({ prewarmEnabled: enabled });
    if (!hasTauriInternals()) return;
    try {
      const devices = await invokeDesktopCommand<FleetDeviceCard[]>('refresh_controller_fleet');
      if (generation !== networkGeneration) return;
      set({ fleet: devices.filter((card) => !card.is_self_host) });
      if (!enabled) return;
      const report = await invokeDesktopCommand<{
        rtt_ms: Record<string, number>;
        catalogs: Record<string, { name: string; apps: RemoteAppTile[]; running_app_id: number }>;
        nat: NatDiagnosticsReport | null;
      }>('prewarm_controller_peers');
      if (generation !== networkGeneration) return;
      set((s) => ({
        fleet: s.fleet.map((card) => {
          const catalog = report.catalogs[card.device_id];
          return {
            ...card,
            rtt_ms: report.rtt_ms[card.device_id] ?? card.rtt_ms,
            display_name: catalog?.name || card.display_name,
            apps: catalog?.apps ?? card.apps,
          };
        }),
        runningAppIds: Object.fromEntries(Object.entries(report.catalogs)
          .filter(([, c]) => c.running_app_id > 0).map(([key, c]) => [key, c.running_app_id])),
        natDiagnostics: report.nat ?? s.natDiagnostics,
      }));
    } catch {
      if (generation === networkGeneration) set({ lastProbeLabel: tr('errors.network') });
    }
  },

  bootstrap: async () => {
    const generation = ++bootstrapGeneration;
    ++networkGeneration;
    let paintedCache = false;
    if (!get().ready && hasTauriInternals()) {
      void invokeDesktopCommand<Pick<WorkbenchBootstrapPayload, 'fleet' | 'p2p_prewarm'>>('cached_controller_fleet')
        .then((cache) => {
          if (generation !== bootstrapGeneration || get().ready) return;
          paintedCache = true;
          set({ controllerReady: true, fleet: cache.fleet.filter((c) => !c.is_self_host) });
          void get().refreshControllerNetwork(Boolean(cache.p2p_prewarm));
        })
        .catch(() => { /* The complete bootstrap can still populate the workbench. */ });
    }
    await pendingPreferences();
    const data = await invokeDesktopCommand<WorkbenchBootstrapPayload>('get_workbench_bootstrap');
    if (generation !== bootstrapGeneration) return;
    const savedDir =
      String(data.host_config.vsp_file_transfer_dir ?? data.host_config.download_dir ?? '').trim() ||
      String(data.default_download_dir ?? '').trim() ||
      String(data.host_diagnostics?.download_dir ?? '').trim();
    set((s) => ({
      ready: true,
      controllerReady: true,
      ipcEndpoint: data.ipc_endpoint,
      hostStatus: data.host_status,
      hostDiagnostics: data.host_diagnostics ?? null,
      hostConfig: data.host_config,
      dirtyConfigPatch: {},
      pairedClients: data.paired_clients,
      hostApps: data.host_apps,
      telemetry: data.telemetry,
      fleet: paintedCache ? s.fleet : data.fleet.filter((c) => !c.is_self_host),
      runningAppIds: paintedCache ? s.runningAppIds : data.running_app_ids ?? {},
      wolMacs: data.wol_macs ?? s.wolMacs,
      nodeProbeMetrics: { ...buildInitialProbeMap(data.fleet), ...s.nodeProbeMetrics },
      natDiagnostics: paintedCache && s.natDiagnostics ? s.natDiagnostics : data.nat_diagnostics,
      stageStatus: data.stage_status,
      autostartStatus: data.autostart_status ?? s.autostartStatus,
      hostAudioDriver: data.host_audio_driver ?? s.hostAudioDriver,
      uriReport: validateEasyTierUrisLocal(String(data.host_config.easytier_peers ?? '')),
      ...restoreProfiles(data, s, savedDir || s.streamPreset.downloadDir),
    }));
    if (!paintedCache) void get().refreshControllerNetwork(Boolean(data.p2p_prewarm));
  },

  pollHostRuntimeState: async () => {
    if (!hasTauriInternals() || !get().ready) return;
    const poll = ++hostPollGeneration;
    const sec = get().activeSection;
    const includeDiagnostics = sec === 'host' || sec === 'network';
    try {
      const snap = await invokeDesktopCommand<HostRuntimePollPayload>('get_host_runtime_poll', {
        includeDiagnostics,
        include_diagnostics: includeDiagnostics,
      });
      if (poll < latestHostPoll) return;
      latestHostPoll = poll;
      set((s) => ({
        hostStatus: snap.host_status ?? s.hostStatus,
        pairedClients: snap.paired_clients ?? s.pairedClients,
        hostDiagnostics: snap.host_diagnostics ?? s.hostDiagnostics,
        telemetry: snap.telemetry ?? s.telemetry,
        stageStatus: snap.stage_status ?? s.stageStatus,
      }));
    } catch {
      // Ignore transient background poll errors
    }
  },

  ensureLocalHostDaemon: async () => {
    const res = await invokeDesktopCommand<{ online: boolean }>('ensure_local_host_daemon');
    await get().bootstrap();
    return Boolean(res.online);
  },

  toggleAutostart: async (enabled) => {
    const st = await invokeDesktopCommand<AutostartStatus>('set_autostart_enabled', { enabled });
    set({ autostartStatus: st });
  },

  installHostVirtualAudioDriver: async (confirmed) => {
    const res = await invokeDesktopCommand<HostAudioDriverInstallResult>(
      'install_host_virtual_audio_driver',
      { confirmed },
    );
    if (res.status) set({ hostAudioDriver: res.status });
    return res;
  },

  captureLocalHostPreview: async () => {
    const res = await invokeDesktopCommand<{ ok: boolean; data_uri?: string }>(
      'host_capture_preview',
      { maxWidth: 360, max_width: 360, maxHeight: 202, max_height: 202 },
    );
    const uri = res.ok && res.data_uri ? res.data_uri : null;
    if (uri) set({ localPreviewDataUri: uri });
    return uri;
  },

  toggleHostMasterSwitch: async (enabled) => {
    await invokeDesktopCommand('host_set_enabled', { enabled });
    await get().bootstrap();
  },

  stageConfigField: (key, value) =>
    set((s) => ({
      dirtyConfigPatch: { ...s.dirtyConfigPatch, [key]: value },
      uriReport:
        key === 'easytier_peers' ? validateEasyTierUrisLocal(String(value ?? '')) : s.uriReport,
    })),

  resetDirtyConfig: () =>
    set((s) => ({
      dirtyConfigPatch: {},
      uriReport: validateEasyTierUrisLocal(String(s.hostConfig.easytier_peers ?? '')),
    })),

  commitConfigPatch: async () => {
    const patch = get().dirtyConfigPatch;
    if (Object.keys(patch).length === 0) return;
    const updated = await invokeDesktopCommand<Record<string, unknown>>('host_save_config', { patch });
    set({
      hostConfig: updated,
      dirtyConfigPatch: {},
      uriReport: validateEasyTierUrisLocal(String(updated.easytier_peers ?? '')),
    });
  },

  commitScopedConfigPatch: async (patch) => {
    if (Object.keys(patch).length === 0) return;
    const updated = await invokeDesktopCommand<Record<string, unknown>>('host_save_config', { patch });
    set((s) => {
      const remainingDirty = { ...s.dirtyConfigPatch };
      for (const k of Object.keys(patch)) delete remainingDirty[k];
      const peersSource =
        'easytier_peers' in remainingDirty ? remainingDirty.easytier_peers : updated.easytier_peers;
      return {
        hostConfig: updated,
        dirtyConfigPatch: remainingDirty,
        uriReport: validateEasyTierUrisLocal(String(peersSource ?? '')),
      };
    });
  },

  armCpacePairing: async (highEntropyQr = true) => {
    const st = get();
    const port = st.hostStatus?.quic_bound_port || 47999;
    const lanIp = st.hostDiagnostics?.lan_ip ?? '';
    const hostHint =
      lanIp && lanIp !== '127.0.0.1'
        ? `${lanIp}:${port}`
        : st.hostStatus?.mapped_wan_endpoint || '';
    const ticket = await invokeDesktopCommand<ArmedPairingTicket>('host_arm_pairing', {
      highEntropyQr,
      high_entropy_qr: highEntropyQr,
      hostHint,
      host_hint: hostHint,
    });
    set({ pairingTicket: { ...ticket, expiresAt: Date.now() + ticket.ttl_seconds * 1000 } });
  },

  submitControllerPin: async (pin) => {
    const cleaned = pin.replace(/\D+/g, '').slice(0, 6);
    if (cleaned.length !== 6) {
      return { ok: false, error: tr('errors.pin') };
    }
    const res = await invokeDesktopCommand<{ ok: boolean; error?: string }>(
      'host_submit_controller_pin',
      { pin: cleaned },
    );
    if (res.ok) void get().pollHostRuntimeState();
    return res;
  },

  updateClientPermissions: async (ed25519Hex, rawMask) => {
    const mask = rawMask & VSP_PERM_ALL_DEFAULT;
    await invokeDesktopCommand('host_update_client_permissions', {
      ed25519PubkeyHex: ed25519Hex,
      ed25519_pubkey_hex: ed25519Hex,
      permissionsMask: mask,
      permissions_mask: mask,
    });
    set((s) => ({
      pairedClients: s.pairedClients.map((c) =>
        c.ed25519_pubkey_hex === ed25519Hex ? { ...c, permissions_mask: mask } : c,
      ),
    }));
  },

  revokePairedClient: async (ed25519Hex) => {
    await invokeDesktopCommand('host_revoke_client', {
      ed25519PubkeyHex: ed25519Hex,
      ed25519_pubkey_hex: ed25519Hex,
    });
    set((s) => ({
      pairedClients: s.pairedClients.filter((c) => c.ed25519_pubkey_hex !== ed25519Hex),
    }));
  },

  kickActiveRemoteClient: async () => {
    await invokeDesktopCommand('host_kick_active_session');
    await get().bootstrap();
  },

  togglePauseRemoteInput: async (paused) => {
    await invokeDesktopCommand('host_set_pause_input', { paused });
    set((s) => (s.hostStatus ? { hostStatus: { ...s.hostStatus, input_paused: paused } } : {}));
  },

  togglePrivacyCurtain: async (enabled) => {
    await invokeDesktopCommand('host_set_privacy_curtain', { enabled });
    set((s) =>
      s.hostStatus ? { hostStatus: { ...s.hostStatus, privacy_curtain_active: enabled } } : {},
    );
  },

  saveHostApp: async (entry) => {
    await invokeDesktopCommand('host_save_app', { appEntry: entry, app_entry: entry });
    await get().bootstrap();
  },

  deleteHostApp: async (id) => {
    await invokeDesktopCommand('host_delete_app', { id });
    await get().bootstrap();
  },

  recoverVirtualDisplay: async (mode = 'golden_snapshot') => {
    await invokeDesktopCommand('host_recover_virtual_display', { mode });
  },

  ...createControllerActionsSlice(set, get, api),
}));
