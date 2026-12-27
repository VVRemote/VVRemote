import { tr, openLanguageSettings } from '@/i18n';
import { create } from 'zustand';
import type { NetworkSnapshot } from '@/lib/networkPreferences';
import { createProfileActions, pendingPreferences, restoreProfiles } from './controllerPreferences';
import {
  type FleetDeviceCard,
  type RemoteAppTile,
  type NatDiagnosticsReport,
  hasTauriInternals,
  type HostRuntimePollPayload,
  invokeDesktopCommand,
  validateEasyTierUrisLocal,
  type WorkbenchBootstrapPayload,
} from '@/lib/tauriBridge';
import { createControllerActionsSlice, stageResult } from '@/store/controllerStoreSlice';
import { createHostActionsSlice } from '@/store/hostStoreSlice';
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
let lastProbeKind: 'unchecked' | 'error' | 'time' = 'unchecked';

function invitationResult(s: WorkbenchStore, host: WorkbenchStore['hostStatus']): Partial<WorkbenchStore> {
  const ticket = s.pairingTicket;
  const current = host?.invitation_pairing;
  if (!host?.ipc_connected || !ticket?.invitation_id || current?.attempt_id !== ticket.invitation_id) return {};
  if (current.state === 'expired') return { pairingTicket: null, invitationResult: 'expired' };
  if (current.state !== 'paired') return {};
  return {
    pairingTicket: null,
    invitationResult: 'paired',
    pairingDeviceName: s.pairingDeviceName.trim() === ticket.armedName ? '' : s.pairingDeviceName,
  };
}

function pruneCommittedDirtyPatch(
  dirty: Record<string, unknown>,
  saved: Record<string, unknown>,
): Record<string, unknown> {
  const next: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(dirty)) {
    if (saved[k] !== v) next[k] = v;
  }
  return next;
}

export const useWorkbenchStore = create<WorkbenchStore>((set, get, api) => ({
  ready: false,
  controllerReady: false,
  prewarmEnabled: false,
  controllerNetwork: null,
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
  pairingDeviceName: '',
  issuingInvitation: false,
  invitationResult: null,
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

  refreshControllerAdapterSnapshot: async () => {
    try {
      const snap = await invokeDesktopCommand<NetworkSnapshot>('get_controller_network');
      set({ controllerNetwork: snap, prewarmEnabled: Boolean(snap.preferences.background_checks) });
      return snap;
    } catch {
      return null;
    }
  },

  syncDeviceCatalog: (deviceId, pin, apps, runningAppId) => {
    const lowerPin = pin.toLowerCase();
    set((s) => {
      const nextRunning = { ...s.runningAppIds };
      if (runningAppId > 0) nextRunning[deviceId] = runningAppId;
      else delete nextRunning[deviceId];
      return {
        fleet: s.fleet.map((card) =>
          card.device_id === deviceId || (lowerPin && card.ed25519_pubkey_hex.toLowerCase() === lowerPin)
            ? { ...card, apps }
            : card,
        ),
        runningAppIds: nextRunning,
      };
    });
  },

  refreshDynamicLocaleState: async () => {
    set((s) => ({
      lastProbeLabel:
        lastProbeKind === 'unchecked'
          ? tr('errors.notChecked')
          : lastProbeKind === 'error'
            ? tr('errors.network')
            : s.lastProbeLabel,
    }));
    if (hasTauriInternals() && get().ready) {
      await get().bootstrap();
    }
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
      if (generation === networkGeneration) {
        lastProbeKind = 'error';
        set({ lastProbeLabel: tr('errors.network') });
      }
    }
  },

  bootstrap: async () => {
    const generation = ++bootstrapGeneration;
    const wasReady = get().ready;
    ++networkGeneration;
    let paintedCache = false;
    if (!wasReady && hasTauriInternals()) {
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
    set((s) => {
      const nextDirty = wasReady
        ? pruneCommittedDirtyPatch(s.dirtyConfigPatch, data.host_config)
        : {};
      const peersSource =
        'easytier_peers' in nextDirty ? nextDirty.easytier_peers : data.host_config.easytier_peers;
      const baseFleet = paintedCache ? s.fleet : data.fleet.filter((c) => !c.is_self_host);
      return {
        ready: true,
        controllerReady: true,
        ipcEndpoint: data.ipc_endpoint,
        hostStatus: data.host_status,
        ...invitationResult(s, data.host_status),
        hostDiagnostics: data.host_diagnostics ?? null,
        hostConfig: data.host_config,
        dirtyConfigPatch: nextDirty,
        pairedClients: data.paired_clients,
        hostApps: data.host_apps,
        telemetry: data.telemetry,
        fleet: baseFleet,
        runningAppIds: paintedCache ? s.runningAppIds : data.running_app_ids ?? {},
        wolMacs: data.wol_macs ?? s.wolMacs,
        nodeProbeMetrics: { ...buildInitialProbeMap(data.fleet), ...s.nodeProbeMetrics },
        natDiagnostics: paintedCache && s.natDiagnostics ? s.natDiagnostics : data.nat_diagnostics,
        autostartStatus: data.autostart_status ?? s.autostartStatus,
        hostAudioDriver: data.host_audio_driver ?? s.hostAudioDriver,
        uriReport: validateEasyTierUrisLocal(String(peersSource ?? '')),
        ...restoreProfiles(data, s, savedDir || s.streamPreset.downloadDir),
        ...stageResult(data.stage_status, baseFleet),
      };
    });
    void get().refreshControllerAdapterSnapshot();
    if (!paintedCache) void get().refreshControllerNetwork(Boolean(data.p2p_prewarm));
  },

  pollHostRuntimeState: async () => {
    if (!hasTauriInternals() || !get().ready) return;
    const poll = ++hostPollGeneration;
    const sec = get().activeSection;
    const includeDiagnostics = sec === 'host' || sec === 'network' || sec === 'settings';
    try {
      const snap = await invokeDesktopCommand<HostRuntimePollPayload>('get_host_runtime_poll', {
        includeDiagnostics,
        include_diagnostics: includeDiagnostics,
      });
      if (poll < latestHostPoll) return;
      latestHostPoll = poll;
      set((s) => {
        const nextClients = snap.paired_clients ?? s.pairedClients;
        const nextHost = snap.host_status ?? s.hostStatus;
        const stagePatch = snap.stage_status ? stageResult(snap.stage_status, s.fleet) : {};
        return {
          hostStatus: nextHost,
          pairedClients: nextClients,
          hostDiagnostics: snap.host_diagnostics ?? s.hostDiagnostics,
          telemetry: snap.telemetry ?? s.telemetry,
          ...invitationResult(s, nextHost),
          ...stagePatch,
        };
      });
    } catch {
      // Ignore transient background poll errors
    }
  },

  ...createHostActionsSlice(set, get, api),
  ...createControllerActionsSlice(set, get, api),
}));

export function markProbeTimestampRecorded() {
  lastProbeKind = 'time';
}
