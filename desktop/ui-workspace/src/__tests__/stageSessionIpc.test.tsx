import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { emit } from '@tauri-apps/api/event';
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ControllerWorkbenchView } from '@/features/controller/ControllerWorkbenchView';
import { StageStatusBanner } from '@/features/controller/StageStatusBanner';
import { tr } from '@/i18n';
import type { FleetDeviceCard, StageLaunchRequest, StageSessionEntry, StageSupervisorStatus } from '@/lib/tauriBridge';
import { initialMockBootstrap as fixture } from '@/lib/tauriMockFixture';
import { useRuntimeSync } from '@/store/useRuntimeSync';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

const [hostA, hostB] = fixture.fleet;
const state = store.getState;
const card = (host: FleetDeviceCard) => within(screen.getByRole('article', { name: host.display_name }));
const entry = (host: FleetDeviceCard, id: string, ready = true): StageSessionEntry => ({
  session_id: id, host_pubkey_hex: host.ed25519_pubkey_hex, target_endpoint: host.endpoint,
  app_id: 1, pid: id === 'a' ? 123 : 456, phase: ready ? 'streaming_zero_webview' : 'handshaking',
});
const snapshot = (revision: number, ...sessions: StageSessionEntry[]): StageSupervisorStatus => ({
  ...fixture.stage_status, revision, active_sessions: sessions, active_worker_pid: sessions[0]?.pid ?? null,
  phase: sessions.some(s => s.phase === 'streaming_zero_webview') ? 'streaming_zero_webview'
    : sessions.length ? 'handshaking' : 'exited_cleanly',
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}

beforeEach(() => {
  store.setState({ ready: true, controllerReady: true, fleet: [hostA, hostB], stageStatus: snapshot(0) });
});

afterEach(async () => {
  cleanup();
  await vi.dynamicImportSettled();
  clearMocks();
  Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
  Reflect.deleteProperty(window, '__TAURI_EVENT_PLUGIN_INTERNALS__');
  store.setState(store.getInitialState(), true);
});

describe('native multi-session lifecycle', () => {
  it('accepts a second host before launch returns, cancels only its handshake and ignores a stale first response', async () => {
    const first = deferred<StageSupervisorStatus>();
    const a = entry(hostA, 'a', false);
    const b = entry(hostB, 'b', false);
    const commands = vi.fn((cmd: string, args: unknown) => {
      if (cmd === 'launch_controller_stage') {
        const request = (args as {request: StageLaunchRequest}).request;
        return request.pinned_server_ed25519_hex === a.host_pubkey_hex ? first.promise : snapshot(2, a, b);
      }
      if (cmd === 'cancel_stage_launch') return snapshot(3, a);
    });
    mockIPC(commands);
    render(<><StageStatusBanner /><ControllerWorkbenchView /></>);
    fireEvent.click(card(hostA).getByRole('button', { name: tr('nav.openDesktop') }));
    expect(card(hostA).getByRole('button', { name: tr('connection.connecting') })).toBeDisabled();
    await state().connectToRemoteDevice({ ...hostA, ed25519_pubkey_hex: a.host_pubkey_hex.toUpperCase() }, 2);
    fireEvent.click(card(hostB).getByRole('button', { name: tr('nav.openDesktop') }));
    await waitFor(() => expect(state().stageStatus?.revision).toBe(2));
    expect(commands.mock.calls.filter(([name]) => name === 'launch_controller_stage')).toHaveLength(2);
    expect(screen.getAllByRole('button', { name: tr('connection.cancel') })).toHaveLength(2);
    expect(screen.queryByText(tr('connection.streaming'))).toBeNull();
    fireEvent.click(within(screen.getByRole('group', { name: hostB.display_name }))
      .getByRole('button', { name: tr('connection.cancel') }));
    await waitFor(() => expect(commands).toHaveBeenCalledWith('cancel_stage_launch', { sessionId: 'b' }));
    expect(card(hostB).getByRole('button', { name: tr('nav.openDesktop') })).toBeEnabled();
    await act(async () => { first.resolve(snapshot(1, a)); });
    expect(state().pendingLaunches).toHaveLength(0);
    expect(state().stageStatus).toEqual(snapshot(3, a));
    expect(screen.getByText(tr('connection.connectingTo', hostA.display_name))).toBeVisible();
  });

  it('keeps the latest ready and exit notifications when the workbench is already reading a snapshot', async () => {
    const a = entry(hostA, 'a');
    const b = entry(hostB, 'b');
    store.setState({ stageStatus: snapshot(2, a, { ...b, phase: 'handshaking' }) });
    const old = deferred<typeof fixture>();
    let reads = 0;
    mockIPC(cmd => {
      if (cmd === 'get_workbench_bootstrap') {
        ++reads;
        return reads === 1 ? old.promise : { ...fixture, stage_status: snapshot(4, b) };
      }
      if (cmd === 'get_app_update_download_status') return { active: false };
    }, { shouldMockEvents: true });
    renderHook(useRuntimeSync);
    render(<><StageStatusBanner /><ControllerWorkbenchView /></>);
    await act(async () => { await vi.dynamicImportSettled(); });
    await act(async () => { await emit('vvremote://sync', 'bootstrap'); });
    await waitFor(() => expect(reads).toBe(1));
    await act(async () => {
      await emit('vvremote://sync', 'bootstrap');
      old.resolve({ ...fixture, stage_status: snapshot(3, a, b) });
      await state().bootstrap();
    });
    expect(reads).toBe(2);
    expect(screen.queryByTestId('active-session-a')).toBeNull();
    expect(screen.getByTestId('active-session-b')).toBeVisible();
    expect(screen.queryByRole('button', { name: tr('connection.cancel') })).toBeNull();
  });

  it.each(['cards', 'compact'] as const)('uses the paired key after an address change in %s', async fleetViewMode => {
    const a = entry(hostA, 'a');
    const moved = { ...hostA, ed25519_pubkey_hex: a.host_pubkey_hex.toUpperCase(), endpoint: hostB.endpoint };
    const replaced = { ...hostB, endpoint: a.target_endpoint };
    store.setState({ fleetViewMode, fleet: [replaced, moved], stageStatus: snapshot(2, a) });
    const invoke = vi.fn((cmd: string) => cmd === 'disconnect_stage_session' ? snapshot(3) : snapshot(2, a));
    mockIPC(invoke);
    render(<ControllerWorkbenchView />);
    expect(card(replaced).getByRole('button', { name: tr('nav.openDesktop') })).toBeEnabled();
    expect(screen.getByTestId('active-session-a')).toHaveTextContent(moved.display_name);
    await act(() => state().connectToRemoteDevice(moved, 2));
    expect(invoke).toHaveBeenCalledWith('focus_stage_session', { sessionId: 'a' });
    fireEvent.click(card(moved).getByRole('button', { name: tr('connection.focusSession') }));
    await waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
    fireEvent.click(card(moved).getByRole('button', { name: tr('connection.disconnectSession') }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('disconnect_stage_session', { sessionId: 'a' }));
    expect(screen.queryByTestId('active-session-a')).toBeNull();
    expect(card(moved).getByRole('button', { name: tr('nav.openDesktop') })).toBeEnabled();
  });

  it('recovers the failed app, then only unpairs the rejected host while another is still streaming', async () => {
    const a = entry(hostA, 'a');
    const failed: StageSupervisorStatus = { ...snapshot(3, a), last_exit_code: -101,
      security_alert_banner: 'failed', retry_target: [hostB.ed25519_pubkey_hex, 2] };
    const rejected = { ...snapshot(4, a), last_exit_code: -403, security_alert_banner: 'changed', pairing_target: hostB };
    const invoke = vi.fn((cmd: string) => {
      if (cmd === 'get_workbench_bootstrap') return { ...fixture, stage_status: failed };
      if (cmd === 'launch_controller_stage') return rejected;
    });
    mockIPC(invoke);
    await state().bootstrap();
    render(<><StageStatusBanner /><ControllerWorkbenchView /></>);
    expect(screen.getByRole('alert')).toHaveTextContent(hostB.display_name);
    fireEvent.click(screen.getByRole('button', { name: tr('connection.retry') }));
    expect(await screen.findByRole('dialog', { name: tr('connection.pairAgain') })).toHaveTextContent(hostB.display_name);
    expect(invoke).toHaveBeenCalledWith('launch_controller_stage', { request: expect.objectContaining({
      pinned_server_ed25519_hex: hostB.ed25519_pubkey_hex, app_id: 2,
    }) });
    expect(state().fleet.slice(0, 2).map(host => host.paired)).toEqual([true, false]);
    expect(state().stageStatus?.active_sessions).toEqual([a]);
    expect(state().lastFailedLaunch).toBeNull();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('cancels a launch while waiting for preferences without sending any worker commands', async () => {
    const saving = deferred<StageSupervisorStatus>();
    const invoke = vi.fn(() => saving.promise);
    mockIPC(invoke);
    const keep = state().setKeepWorkbenchOpen(true);
    const launch = state().connectToRemoteDevice(hostB, 1);
    await state().cancelStageLaunch(state().pendingLaunches[0]);
    saving.resolve({ ...snapshot(1), keep_workbench_open: true });
    await Promise.all([keep, launch]);
    expect(invoke).toHaveBeenCalledOnce();
    expect(invoke).toHaveBeenCalledWith('set_keep_workbench_open', { enabled: true });
    expect(state().pendingLaunches).toHaveLength(0);
  });

  it('retains the running host on IPC failures and waits for the keep-open save before launching', async () => {
    const a = entry(hostA, 'a');
    store.setState({ stageStatus: snapshot(1, a) });
    const saving = deferred<StageSupervisorStatus>();
    const invoke = vi.fn((cmd: string) => {
      if (cmd === 'set_keep_workbench_open') return saving.promise;
      throw new Error('offline');
    });
    mockIPC(invoke);
    const keep = state().setKeepWorkbenchOpen(true);
    const start = state().connectToRemoteDevice(hostB, 2);
    await waitFor(() => expect(invoke).toHaveBeenCalledOnce());
    expect(invoke).toHaveBeenCalledWith('set_keep_workbench_open', { enabled: true });
    saving.resolve({ ...snapshot(2, a), keep_workbench_open: true });
    await Promise.all([keep, start]);
    expect(state().keepWorkbenchOpen).toBe(true);
    expect(state().stageStatus?.active_sessions).toEqual([a]);
    expect(state().lastFailedLaunch).toMatchObject({ deviceId: hostB.device_id, appId: 2 });
    expect(state().pendingLaunches).toHaveLength(0);
    await state().disconnectStageSession('a');
    expect(state().stageStatus?.active_sessions).toEqual([a]);
    expect(state().stageCommandError).toBeTruthy();
    invoke.mockImplementation(() => { throw new Error('write error'); });
    await state().setKeepWorkbenchOpen(false);
    expect(state().keepWorkbenchOpen).toBe(true);
    expect(state().savingKeepWorkbenchOpen).toBe(false);
    expect(state().stageCommandError?.message).toBe(tr('errors.settingsSaveFailed'));
  });
});
