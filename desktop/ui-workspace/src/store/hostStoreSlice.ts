import type { StateCreator } from 'zustand';
import { sharedRefresh } from './refresh';
import { tr } from '@/i18n';
import { VSP_PERM_ALL_DEFAULT } from '@/generated/vspConstants';
import {
  type ArmedPairingTicket,
  type AutostartStatus,
  type HostAudioDriverInstallResult,
  type HostPinSubmitResult,
  invokeDesktopCommand,
  normalizeControllerPin,
  validateEasyTierUrisLocal,
} from '@/lib/tauriBridge';
import type { WorkbenchStore } from '@/store/workbenchTypes';

export type HostActionsSlice = Pick<
  WorkbenchStore,
  | 'clearHostMutationError'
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

function formatHostMutationError(ipcConnected: boolean | undefined): string {
  return ipcConnected === false
    ? tr('host.serviceStopped')
    : tr('stream.saveFailure', tr('host.serviceStopped'));
}

export const createHostActionsSlice: StateCreator<
  WorkbenchStore,
  [],
  [],
  HostActionsSlice
> = (set, get) => {
  const runHostMutation = async <T>(key: string, action: () => Promise<T>): Promise<T> => {
    set((s) => ({
      hostMutationPending: { ...s.hostMutationPending, [key]: true },
      hostMutationError: null,
    }));
    try {
      return await action();
    } catch (err) {
      set((s) => ({
        hostMutationError: formatHostMutationError(s.hostStatus?.ipc_connected),
      }));
      throw err;
    } finally {
      set((s) => {
        const nextPending = { ...s.hostMutationPending };
        delete nextPending[key];
        return { hostMutationPending: nextPending };
      });
    }
  };

  return {
    clearHostMutationError: () => set({ hostMutationError: null }),

    ensureLocalHostDaemon: sharedRefresh(async () => {
      const res = await invokeDesktopCommand<{ online: boolean }>('ensure_local_host_daemon');
      if (res.online) set({ hostMutationError: null });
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
      await runHostMutation('masterSwitch', async () => {
        await invokeDesktopCommand('host_set_enabled', { enabled });
        await get().bootstrap('changed');
      });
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
      const submitted = { ...get().dirtyConfigPatch };
      const keys = Object.keys(submitted);
      if (keys.length === 0) return;
      await runHostMutation('saveConfig', async () => {
        const updated = await invokeDesktopCommand<Record<string, unknown>>('host_save_config', {
          patch: submitted,
        });
        set((s) => {
          const remainingDirty = { ...s.dirtyConfigPatch };
          for (const k of keys) {
            if (Object.is(remainingDirty[k], submitted[k])) {
              delete remainingDirty[k];
            }
          }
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
      });
    },

    commitScopedConfigPatch: async (patch) => {
      const submitted = { ...patch };
      const keys = Object.keys(submitted);
      if (keys.length === 0) return;
      await runHostMutation('saveConfig', async () => {
        const updated = await invokeDesktopCommand<Record<string, unknown>>('host_save_config', {
          patch: submitted,
        });
        set((s) => {
          const remainingDirty = { ...s.dirtyConfigPatch };
          for (const k of keys) {
            if (Object.is(remainingDirty[k], submitted[k])) {
              delete remainingDirty[k];
            }
          }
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
      });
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
      await runHostMutation(`perm:${ed25519Hex}`, async () => {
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
      });
    },

    revokePairedClient: async (ed25519Hex) => {
      await runHostMutation(`revoke:${ed25519Hex}`, async () => {
        await invokeDesktopCommand('host_revoke_client', {
          ed25519PubkeyHex: ed25519Hex,
          ed25519_pubkey_hex: ed25519Hex,
        });
        set((s) => ({
          pairedClients: s.pairedClients.filter((c) => c.ed25519_pubkey_hex !== ed25519Hex),
        }));
      });
    },

    kickActiveRemoteClient: async () => {
      await runHostMutation('kickSession', async () => {
        await invokeDesktopCommand('host_kick_active_session');
        await get().bootstrap('changed');
      });
    },

    togglePauseRemoteInput: async (paused) => {
      await runHostMutation('pauseInput', async () => {
        await invokeDesktopCommand('host_set_pause_input', { paused });
        set((s) => (s.hostStatus ? { hostStatus: { ...s.hostStatus, input_paused: paused } } : {}));
      });
    },

    togglePrivacyCurtain: async (enabled) => {
      await runHostMutation('privacyCurtain', async () => {
        await invokeDesktopCommand('host_set_privacy_curtain', { enabled });
        set((s) =>
          s.hostStatus ? { hostStatus: { ...s.hostStatus, privacy_curtain_active: enabled } } : {},
        );
      });
    },

    saveHostApp: async (entry) => {
      await runHostMutation('saveApp', async () => {
        await invokeDesktopCommand('host_save_app', { appEntry: entry, app_entry: entry });
        await get().bootstrap('changed');
      });
    },

    deleteHostApp: async (id) => {
      await runHostMutation(`deleteApp:${id}`, async () => {
        await invokeDesktopCommand('host_delete_app', { id });
        await get().bootstrap('changed');
      });
    },

    recoverVirtualDisplay: async (mode = 'golden_snapshot') => {
      await runHostMutation('recoverDisplay', async () => {
        await invokeDesktopCommand('host_recover_virtual_display', { mode });
        void get().pollHostRuntimeState('changed');
      });
    },
  };
};
