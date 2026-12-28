import { tr } from '@/i18n';
import type { StateCreator } from 'zustand';
import { hasMeshInvite, pairMeshInvitation } from '@/lib/meshInvitation';
import { pendingPreferences } from './controllerPreferences';
import {
  type ClipboardSyncResult,
  type EasyTierUriValidationReport,
  type FileTransferDispatchResult,
  type FleetDeviceCard,
  invokeDesktopCommand,
  type MeshProbeResponse,
  type PairRemoteHostResult,
  type PickedFileEntry,
  type RemoteTextResult,
  type StageSupervisorStatus,
  type WakeOnLanDispatchResult,
} from '@/lib/tauriBridge';
import { markProbeTimestampRecorded } from '@/store/useWorkbenchStore';
import {
  buildStageRequest,
  type CustomRemoteAppEntry,
  type StageLaunchTarget,
  type WorkbenchStore,
} from '@/store/workbenchTypes';

export type ControllerActionsSlice = Pick<
  WorkbenchStore,
  | 'validateBootstrapUris'
  | 'registerRemoteHost'
  | 'removeRemoteHost'
  | 'pairRemoteDevice'
  | 'probeMeshNodes'
  | 'pickTransferDirectory'
  | 'pickTransferFiles'
  | 'saveDeviceWolMac'
  | 'sendRemoteUtf8Text'
  | 'queueRemoteFileTransfer'
  | 'pushRemoteClipboard'
  | 'pullRemoteClipboard'
  | 'addCustomRemoteApp'
  | 'connectToRemoteDevice'
  | 'setKeepWorkbenchOpen'
  | 'focusStageSession'
  | 'disconnectStageSession'
  | 'cancelStageLaunch'
  | 'retryLastStageLaunch'
  | 'buildShortcutCommand'
  | 'sendWakeOnLan'
  | 'dismissSecurityBanner'
>;

export function stageResult(stageStatus: StageSupervisorStatus, fleet: FleetDeviceCard[]): Partial<WorkbenchStore> {
  const keepPatch = stageStatus.keep_workbench_open !== undefined
    ? { keepWorkbenchOpen: Boolean(stageStatus.keep_workbench_open) }
    : {};
  const target = stageStatus.phase === 'security_pin_rejected' ? stageStatus.pairing_target : null;
  if (!target) {
    const retry = stageStatus.phase === 'failed' && stageStatus.retry_target;
    const host = retry && fleet.find(d => d.paired && d.connectable && !d.is_self_host &&
      d.ed25519_pubkey_hex.toLowerCase() === retry[0].toLowerCase());
    return {
      stageStatus,
      ...keepPatch,
      lastFailedLaunch: host && retry ? {
        deviceId: host.device_id,
        displayName: host.display_name || host.endpoint,
        pinnedEd25519Hex: retry[0],
        appId: retry[1],
      } : null,
    };
  }
  const key = target.ed25519_pubkey_hex.toLowerCase();
  return {
    stageStatus,
    ...keepPatch,
    lastFailedLaunch: null,
    activeSection: 'controller',
    settingsTarget: null,
    fleetViewMode: 'cards',
    deviceSubView: { mode: 'none', deviceId: null },
    fleet: fleet.map(host => key && host.ed25519_pubkey_hex.toLowerCase() === key
      ? { ...host, paired: false, connectable: false, apps: [] } : host),
  };
}

async function runStageLaunch(
  set: (partial: Partial<WorkbenchStore> | ((state: WorkbenchStore) => Partial<WorkbenchStore> | WorkbenchStore)) => void,
  get: () => WorkbenchStore,
  target: StageLaunchTarget,
  buildRequest: () => ReturnType<typeof buildStageRequest>,
) {
  set({ launchingSession: target, lastFailedLaunch: null });
  try {
    await pendingPreferences();
    if (get().launchingSession !== target) return;
    const request = buildRequest();
    const stageStatus = await invokeDesktopCommand<StageSupervisorStatus>('launch_controller_stage', { request });
    set((state) => {
      const stillCurrent = state.launchingSession === target;
      const hasRetryableAlert = Boolean(stageStatus.security_alert_banner) && stageStatus.phase === 'failed';
      if (!stillCurrent) return state;
      return {
        ...stageResult(stageStatus, state.fleet),
        launchingSession: null,
        lastFailedLaunch: hasRetryableAlert ? target : null,
      };
    });
  } catch {
    set((state) => {
      if (state.launchingSession !== target) return state;
      return {
        launchingSession: null,
        lastFailedLaunch: target,
        stageStatus: {
          phase: 'failed',
          active_worker_pid: null,
          last_exit_code: -1,
          security_alert_banner: tr('connection.failed'),
          pairing_target: null,
          webview_destroyed_for_zero_ram: false,
        },
      };
    });
  }
}

export const createControllerActionsSlice: StateCreator<
  WorkbenchStore,
  [],
  [],
  ControllerActionsSlice
> = (set, get) => ({
  validateBootstrapUris: async (rawUris) => {
    const report = await invokeDesktopCommand<EasyTierUriValidationReport>('validate_easytier_uris', {
      rawUris,
    });
    return report;
  },

  registerRemoteHost: async (displayName, endpoint, ed25519PubkeyHex) => {
    await pendingPreferences();
    const card = await invokeDesktopCommand<FleetDeviceCard>('register_remote_host', {
      displayName,
      endpoint,
      ed25519PubkeyHex,
    });
    await get().bootstrap('changed');
    return card;
  },

  removeRemoteHost: async (deviceId) => {
    await pendingPreferences();
    const result = await invokeDesktopCommand<{ removed: boolean }>('remove_remote_host', { deviceId });
    if (!result?.removed) throw new Error(tr('advanced.saveFailed'));
    await get().bootstrap('changed');
  },

  pairRemoteDevice: async (deviceId, endpoint, pinCode, onProgress) => {
    await pendingPreferences();
    const pair = (address: string, key: string, meshOnly = false) =>
      invokeDesktopCommand<PairRemoteHostResult>('pair_remote_host', {
        deviceId, endpoint: address, pinCode: key, meshOnly,
      });
    const invite = hasMeshInvite(pinCode) ? pinCode : endpoint;
    const res = hasMeshInvite(invite)
      ? await pairMeshInvitation(get, invite, clean => pair(clean, clean, true), onProgress)
      : await pair(endpoint, pinCode);
    if (res.ok) await get().bootstrap('changed');
    return res;
  },

  probeMeshNodes: async (deviceId) => {
    const res = await invokeDesktopCommand<MeshProbeResponse>('probe_mesh_nodes', {
      deviceId: deviceId ?? null,
    }).catch((error): MeshProbeResponse => ({
      ok: false, note: String(error), nodes: [], probed_count: 0,
    }));
    if (res.note) return res;
    const nowLabel = new Date().toTimeString().slice(0, 8);
    markProbeTimestampRecorded();
    set((s) => {
      const nextMetrics = { ...s.nodeProbeMetrics };
      const rttById = new Map<string, number>();
      for (const m of res.nodes) {
        nextMetrics[m.device_id] = m;
        rttById.set(m.device_id, m.rtt_ms);
      }
      const nextFleet = s.fleet.map((f) =>
        rttById.has(f.device_id) ? { ...f, rtt_ms: rttById.get(f.device_id)! } : f,
      );
        return { nodeProbeMetrics: nextMetrics, fleet: nextFleet, lastProbeLabel: nowLabel, natDiagnostics: res.nat ?? s.natDiagnostics };
    });
    return res;
  },

  pickTransferDirectory: async (currentDir) =>
    invokeDesktopCommand<{ ok: boolean; cancelled: boolean; path: string }>(
      'pick_transfer_directory',
      { currentDir },
    ),

  pickTransferFiles: async () =>
    invokeDesktopCommand<PickedFileEntry[]>('pick_transfer_files'),

  saveDeviceWolMac: async (deviceId, macAddress) => {
    await invokeDesktopCommand('save_device_wol_mac', {
      deviceId,
      macAddress,
    });
    set((s) => ({ wolMacs: { ...s.wolMacs, [deviceId]: macAddress.trim() } }));
  },

  sendRemoteUtf8Text: (endpoint, text, pinnedHex) =>
    invokeDesktopCommand<RemoteTextResult>('send_remote_utf8_text', {
      endpoint,
      text,
      pinnedEd25519Hex: pinnedHex ?? null,
    }),

  queueRemoteFileTransfer: async (endpoint, fileName, sizeLabel, sourcePath, pinnedHex) => {
    const targetDir = get().streamPreset.downloadDir;
    return invokeDesktopCommand<FileTransferDispatchResult>('queue_remote_file_transfer', {
      endpoint,
      fileName,
      sizeLabel,
      targetDir,
      sourcePath: sourcePath ?? null,
      pinnedEd25519Hex: pinnedHex ?? null,
    });
  },

  pushRemoteClipboard: async (endpoint, text, pinnedHex) => {
    const res = await invokeDesktopCommand<ClipboardSyncResult>(
      'push_remote_clipboard',
      {
        endpoint,
        text,
        pinnedEd25519Hex: pinnedHex ?? null,
      },
    );
    return { ok: Boolean(res.ok), text: res.text ?? text, message: res.message, error: res.error };
  },

  pullRemoteClipboard: async (endpoint, pinnedHex) => {
    const res = await invokeDesktopCommand<ClipboardSyncResult>(
      'pull_remote_clipboard',
      {
        endpoint,
        pinnedEd25519Hex: pinnedHex ?? null,
      },
    );
    return { ok: Boolean(res.ok), text: String(res.text ?? ''), message: res.message, error: res.error };
  },

  addCustomRemoteApp: async (deviceId, pinnedEd25519Hex, title, cmd) => {
    const prevMap = get().customAppsByHost;
    const existing = prevMap[deviceId] ?? [];
    const device = get().fleet.find(item => item.device_id === deviceId);
    const used = device?.apps?.reduce((max, app) => Math.max(max, app.app_id), 100) ?? 100;
    const nextAppId = existing.reduce((max, item) => Math.max(max, item.appId), used) + 1;
    const entry: CustomRemoteAppEntry = { appId: nextAppId, title, cmd };
    const nextMap = { ...prevMap, [deviceId]: [...existing, entry] };
    const persistLocal = (map: Record<string, CustomRemoteAppEntry[]>) => {
      try {
        localStorage.setItem('vvremote-custom-remote-apps', JSON.stringify(map));
      } catch {
        // ignore
      }
    };
    persistLocal(nextMap);
    set({ customAppsByHost: nextMap });
    try {
      await invokeDesktopCommand('register_remote_custom_app', {
        deviceId,
        pinnedEd25519Hex,
        appId: entry.appId,
        title,
        cmd,
      });
    } catch (err) {
      const currentMap = get().customAppsByHost;
      const rolledBack = (currentMap[deviceId] ?? []).filter((item) => item.appId !== entry.appId);
      const nextRolledBackMap = { ...currentMap };
      if (rolledBack.length > 0) {
        nextRolledBackMap[deviceId] = rolledBack;
      } else {
        delete nextRolledBackMap[deviceId];
      }
      persistLocal(nextRolledBackMap);
      set({ customAppsByHost: nextRolledBackMap });
      throw err;
    }
  },

  connectToRemoteDevice: async (device, appId = 1) => {
    if (get().launchingSession) return;
    if (device.is_self_host) {
      await pendingPreferences();
      set({ activeSection: 'host', settingsTarget: null, deviceSubView: { mode: 'none', deviceId: null } });
      return;
    }
    const target: StageLaunchTarget = {
      deviceId: device.device_id,
      displayName: device.display_name || device.endpoint,
      pinnedEd25519Hex: device.paired ? device.ed25519_pubkey_hex : '',
      appId,
    };
    await runStageLaunch(set, get, target, () =>
      buildStageRequest(
        get().devicePresets[device.ed25519_pubkey_hex.toLowerCase()] ?? get().streamPreset,
        device.endpoint,
        device.paired ? device.ed25519_pubkey_hex : '',
        appId,
        device.hdr10_capable,
        device.route_badge,
      ),
    );
  },

  cancelStageLaunch: async () => {
    const launch = get().launchingSession;
    if (!launch || launch.cancelling) return;
    const cancelling = { ...launch, cancelling: true };
    set({ launchingSession: cancelling, lastFailedLaunch: null });
    try {
      const stageStatus = await invokeDesktopCommand<StageSupervisorStatus>('cancel_stage_launch');
      if (get().launchingSession === cancelling) {
        set({ ...stageResult(stageStatus, get().fleet), launchingSession: null });
      }
    } catch {
      if (get().launchingSession === cancelling) set({ launchingSession: null });
    }
  },

  retryLastStageLaunch: async () => {
    const last = get().lastFailedLaunch;
    if (!last || get().launchingSession) return;
    const current = get().fleet.find((device) =>
      last.pinnedEd25519Hex.length === 64 && device.paired && device.connectable && !device.is_self_host &&
      device.ed25519_pubkey_hex.toLowerCase() === last.pinnedEd25519Hex.toLowerCase());
    if (current) await get().connectToRemoteDevice(current, last.appId);
    else await get().dismissSecurityBanner();
  },

  setKeepWorkbenchOpen: async (keep) => {
    set({ keepWorkbenchOpen: keep });
    const stageStatus = await invokeDesktopCommand<StageSupervisorStatus>('set_keep_workbench_open', { enabled: keep });
    set(state => stageResult(stageStatus, state.fleet));
  },

  focusStageSession: async (sessionId) => {
    const stageStatus = await invokeDesktopCommand<StageSupervisorStatus>('focus_stage_session', {
      sessionId,
    });
    set(state => stageResult(stageStatus, state.fleet));
  },

  disconnectStageSession: async (sessionId) => {
    const stageStatus = await invokeDesktopCommand<StageSupervisorStatus>('disconnect_stage_session', {
      sessionId,
    });
    set(state => stageResult(stageStatus, state.fleet));
  },

  buildShortcutCommand: async (device, appId = 1) => {
    const cmd = await invokeDesktopCommand<string>('generate_direct_shortcut', {
      targetEndpoint: device.endpoint,
      pinnedServerEd25519Hex: device.ed25519_pubkey_hex,
      appId,
    });
    set({ shortcutPreview: cmd });
  },

  sendWakeOnLan: async (macAddress) =>
    invokeDesktopCommand<WakeOnLanDispatchResult>('send_wake_on_lan', {
      macAddress,
    }),

  dismissSecurityBanner: async () => {
    const stageStatus = await invokeDesktopCommand<StageSupervisorStatus>('dismiss_stage_security_banner');
    set({ stageStatus, lastFailedLaunch: null });
  },
});
