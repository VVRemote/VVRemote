import { tr, openLanguageSettings } from '@/i18n';
import { create } from 'zustand';
import type { NetworkSnapshot } from '@/lib/networkPreferences';
import { toDisplayError } from '@/lib/uiErrors';
import { createProfileActions, pendingPreferences, restoreProfiles } from './controllerPreferences';
import { retainSnapshot, sanitizeBootstrapError, sanitizeBootstrapWarnings, sharedRefresh } from './refresh';
import {
  type FleetDeviceCard,
  hasTauriInternals,
  type HostRuntimePollPayload,
  invokeDesktopCommand,
  type WorkbenchBootstrapPayload,
} from '@/lib/tauriBridge';
import { createControllerActionsSlice } from '@/store/controllerStoreSlice';
import { createStageActions, stageResult } from './stageSessions';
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
  type SettingsTab,
  type StreamPresetState,
  type UiScalePreset,
  type WorkbenchSection,
  type WorkbenchStore,
} from '@/store/workbenchTypes';

export type {
  DeviceSubViewState,
  FleetViewMode,
  SettingsTab,
  StreamPresetState,
  UiScalePreset,
  WorkbenchSection,
};

let networkGeneration = 0;
let discovery: Promise<void> | undefined;
let syncedDuringPrewarm: Set<string> | undefined;
let bootstrapGeneration = 0;
let nextConfigRetryAt = 0;
let lastProbeKind: 'unchecked' | 'error' | 'time' = 'unchecked';

function mayPoll(s: WorkbenchStore) {
  return document.visibilityState === 'visible' && s.stageStatus?.active_worker_pid == null;
}

function reconcileFleet(previous: FleetDeviceCard[], next: FleetDeviceCard[]) {
  const cards = next.map((card, i) => previous[i] ? retainSnapshot(previous[i], card) : card);
  return cards.length === previous.length && cards.every((card, i) => card === previous[i])
    ? previous : cards;
}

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
  bootstrapping: false,
  bootstrapError: null,
  bootstrapWarnings: [],
  prewarmEnabled: false,
  controllerNetwork: null,
  activeSection: openLanguageSettings() ? 'settings' : 'controller',
  settingsTab: 'general',
  fleetViewMode: 'cards',
  deviceSubView: { mode: 'none', deviceId: null },
  sidebarCollapsed: false,
  theme: 'system',
  uiScale: 'auto',
  hostStatus: null,
  hostDiagnostics: null,
  hostConfig: {},
  dirtyConfigPatch: {},
  hostMutationPending: {},
  hostMutationError: null,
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
  keepWorkbenchOpen: false,
  pendingLaunches: [],
  stageCommandError: null,
  savingKeepWorkbenchOpen: false,
  lastFailedLaunch: null,
  autostartStatus: null,
  hostAudioDriver: null,
  pairingTicket: null,
  pairingDeviceName: '',
  issuingInvitation: false,
  invitationResult: null,
  streamPreset: { ...DEFAULT_STREAM_PRESET },
  devicePresets: {},
  deviceOverrides: {},
  deviceCapabilities: {},
  settingsTarget: null,
  settingsError: null,
  ...createProfileActions(set, get, api),
  shortcutPreview: null,
  customAppsByHost: {},

  setActiveSection: (activeSection) =>
    set({ activeSection, settingsTab: 'general', settingsTarget: null, deviceSubView: { mode: 'none', deviceId: null } }),
  setSettingsTab: (settingsTab) => set({ settingsTab }),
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
        set({ theme: previous, settingsError: toDisplayError(error, 'settings.saveFailed') });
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

  refreshControllerAdapterSnapshot: sharedRefresh(async () => {
    const before = get().controllerNetwork;
    const snap = await invokeDesktopCommand<NetworkSnapshot>('get_controller_network');
    // Saving network preferences while this read is pending wins over the read.
    if (get().controllerNetwork !== before) return get().controllerNetwork;
    const controllerNetwork = retainSnapshot(before, snap);
    const prewarmEnabled = Boolean(snap.preferences.background_checks);
    if (controllerNetwork !== before || get().prewarmEnabled !== prewarmEnabled) {
      set({ controllerNetwork, prewarmEnabled });
    }
    return controllerNetwork;
  }),

  syncDeviceCatalog: (deviceId, pin, apps, runningAppId) => {
    const lowerPin = pin.toLowerCase();
    set((s) => {
      const target = s.fleet.find(d => d.device_id === deviceId && d.paired && !d.is_self_host &&
        lowerPin && d.ed25519_pubkey_hex.toLowerCase() === lowerPin);
      if (!target) return s;
      // A successful manual refresh is authoritative even when its content did not change.
      syncedDuringPrewarm?.add(deviceId);
      const nextRunning = { ...s.runningAppIds };
      if (runningAppId > 0) nextRunning[deviceId] = runningAppId;
      else delete nextRunning[deviceId];
      return {
        fleet: reconcileFleet(s.fleet, s.fleet.map(card => card === target ? { ...card, apps } : card)),
        runningAppIds: retainSnapshot(s.runningAppIds, nextRunning),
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

  refreshControllerNetwork: async (enabled) => {
    // Timers and focus share discovery. A new configuration explicitly
    // supplies its prewarm choice and supersedes an old route immediately.
    if (enabled === undefined && discovery) return discovery;
    const generation = ++networkGeneration;
    if (enabled !== undefined && enabled !== get().prewarmEnabled) set({ prewarmEnabled: enabled });
    if (!hasTauriInternals() || !mayPoll(get())) return;
    const discover = async () => {
      const devices = await invokeDesktopCommand<FleetDeviceCard[]>('refresh_controller_fleet');
      if (generation !== networkGeneration) return;
      const fleet = reconcileFleet(get().fleet, devices.filter((card) => !card.is_self_host));
      if (fleet !== get().fleet) set({ fleet });
      if (!get().prewarmEnabled || !mayPoll(get())) return;
      const synced = new Set<string>();
      syncedDuringPrewarm = synced;
      try {
        const { prewarmPeers } = await import('./controllerPrewarm');
        if (!mayPoll(get())) return;
        await prewarmPeers(api, fleet, () => generation === networkGeneration, synced);
      } finally {
        if (syncedDuringPrewarm === synced) syncedDuringPrewarm = undefined;
      }
    };
    const task = discover().catch(() => {
      if (generation === networkGeneration) {
        lastProbeKind = 'error';
        set({ lastProbeLabel: tr('errors.network') });
      }
    }).finally(() => { if (discovery === task) discovery = undefined; });
    discovery = task;
    return task;
  },

  dismissBootstrapWarnings: () => set({ bootstrapWarnings: [] }),
  clearBootstrapError: () => set({ bootstrapError: null }),

  bootstrap: sharedRefresh(async (superseded) => {
    const generation = ++bootstrapGeneration;
    const wasReady = get().ready;
    ++networkGeneration;
    set({ bootstrapping: true });
    let paintedCache = false;
    if (!wasReady && hasTauriInternals()) {
      void invokeDesktopCommand<Pick<WorkbenchBootstrapPayload, 'fleet' | 'p2p_prewarm'>>('cached_controller_fleet')
        .then((cache) => {
          if (superseded() || generation !== bootstrapGeneration || get().ready) return;
          paintedCache = true;
          set({ controllerReady: true, fleet: cache.fleet.filter((c) => !c.is_self_host) });
          void get().refreshControllerNetwork(Boolean(cache.p2p_prewarm));
        })
        .catch(() => { /* The complete bootstrap can still populate the workbench. */ });
    }
    try {
      const preferences = pendingPreferences();
      await preferences;
      const data = await invokeDesktopCommand<WorkbenchBootstrapPayload>('get_workbench_bootstrap');
      if (superseded()) return;
      if (preferences !== pendingPreferences()) {
        // Keep optimistic edits made while the snapshot was being read.
        void get().bootstrap('changed');
        return;
      }
      const savedDir =
        String(data.default_download_dir ?? '').trim() ||
        String(data.host_config.vsp_file_transfer_dir ?? data.host_config.download_dir ?? '').trim() ||
        String(data.host_diagnostics?.download_dir ?? '').trim();
      const warnings = sanitizeBootstrapWarnings(data.bootstrap_warnings);
      set((s) => {
        const configAvailable = data.host_config.ipc_connected !== false;
        const clientsAvailable = data.host_status.ipc_connected !== false && data.host_status.clients_ready !== false;
        const nextDirty = !configAvailable ? s.dirtyConfigPatch : wasReady
          ? pruneCommittedDirtyPatch(s.dirtyConfigPatch, data.host_config)
          : {};
        const baseFleet = paintedCache ? s.fleet : data.fleet.filter((c) => !c.is_self_host);
        const status = s.stageStatus && (s.stageStatus.revision ?? 0) > (data.stage_status.revision ?? 0)
          ? s.stageStatus : data.stage_status;
        return {
          ready: true,
          controllerReady: true,
          bootstrapError: null,
          bootstrapWarnings: warnings,
          hostStatus: data.host_status,
          ...invitationResult(s, data.host_status),
          hostDiagnostics: data.host_diagnostics ?? null,
          hostConfig: configAvailable ? data.host_config : { ...s.hostConfig, ipc_connected: false },
          dirtyConfigPatch: nextDirty,
          pairedClients: clientsAvailable ? data.paired_clients : s.pairedClients,
          hostApps: data.host_status.ipc_connected === false ? s.hostApps : data.host_apps,
          telemetry: data.telemetry,
          fleet: baseFleet,
          runningAppIds: paintedCache ? s.runningAppIds : data.running_app_ids ?? {},
          wolMacs: data.wol_macs ?? s.wolMacs,
          nodeProbeMetrics: { ...buildInitialProbeMap(data.fleet), ...s.nodeProbeMetrics },
          natDiagnostics: paintedCache && s.natDiagnostics ? s.natDiagnostics : data.nat_diagnostics,
          autostartStatus:
            data.autostart_status === undefined ? s.autostartStatus : data.autostart_status,
          hostAudioDriver: data.host_audio_driver ?? s.hostAudioDriver,
          ...restoreProfiles(data, s, savedDir || s.streamPreset.downloadDir),
          keepWorkbenchOpen: data.controller_profiles?.keep_workbench_open ?? s.keepWorkbenchOpen,
          ...stageResult(status, baseFleet),
        };
      });
      if (mayPoll(get())) void get().refreshControllerAdapterSnapshot().catch(() => null);
      if (!paintedCache) void get().refreshControllerNetwork(Boolean(data.p2p_prewarm));
    } catch (error) {
      if (superseded() || generation !== bootstrapGeneration) return;
      set({ bootstrapError: sanitizeBootstrapError(error, tr('bootstrap.unknownError')) });
    } finally {
      if (!superseded() && generation === bootstrapGeneration) {
        set({ bootstrapping: false });
      }
    }
  }),

  pollHostRuntimeState: sharedRefresh(async (superseded) => {
    if (!hasTauriInternals() || !get().ready || !mayPoll(get())) return;
    const generation = bootstrapGeneration;
    const before = get();
    const sec = get().activeSection;
    const includeDiagnostics = sec === 'host' || sec === 'network' || sec === 'settings';
    try {
      const snap = await invokeDesktopCommand<HostRuntimePollPayload>('get_host_runtime_poll', {
        includeDiagnostics,
      });
      if (superseded() || generation !== bootstrapGeneration || get().hostConfig !== before.hostConfig) return;
      set((s) => {
        const nextHost = s.hostStatus === before.hostStatus
          ? retainSnapshot(s.hostStatus, snap.host_status ?? s.hostStatus) : s.hostStatus;
        const stage = s.stageStatus === before.stageStatus
          ? retainSnapshot(s.stageStatus, snap.stage_status ?? s.stageStatus) : s.stageStatus;
        const patch: Partial<WorkbenchStore> = {
          hostStatus: nextHost,
          pairedClients: s.pairedClients === before.pairedClients && nextHost?.ipc_connected !== false
            && nextHost?.clients_ready !== false
            ? retainSnapshot(s.pairedClients, snap.paired_clients ?? s.pairedClients) : s.pairedClients,
          hostDiagnostics: retainSnapshot(s.hostDiagnostics, snap.host_diagnostics ?? s.hostDiagnostics),
          telemetry: retainSnapshot(s.telemetry, snap.telemetry ?? s.telemetry),
          ...invitationResult(s, nextHost),
          ...(stage && stage !== s.stageStatus ? stageResult(stage, s.fleet, s.stageStatus) : {}),
        };
        return (Object.keys(patch) as (keyof WorkbenchStore)[]).some(k => patch[k] !== s[k]) ? patch : s;
      });
      // Recover settings once after a service restart, without treating an
      // offline default as a new user preference.
      const reconnected = before.hostStatus?.ipc_connected === false;
      const needsConfig = before.hostConfig.ipc_connected === false && Date.now() >= nextConfigRetryAt;
      if (!get().bootstrapping && snap.host_status?.ipc_connected && (reconnected || needsConfig)) {
        nextConfigRetryAt = Date.now() + 15_000;
        void get().bootstrap('changed');
      }
    } catch {
      // Ignore transient background poll errors
    }
  }),

  ...createHostActionsSlice(set, get, api),
  ...createControllerActionsSlice(set, get, api),
  ...createStageActions(set, get, api),
}));

export function markProbeTimestampRecorded() {
  lastProbeKind = 'time';
}
