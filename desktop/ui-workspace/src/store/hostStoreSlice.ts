import type { StateCreator } from 'zustand';
import { sharedRefresh } from './refresh';
import { tr } from '@/i18n';
import { VSP_PERM_ALL_DEFAULT } from '@/generated/vspConstants';
import {
  type ArmedPairingTicket,
  type AutostartStatus,
  type HostAudioDriverInstallResult,
  type HostPinSubmitResult,
  hasTauriInternals,
  invokeDesktopCommand,
  normalizeControllerPin,
  validateEasyTierUrisLocal,
} from '@/lib/tauriBridge';
import type { WorkbenchStore } from '@/store/workbenchTypes';

export type HostActionsSlice = Pick<
  WorkbenchStore,
  | 'ensureLocalHostDaemon'
  | 'toggleAutostart'
  | 'installHostVirtualAudioDriver'
  | 'captureLocalHostPreview'
  | 'toggleHostMasterSwitch'
  | 'stageConfigField'
  | 'resetDirtyConfig'
  | 'commitConfigPatch'
  | 'commitScopedConfigPatch'
  | 'armCpacePairing'
  | 'submitControllerPin'
  | 'renameClient'
  | 'updateClientPermissions'
  | 'revokePairedClient'
  | 'kickActiveRemoteClient'
  | 'togglePauseRemoteInput'
  | 'togglePrivacyCurtain'
  | 'saveHostApp'
  | 'deleteHostApp'
  | 'recoverVirtualDisplay'
>;

export const createHostActionsSlice: StateCreator<
  WorkbenchStore,
  [],
  [],
  HostActionsSlice
> = (set, get) => ({
  ensureLocalHostDaemon: sharedRefresh(async () => {
    const res = await invokeDesktopCommand<{ online: boolean }>('ensure_local_host_daemon');
    await get().bootstrap('changed');
    return Boolean(res.online);
  }),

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

  captureLocalHostPreview: sharedRefresh(async () => {
    const res = await invokeDesktopCommand<{ ok: boolean; data_uri?: string }>(
      'host_capture_preview',
      { maxWidth: 360, max_width: 360, maxHeight: 202, max_height: 202 },
    );
    const uri = res.ok && res.data_uri ? res.data_uri : null;
    if (uri) set({ localPreviewDataUri: uri });
    return uri;
  }),

  toggleHostMasterSwitch: async (enabled) => {
    await invokeDesktopCommand('host_set_enabled', { enabled });
    await get().bootstrap('changed');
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
    void get().pollHostRuntimeState('changed');
    void get().refreshControllerNetwork(get().prewarmEnabled);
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
    void get().pollHostRuntimeState('changed');
    void get().refreshControllerNetwork(get().prewarmEnabled);
  },

  armCpacePairing: async (highEntropyQr = true) => {
    const st = get();
    if (st.issuingInvitation) return;
    const deviceName = st.pairingDeviceName.trim();
    set({ issuingInvitation: true, invitationResult: null, pairingTicket: null });
    const port = st.hostStatus?.quic_bound_port || 47999;
    // On Windows the host resolves its current interface when arming a
    // ticket. A cached diagnostics address may predate a network change.
    const lanIp = st.hostStatus?.os_family === 'windows' ? '' : st.hostDiagnostics?.lan_ip ?? '';
    const hostHint =
      lanIp && lanIp !== '127.0.0.1'
        ? `${lanIp}:${port}`
        : st.hostStatus?.mapped_wan_endpoint || '';
    try {
      const ticket = await invokeDesktopCommand<ArmedPairingTicket>('host_arm_pairing', {
        highEntropyQr, high_entropy_qr: highEntropyQr, hostHint, host_hint: hostHint, deviceName,
      });
      if (!ticket.enrollment_uri || !ticket.ttl_seconds) {
        set({ invitationResult: 'error' });
        return;
      }
      set({ pairingTicket: { ...ticket, armedName: deviceName, expiresAt: Date.now() + ticket.ttl_seconds * 1000 } });
    } catch {
      set({ invitationResult: 'error' });
    } finally {
      set({ issuingInvitation: false });
    }
  },

  submitControllerPin: async (pin) => {
    const cleaned = normalizeControllerPin(pin);
    if (cleaned?.length !== 6) {
      return { ok: false, error: tr('errors.pin') };
    }
    const res = await invokeDesktopCommand<HostPinSubmitResult>(
      'host_submit_controller_pin',
      { pin: cleaned, deviceName: get().pairingDeviceName.trim() },
    );
    if (res.ok) void get().pollHostRuntimeState('changed');
    return res;
  },

  renameClient: async (ed25519Hex, name) => {
    const deviceName = name.trim();
    if (!deviceName || deviceName.length > 64) return false;
    try {
      const response = await invokeDesktopCommand<{ ok: boolean }>('host_rename_client', {
        ed25519PubkeyHex: ed25519Hex, ed25519_pubkey_hex: ed25519Hex, deviceName,
      });
      if (!response.ok) return false;
      set((s) => ({
        pairedClients: s.pairedClients.map(c =>
          c.ed25519_pubkey_hex === ed25519Hex ? { ...c, display_name: deviceName } : c),
      }));
      void get().pollHostRuntimeState('changed');
      return true;
    } catch { return false; }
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
    await get().bootstrap('changed');
  },

  togglePauseRemoteInput: async (paused) => {
    await invokeDesktopCommand('host_set_pause_input', { paused });
    set((s) => (s.hostStatus ? { hostStatus: { ...s.hostStatus, input_paused: paused } } : {}));
  },

  togglePrivacyCurtain: async (enabled) => {
    const result = await invokeDesktopCommand<{ accepted?: boolean; enabled: boolean }>('host_set_privacy_curtain', { enabled });
    if (result.accepted === false || result.enabled !== enabled) throw new Error(tr('host.curtainFailed'));
    if (!hasTauriInternals()) { await get().bootstrap('changed'); return; }
    await get().pollHostRuntimeState('changed');
    const pending = () => {
      const status = get().hostStatus;
      return status?.client_connected && status.privacy_curtain_active !== enabled;
    };
    if (pending()) {
      await new Promise(resolve => setTimeout(resolve, 400));
      await get().pollHostRuntimeState('changed');
      if (pending()) throw new Error(tr('host.curtainFailed'));
    }
  },

  saveHostApp: async (entry) => {
    await invokeDesktopCommand('host_save_app', { appEntry: entry, app_entry: entry });
    await get().bootstrap('changed');
  },

  deleteHostApp: async (id) => {
    await invokeDesktopCommand('host_delete_app', { id });
    await get().bootstrap('changed');
  },

  recoverVirtualDisplay: async (mode = 'golden_snapshot') => {
    const result = await invokeDesktopCommand<{ recovered: boolean }>('host_recover_virtual_display', { mode });
    if (hasTauriInternals()) await get().pollHostRuntimeState('changed');
    else await get().bootstrap('changed');
    if (!result?.recovered) throw new Error(tr('host.restoreFailed'));
  },
});
