import type { StateCreator } from 'zustand';
import { sharedRefresh } from './refresh';
import { queuePreference } from './controllerPreferences';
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

function formatHostMutationError(ipcConnected: boolean | undefined): string {
  return ipcConnected === false
    ? tr('host.serviceStopped')
    : tr('advanced.saveFailed');
}

export const createHostActionsSlice: StateCreator<
  WorkbenchStore,
  [],
  [],
  HostActionsSlice
> = (set, get) => {
  const runHostMutation = async <T>(key: string, action: () => Promise<T>, errorScope: 'shared' | 'local' = 'shared'): Promise<T> => {
    set((s) => ({
      hostMutationPending: { ...s.hostMutationPending, [key]: true },
      ...(errorScope === 'shared' && { hostMutationError: null }),
    }));
    try {
      return await action();
    } catch (err) {
      if (errorScope === 'shared') set((s) => ({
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
    ensureLocalHostDaemon: sharedRefresh(async () => {
      const res = await invokeDesktopCommand<{ online: boolean }>('ensure_local_host_daemon');
      if (res.online) set({ hostMutationError: null });
      await get().bootstrap('changed');
      return Boolean(res.online);
    }),

    toggleAutostart: (enabled) => queuePreference(async () => {
      const st = await invokeDesktopCommand<AutostartStatus>('set_autostart_enabled', { enabled });
      if (typeof st?.enabled !== 'boolean') throw new Error(tr('settings.startupFailed'));
      set({ autostartStatus: st });
      return st;
    }),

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
        { maxWidth: 360, maxHeight: 202 },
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
      })),

    resetDirtyConfig: () => set({ dirtyConfigPatch: {} }),

    commitConfigPatch: () => get().commitScopedConfigPatch(get().dirtyConfigPatch),

    commitScopedConfigPatch: async (patch, errorScope) => {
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
          return {
            hostConfig: updated,
            dirtyConfigPatch: remainingDirty,
          };
        });
        void get().pollHostRuntimeState('changed');
        void get().refreshControllerNetwork(get().prewarmEnabled);
      }, errorScope);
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
          highEntropyQr, hostHint, deviceName,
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
          ed25519PubkeyHex: ed25519Hex, deviceName,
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
          permissionsMask: mask,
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
        const result = await invokeDesktopCommand<{ revoked: boolean }>('host_revoke_client', {
          ed25519PubkeyHex: ed25519Hex,
        });
        if (!result?.revoked) throw new Error(tr('advanced.saveFailed'));
        set((s) => ({
          pairedClients: s.pairedClients.filter((c) => c.ed25519_pubkey_hex !== ed25519Hex),
        }));
      });
    },

    kickActiveRemoteClient: async () => {
      await runHostMutation('kickSession', async () => {
        const result = await invokeDesktopCommand<{ kicked: boolean }>('host_kick_active_session');
        if (!result?.kicked) throw new Error(tr('advanced.saveFailed'));
        await get().bootstrap('changed');
      });
    },

    togglePauseRemoteInput: async (paused) => {
      await runHostMutation('pauseInput', async () => {
        const result = await invokeDesktopCommand<{ paused: boolean }>('host_set_pause_input', { paused });
        if (result?.paused !== paused) throw new Error(tr('advanced.saveFailed'));
        set((s) => (s.hostStatus ? { hostStatus: { ...s.hostStatus, input_paused: paused } } : {}));
      });
    },

    togglePrivacyCurtain: async (enabled) => {
      await runHostMutation('privacyCurtain', async () => {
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
      });
    },

    saveHostApp: async (entry) => {
      await runHostMutation('saveApp', async () => {
        await invokeDesktopCommand('host_save_app', { appEntry: entry });
        await get().bootstrap('changed');
      });
    },

    deleteHostApp: async (id) => {
      await runHostMutation(`deleteApp:${id}`, async () => {
        const result = await invokeDesktopCommand<{ deleted: boolean }>('host_delete_app', { id });
        if (!result?.deleted) throw new Error(tr('advanced.saveFailed'));
        await get().bootstrap('changed');
      });
    },

    recoverVirtualDisplay: async (mode = 'golden_snapshot') => {
      await runHostMutation('recoverDisplay', async () => {
        const result = await invokeDesktopCommand<{ recovered: boolean }>('host_recover_virtual_display', { mode });
        if (hasTauriInternals()) await get().pollHostRuntimeState('changed');
        else await get().bootstrap('changed');
        if (!result?.recovered) throw new Error(tr('host.restoreFailed'));
      });
    },
  };
};
