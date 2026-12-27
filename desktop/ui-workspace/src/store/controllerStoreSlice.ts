import type { StateCreator } from 'zustand';
import { hasMeshInvite, pairMeshInvitation } from '@/lib/meshInvitation';
import { pendingPreferences } from './controllerPreferences';
import {
  type EasyTierUriValidationReport,
  type FileTransferDispatchResult,
  type FleetDeviceCard,
  hasTauriInternals,
  invokeDesktopCommand,
  type MeshProbeResponse,
  type PickedFileEntry,
  type StageSupervisorStatus,
  type WakeOnLanDispatchResult,
} from '@/lib/tauriBridge';
import { markProbeTimestampRecorded } from '@/store/useWorkbenchStore';
import {
  buildStageRequest,
  type CustomRemoteAppEntry,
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
  | 'connectManualEndpoint'
  | 'buildShortcutCommand'
  | 'sendWakeOnLan'
  | 'dismissSecurityBanner'
  | 'minimizeWorkbenchWindow'
  | 'releaseWebviewToZeroRamTray'
>;

export function stageResult(stageStatus: StageSupervisorStatus, fleet: FleetDeviceCard[]): Partial<WorkbenchStore> {
  const target = stageStatus.phase === 'security_pin_rejected' ? stageStatus.pairing_target : null;
  if (!target) return { stageStatus };
  const key = target.ed25519_pubkey_hex.toLowerCase();
  return {
    stageStatus,
    activeSection: 'controller',
    settingsTarget: null,
    fleetViewMode: 'cards',
    deviceSubView: { mode: 'none', deviceId: null },
    fleet: fleet.map(host => key && host.ed25519_pubkey_hex.toLowerCase() === key
      ? { ...host, paired: false, connectable: false, apps: [] } : host),
  };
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
      raw_uris: rawUris,
    });
    set({ uriReport: report });
    return report;
  },

  registerRemoteHost: async (displayName, endpoint, ed25519PubkeyHex) => {
    await pendingPreferences();
    const card = await invokeDesktopCommand<FleetDeviceCard>('register_remote_host', {
      displayName,
      display_name: displayName,
      endpoint,
      ed25519PubkeyHex,
      ed25519_pubkey_hex: ed25519PubkeyHex,
    });
    await get().bootstrap('changed');
    return card;
  },

  removeRemoteHost: async (deviceId) => {
    await pendingPreferences();
    await invokeDesktopCommand('remove_remote_host', { deviceId, device_id: deviceId });
    await get().bootstrap('changed');
  },

  pairRemoteDevice: async (deviceId, endpoint, pinCode) => {
    await pendingPreferences();
    const pair = (address: string, key: string, meshOnly = false) =>
      invokeDesktopCommand<{ ok: boolean; message: string }>('pair_remote_host', {
        deviceId, device_id: deviceId, endpoint: address, pinCode: key, pin_code: key, meshOnly,
      });
    const invite = hasMeshInvite(pinCode) ? pinCode : endpoint;
    const res = hasMeshInvite(invite)
      ? await pairMeshInvitation(get, invite, clean => pair(clean, clean, true))
      : await pair(endpoint, pinCode);
    if (res.ok) await get().bootstrap('changed');
    return res;
  },

  probeMeshNodes: async (deviceId) => {
    const res = await invokeDesktopCommand<MeshProbeResponse>('probe_mesh_nodes', {
      deviceId: deviceId ?? null,
      device_id: deviceId ?? null,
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
      { currentDir, current_dir: currentDir },
    ),

  pickTransferFiles: async () =>
    invokeDesktopCommand<PickedFileEntry[]>('pick_transfer_files'),

  saveDeviceWolMac: async (deviceId, macAddress) => {
    await invokeDesktopCommand('save_device_wol_mac', {
      deviceId,
      device_id: deviceId,
      macAddress,
      mac_address: macAddress,
    });
    set((s) => ({ wolMacs: { ...s.wolMacs, [deviceId]: macAddress.trim() } }));
  },

  sendRemoteUtf8Text: async (endpoint, text, pinnedHex) => {
    const res = await invokeDesktopCommand<{ ok: boolean }>('send_remote_utf8_text', {
      endpoint,
      text,
      pinnedEd25519Hex: pinnedHex ?? null,
      pinned_ed25519_hex: pinnedHex ?? null,
    });
    return Boolean(res.ok);
  },

  queueRemoteFileTransfer: async (endpoint, fileName, sizeLabel, sourcePath, pinnedHex) => {
    const targetDir = get().streamPreset.downloadDir;
    return invokeDesktopCommand<FileTransferDispatchResult>('queue_remote_file_transfer', {
      endpoint,
      fileName,
      file_name: fileName,
      sizeLabel,
      size_label: sizeLabel,
      targetDir,
      target_dir: targetDir,
      sourcePath: sourcePath ?? null,
      source_path: sourcePath ?? null,
      pinnedEd25519Hex: pinnedHex ?? null,
      pinned_ed25519_hex: pinnedHex ?? null,
    });
  },

  pushRemoteClipboard: async (endpoint, text, pinnedHex) => {
    const res = await invokeDesktopCommand<{ ok: boolean; text?: string; message?: string }>(
      'push_remote_clipboard',
      {
        endpoint,
        text,
        pinnedEd25519Hex: pinnedHex ?? null,
        pinned_ed25519_hex: pinnedHex ?? null,
      },
    );
    return { ok: Boolean(res.ok), text: res.text ?? text, message: res.message };
  },

  pullRemoteClipboard: async (endpoint, pinnedHex) => {
    const res = await invokeDesktopCommand<{ ok: boolean; text?: string; message?: string }>(
      'pull_remote_clipboard',
      {
        endpoint,
        pinnedEd25519Hex: pinnedHex ?? null,
        pinned_ed25519_hex: pinnedHex ?? null,
      },
    );
    return { ok: Boolean(res.ok), text: String(res.text ?? ''), message: res.message };
  },

  addCustomRemoteApp: async (deviceId, endpoint, title, cmd) => {
    const prevMap = get().customAppsByHost;
    const existing = prevMap[deviceId] ?? [];
    const nextAppId = existing.reduce((max, item) => Math.max(max, item.appId), 100) + 1;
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
        device_id: deviceId,
        endpoint,
        appId: entry.appId,
        app_id: entry.appId,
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
    await pendingPreferences();
    if (device.is_self_host) {
      set({ activeSection: 'host', settingsTarget: null, deviceSubView: { mode: 'none', deviceId: null } });
      return;
    }
    const request = buildStageRequest(
      get().devicePresets[device.ed25519_pubkey_hex.toLowerCase()] ?? get().streamPreset,
      device.endpoint,
      device.paired ? device.ed25519_pubkey_hex : '',
      appId,
      device.hdr10_capable,
      device.route_badge,
    );
    const stageStatus = await invokeDesktopCommand<StageSupervisorStatus>('launch_controller_stage', { request });
    set(state => stageResult(stageStatus, state.fleet));
  },

  connectManualEndpoint: async (endpoint, pinnedEd25519Hex) => {
    await pendingPreferences();
    const request = buildStageRequest(get().devicePresets[pinnedEd25519Hex.toLowerCase()] ?? get().streamPreset,
      endpoint, pinnedEd25519Hex, 1);
    const stageStatus = await invokeDesktopCommand<StageSupervisorStatus>('launch_controller_stage', { request });
    set(state => stageResult(stageStatus, state.fleet));
  },

  buildShortcutCommand: async (device, appId = 1) => {
    const cmd = await invokeDesktopCommand<string>('generate_direct_shortcut', {
      targetEndpoint: device.endpoint,
      target_endpoint: device.endpoint,
      pinnedServerEd25519Hex: device.ed25519_pubkey_hex,
      pinned_server_ed25519_hex: device.ed25519_pubkey_hex,
      appId,
      app_id: appId,
    });
    set({ shortcutPreview: cmd });
  },

  sendWakeOnLan: async (macAddress) =>
    invokeDesktopCommand<WakeOnLanDispatchResult>('send_wake_on_lan', {
      macAddress,
      mac_address: macAddress,
    }),

  dismissSecurityBanner: async () => {
    const stageStatus = await invokeDesktopCommand<StageSupervisorStatus>('dismiss_stage_security_banner');
    set({ stageStatus });
  },

  minimizeWorkbenchWindow: async () => {
    if (hasTauriInternals()) {
      const { getCurrentWindow } = await import('@tauri-apps/api/window');
      await getCurrentWindow().minimize();
    }
  },

  releaseWebviewToZeroRamTray: async () => {
    await invokeDesktopCommand('hide_workbench_to_zero_ram_tray');
  },
});
