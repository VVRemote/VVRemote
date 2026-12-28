import { tr } from '@/i18n';
import { VSP_CONNECT_ERR_SECURITY_PIN_REJECTED } from '@/generated/vspConstants';
import {
  invokeDesktopCommand, type FleetDeviceCard, type StageSessionEntry, type StageSupervisorStatus,
} from '@/lib/tauriBridge';
import { toDisplayError } from '@/lib/uiErrors';
import type { StateCreator } from 'zustand';
import { pendingPreferences, queuePreference } from './controllerPreferences';
import { buildStageRequest, type StageLaunchTarget, type WorkbenchStore } from './workbenchTypes';

export function matchesDevice(device: FleetDeviceCard, key: string) {
  return device.paired && !device.is_self_host && key.length === 64
    && device.ed25519_pubkey_hex.toLowerCase() === key.toLowerCase();
}

export function rejectedHost(status: StageSupervisorStatus | null) {
  return status?.last_exit_code === VSP_CONNECT_ERR_SECURITY_PIN_REJECTED
    ? status.pairing_target : null;
}

// An IPC launch completes when the worker starts. Continue to show a cancellable
// handshake from the supervisor, including after reopening the workbench.
export function stageLaunches(pending: StageLaunchTarget[], sessions: StageSessionEntry[], fleet: FleetDeviceCard[]) {
  const launches = pending.filter(item =>
    !sessions.some(s => s.host_pubkey_hex.toLowerCase() === item.pinnedEd25519Hex.toLowerCase()));
  for (const session of sessions) {
    if (session.phase !== 'handshaking') continue;
    const host = fleet.find(d => matchesDevice(d, session.host_pubkey_hex));
    launches.push({
      sessionId: session.session_id,
      pinnedEd25519Hex: session.host_pubkey_hex,
      appId: session.app_id,
      displayName: host?.display_name || session.target_endpoint,
      deviceId: host?.device_id ?? '',
      cancelling: pending.some(p => p.cancelling && p.pinnedEd25519Hex.toLowerCase() === session.host_pubkey_hex.toLowerCase()),
    });
  }
  return launches;
}

export function stageResult(
  stageStatus: StageSupervisorStatus, fleet: FleetDeviceCard[], current?: StageSupervisorStatus | null,
): Partial<WorkbenchStore> {
  // Two launch responses and a native lifecycle notification can arrive in
  // any order. Never restore a closed worker or an old pairing from a late one.
  if ((current?.revision ?? 0) > (stageStatus.revision ?? 0)) return {};
  const keepPatch = stageStatus.keep_workbench_open === undefined
    ? {} : { keepWorkbenchOpen: stageStatus.keep_workbench_open };
  const target = rejectedHost(stageStatus);
  if (!target) {
    const retry = stageStatus.security_alert_banner && stageStatus.phase !== 'security_pin_rejected'
      && stageStatus.last_exit_code !== VSP_CONNECT_ERR_SECURITY_PIN_REJECTED && stageStatus.retry_target;
    const host = retry && fleet.find(d => d.connectable && matchesDevice(d, retry[0]));
    return {
      stageStatus, ...keepPatch,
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
    stageStatus, ...keepPatch,
    lastFailedLaunch: null,
    activeSection: 'controller',
    settingsTarget: null,
    fleetViewMode: 'cards',
    deviceSubView: { mode: 'none', deviceId: null },
    fleet: fleet.map(host => key && host.ed25519_pubkey_hex.toLowerCase() === key
      ? { ...host, paired: false, connectable: false, apps: [] } : host),
  };
}

type StageActions = Pick<WorkbenchStore, 'connectToRemoteDevice' | 'cancelStageLaunch' | 'retryLastStageLaunch'
  | 'setKeepWorkbenchOpen' | 'focusStageSession' | 'disconnectStageSession' | 'dismissSecurityBanner'>;

export const createStageActions: StateCreator<WorkbenchStore, [], [], StageActions> = (set, get) => {
  const submitted = new WeakSet<StageLaunchTarget>();

  async function apply(command: () => Promise<StageSupervisorStatus>, saving = false) {
    set({ stageCommandError: null });
    try {
      const status = await command();
      set(s => stageResult(status, s.fleet, s.stageStatus));
    } catch (error) {
      set({ stageCommandError: toDisplayError(error, saving ? 'settings.saveFailed' : 'unknown') });
    }
  }

  return {
    connectToRemoteDevice: async (device, appId = 1) => {
      if (device.is_self_host) {
        await pendingPreferences();
        set({ activeSection: 'host', settingsTarget: null, deviceSubView: { mode: 'none', deviceId: null } });
        return;
      }
      const key = device.ed25519_pubkey_hex.toLowerCase();
      if (!matchesDevice(device, key) || get().pendingLaunches.some(p => p.pinnedEd25519Hex === key)) return;
      const existing = get().stageStatus?.active_sessions?.find(s => matchesDevice(device, s.host_pubkey_hex));
      if (existing) {
        if (existing.phase === 'streaming_zero_webview') await get().focusStageSession(existing.session_id);
        return;
      }
      const target: StageLaunchTarget = {
        deviceId: device.device_id, displayName: device.display_name || device.endpoint,
        pinnedEd25519Hex: key, appId,
      };
      set(s => ({ pendingLaunches: [...s.pendingLaunches, target], stageCommandError: null }));
      try {
        await pendingPreferences();
        if (!get().pendingLaunches.includes(target)) return;
        const request = buildStageRequest(get().devicePresets[key] ?? get().streamPreset,
          device.endpoint, key, appId, device.hdr10_capable, device.route_badge);
        submitted.add(target);
        const status = await invokeDesktopCommand<StageSupervisorStatus>('launch_controller_stage', { request });
        set(s => {
          if (!s.pendingLaunches.includes(target)) return s;
          const result = stageResult(status, s.fleet, s.stageStatus);
          if (result.stageStatus && status.phase === 'failed' && status.security_alert_banner && !status.retry_target) {
            result.lastFailedLaunch = target;
          }
          return { ...result, pendingLaunches: s.pendingLaunches.filter(item => item !== target) };
        });
      } catch {
        set(s => {
          if (!s.pendingLaunches.includes(target)) return s;
          const pendingLaunches = s.pendingLaunches.filter(item => item !== target);
          if (rejectedHost(s.stageStatus)) return { pendingLaunches, stageCommandError: { message: tr('connection.failed') } };
          return {
            pendingLaunches,
            lastFailedLaunch: target,
            stageStatus: {
              active_worker_pid: null, webview_destroyed_for_zero_ram: false, ...s.stageStatus,
              phase: s.stageStatus?.active_sessions?.length ? s.stageStatus.phase : 'failed',
              last_exit_code: -1, security_alert_banner: tr('connection.failed'),
              pairing_target: null, retry_target: [key, appId],
            },
          };
        });
      }
    },

    cancelStageLaunch: async (launch) => {
      const key = launch.pinnedEd25519Hex.toLowerCase();
      const pending = get().pendingLaunches.find(item => item.pinnedEd25519Hex === key);
      if (pending?.cancelling || (!launch.sessionId && pending !== launch)) return;
      if (!launch.sessionId && !submitted.has(launch)) {
        // The launch is still waiting for preference writes, with no native slot.
        set(s => ({ pendingLaunches: s.pendingLaunches.filter(item => item !== launch) }));
        return;
      }
      // Until the native reservation is visible we can only address the host
      // by its pin. Once visible, use the exact ID so a retry is never stopped.
      const cancelling = { ...launch, pinnedEd25519Hex: key, cancelling: true };
      set(s => ({ pendingLaunches: [...s.pendingLaunches.filter(item => item !== pending), cancelling] }));
      await apply(() => invokeDesktopCommand('cancel_stage_launch', { sessionId: launch.sessionId ?? key }));
      set(s => ({ pendingLaunches: s.pendingLaunches.filter(item => item !== cancelling) }));
    },

    retryLastStageLaunch: async () => {
      const last = get().lastFailedLaunch;
      if (!last) return;
      const current = get().fleet.find(d => d.connectable && matchesDevice(d, last.pinnedEd25519Hex));
      if (current) await get().connectToRemoteDevice(current, last.appId);
      else await get().dismissSecurityBanner();
    },

    setKeepWorkbenchOpen: async (enabled) => {
      if (get().savingKeepWorkbenchOpen || enabled === get().keepWorkbenchOpen) return;
      set({ savingKeepWorkbenchOpen: true });
      await queuePreference(() => apply(() => invokeDesktopCommand('set_keep_workbench_open', { enabled }), true));
      set({ savingKeepWorkbenchOpen: false });
    },
    focusStageSession: sessionId => apply(() => invokeDesktopCommand('focus_stage_session', { sessionId })),
    disconnectStageSession: sessionId => apply(() => invokeDesktopCommand('disconnect_stage_session', { sessionId })),
    dismissSecurityBanner: () => apply(() => invokeDesktopCommand('dismiss_stage_security_banner')),
  };
};
