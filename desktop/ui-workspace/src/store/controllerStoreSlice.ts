import { tr } from '@/i18n';
export { stageResult } from './stageSessions';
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
  type WakeOnLanDispatchResult,
} from '@/lib/tauriBridge';
import { markProbeTimestampRecorded } from '@/store/useWorkbenchStore';
import {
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
  | 'buildShortcutCommand'
  | 'sendWakeOnLan'
>;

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
});
