import {
  VSP_CONNECT_ERR_SECURITY_PIN_REJECTED,
  VSP_CONNECT_ERR_SELF_LOOPBACK,
} from '@/generated/vspConstants';
import { tr } from '@/i18n';
import type { StageLaunchRequest, StageSessionEntry, StageSupervisorStatus } from '@/lib/tauriBridge';
import { LOCAL_MOCK_HOST_FP } from '@/lib/tauriMockFixture';

let nextMockSessionSeq = 1;

export function handleMockStageCommand(
  cmd: string,
  args: Record<string, unknown>,
  status: StageSupervisorStatus,
): StageSupervisorStatus | null {
  const sessions: StageSessionEntry[] = [...(status.active_sessions ?? [])];
  const keepOpen = Boolean(status.keep_workbench_open);

  if (cmd === 'set_keep_workbench_open') {
    const enabled = Boolean(args.enabled);
    return { ...status, keep_workbench_open: enabled };
  }

  if (cmd === 'focus_stage_session') {
    return { ...status, active_sessions: sessions };
  }

  if (cmd === 'dismiss_stage_security_banner') {
    return { ...status, security_alert_banner: null, pairing_target: null, retry_target: null,
      phase: sessions.length ? status.phase : 'idle' };
  }

  if (cmd === 'disconnect_stage_session' || cmd === 'cancel_stage_launch') {
    const target = String(args.sessionId ?? '').trim().toLowerCase();
    const cancel = cmd === 'cancel_stage_launch';
    if (!target && !cancel) return status;
    const session = [...sessions].reverse().find(s => (!target || s.session_id.toLowerCase() === target
      || s.host_pubkey_hex.toLowerCase() === target) && (!cancel || s.phase === 'handshaking'));
    if (!session) return status;
    const remaining = sessions.filter(s => s !== session);
    return {
      ...status,
      active_sessions: remaining,
      active_worker_pid: remaining[0]?.pid ?? null,
      phase: remaining.some(s => s.phase === 'streaming_zero_webview') ? 'streaming_zero_webview'
        : remaining.length ? 'handshaking' : cancel ? 'idle' : 'exited_cleanly',
      last_exit_code: 0,
      security_alert_banner: null,
    };
  }

  if (cmd !== 'launch_controller_stage') return null;

  const req = args.request as StageLaunchRequest;
  const key = req.pinned_server_ed25519_hex.toLowerCase();
  if (key === LOCAL_MOCK_HOST_FP.toLowerCase()) {
    return {
      ...status,
      phase: sessions.length > 0 ? 'streaming_zero_webview' : 'self_loopback_blocked',
      active_worker_pid: sessions[0]?.pid ?? null,
      last_exit_code: VSP_CONNECT_ERR_SELF_LOOPBACK,
      security_alert_banner: tr('errors.loopback'),
      webview_destroyed_for_zero_ram: false,
      active_sessions: sessions,
    };
  }
  if (key.length !== 64) {
    return {
      ...status,
      phase: sessions.length > 0 ? 'streaming_zero_webview' : 'security_pin_rejected',
      active_worker_pid: sessions[0]?.pid ?? null,
      last_exit_code: VSP_CONNECT_ERR_SECURITY_PIN_REJECTED,
      security_alert_banner: tr('errors.pairingRequired'),
      webview_destroyed_for_zero_ram: false,
      active_sessions: sessions,
    };
  }
  const existing = sessions.find((s) => s.host_pubkey_hex.toLowerCase() === key);
  if (existing) {
    return {
      ...status,
      phase: 'streaming_zero_webview',
      active_worker_pid: existing.pid,
      last_exit_code: 0,
      security_alert_banner: null,
      active_sessions: sessions,
    };
  }
  const seq = nextMockSessionSeq++;
  const entry: StageSessionEntry = {
    session_id: `mock-stage-${seq}`,
    host_pubkey_hex: key,
    target_endpoint: req.target_endpoint,
    app_id: req.app_id,
    pid: 20000 + seq,
    phase: 'streaming_zero_webview',
  };
  const nextSessions = [...sessions, entry];
  return {
    phase: 'streaming_zero_webview',
    active_worker_pid: nextSessions[0].pid,
    last_exit_code: 0,
    security_alert_banner: null,
    webview_destroyed_for_zero_ram: !keepOpen,
    active_sessions: nextSessions,
    keep_workbench_open: keepOpen,
  };
}
