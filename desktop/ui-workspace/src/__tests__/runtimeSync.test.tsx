import { Profiler, StrictMode } from 'react';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { emit } from '@tauri-apps/api/event';
import { act, cleanup, render, renderHook, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { App } from '@/App';
import { useDesktopFileDropRouter } from '@/features/host/useDesktopFileDropRouter';
import { DeviceTransferView } from '@/features/controller/ScreenWallAndToolsView';
import { useAppUpdaterStore, resetUpdaterDebounceForTest } from '@/features/update/useAppUpdater';
import * as bridge from '@/lib/tauriBridge';
import { initialMockBootstrap as fixture } from '@/lib/tauriMockFixture';
import { useRuntimeSync } from '@/store/useRuntimeSync';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

afterEach(async () => {
  await vi.dynamicImportSettled();
  cleanup();
  clearMocks();
  Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
  Reflect.deleteProperty(window, '__TAURI_EVENT_PLUGIN_INTERNALS__');
  resetUpdaterDebounceForTest();
  store.setState(store.getInitialState(), true);
  useAppUpdaterStore.setState(useAppUpdaterStore.getInitialState(), true);
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function mockDesktop() {
  mockIPC(() => {}, { shouldMockEvents: true });
  const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
    if (cmd === 'get_workbench_bootstrap' || cmd === 'cached_controller_fleet') return fixture;
    if (cmd === 'refresh_controller_fleet') return fixture.fleet;
    if (cmd === 'get_app_update_download_status') return { active: false };
    if (cmd === 'get_host_runtime_poll') return { stage_status: fixture.stage_status };
    if (cmd === 'get_controller_network') return { preferences: { background_checks: false } };
    if (cmd === 'pending_desktop_exit') return null;
    return {};
  });
  const count = (name: string) => invoke.mock.calls.filter(([cmd]) => cmd === name).length;
  return { invoke, count };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}

describe('workbench runtime load', () => {
  it('does not restart background sync on tab changes or repeated focus notifications', async () => {
    vi.useFakeTimers();
    const { invoke, count } = mockDesktop();
    store.setState({ ready: true });
    renderHook(useRuntimeSync);
    await act(() => vi.advanceTimersByTimeAsync(0));
    invoke.mockClear();
    for (let i = 0; i < 3; i++) {
      for (const tab of ['host', 'network', 'settings', 'controller'] as const) {
        await act(async () => store.getState().setActiveSection(tab));
      }
    }
    for (let i = 0; i < 10; i++) await act(async () => { window.dispatchEvent(new Event('focus')); });
    expect({
      host: count('get_host_runtime_poll'),
      fleet: count('refresh_controller_fleet'),
      adapter: count('get_controller_network'),
      updater: count('get_app_update_download_status'),
    }).toEqual({ host: 0, fleet: 0, adapter: 0, updater: 0 });
  });

  it('issues only one startup discovery and snapshot per window even in strict mode', async () => {
    const { count } = mockDesktop();
    render(<StrictMode><App /></StrictMode>);
    await waitFor(() => expect(store.getState().ready).toBe(true));
    expect({
      cached: count('cached_controller_fleet'),
      bootstrap: count('get_workbench_bootstrap'),
      fleet: count('refresh_controller_fleet'),
      host: count('get_host_runtime_poll'),
      adapter: count('get_controller_network'),
      updater: count('get_app_update_download_status'),
    }).toEqual({ cached: 1, bootstrap: 1, fleet: 1, host: 0, adapter: 1, updater: 1 });
  });

  it('does not render the controller shell on unrelated telemetry ticks', async () => {
    const commit = vi.fn();
    render(<Profiler id="controller" onRender={commit}><App /></Profiler>);
    await waitFor(() => expect(store.getState().ready).toBe(true));
    commit.mockClear();
    for (let n = 0; n < 10; n++) act(() => store.setState({ telemetry: { capture_dur_us: n } }));
    expect(commit).not.toHaveBeenCalled();
  });

  it('waits for slow reads across ticks, focus and tab changes and stops on unmount', async () => {
    vi.useFakeTimers();
    const { invoke, count } = mockDesktop();
    const hold = deferred<void>();
    store.setState({ ready: true, activeSection: 'network' });
    const { unmount } = renderHook(useRuntimeSync);
    await act(() => vi.advanceTimersByTimeAsync(0));
    invoke.mockClear().mockImplementation(async cmd => {
      await hold.promise;
      if (cmd === 'refresh_controller_fleet') return [];
      if (cmd === 'get_controller_network') return { preferences: { background_checks: false } };
      if (cmd === 'get_app_update_download_status') return { active: true, revision: 1 };
      return {};
    });
    act(() => useAppUpdaterStore.setState({ installing: true }));
    await act(() => vi.advanceTimersByTimeAsync(15_000));
    act(() => store.getState().setActiveSection('host'));
    act(() => store.getState().setActiveSection('network'));
    act(() => { window.dispatchEvent(new Event('focus')); });
    await act(() => vi.advanceTimersByTimeAsync(15_000));
    unmount();
    hold.resolve();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(count('get_host_runtime_poll')).toBe(1);
    expect(count('refresh_controller_fleet')).toBe(1);
    expect(count('get_controller_network')).toBe(1);
    expect(count('get_app_update_download_status')).toBe(1);
  });

  it('suspends periodic reads when hidden or streaming and resumes once with current diagnostics', async () => {
    vi.useFakeTimers();
    const { invoke, count } = mockDesktop();
    store.setState({ ready: true, activeSection: 'network' });
    renderHook(useRuntimeSync);
    await act(() => vi.advanceTimersByTimeAsync(0));
    const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
    act(() => { document.dispatchEvent(new Event('visibilitychange')); });
    invoke.mockClear();
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    act(() => store.setState({ stageStatus: { ...fixture.stage_status, active_worker_pid: 1 } }));
    visibility.mockReturnValue('visible');
    act(() => { document.dispatchEvent(new Event('visibilitychange')); });
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    expect(invoke).not.toHaveBeenCalled();
    await act(async () => store.setState({ stageStatus: null }));
    await act(async () => { window.dispatchEvent(new Event('focus')); });
    expect(count('get_host_runtime_poll')).toBe(1);
    expect(invoke).toHaveBeenCalledWith('get_host_runtime_poll', expect.objectContaining({ includeDiagnostics: true }));
    expect(count('refresh_controller_fleet')).toBe(1);
    expect(count('get_controller_network')).toBe(1);
    expect(count('get_app_update_download_status')).toBe(1);
    await act(() => vi.advanceTimersByTimeAsync(6_000));
    expect(count('get_host_runtime_poll')).toBe(4);
    expect(count('refresh_controller_fleet')).toBe(2);
    expect(count('get_controller_network')).toBe(2);
  });

  it('does not let a progress tick cancel a pending start and stops polling on a terminal native revision', async () => {
    vi.useFakeTimers();
    const { invoke, count } = mockDesktop();
    const hold = deferred<void>();
    const updater = useAppUpdaterStore.getState();
    store.setState({ ready: true });
    renderHook(useRuntimeSync);
    await act(() => vi.advanceTimersByTimeAsync(0));
    invoke.mockClear().mockImplementation(async cmd => {
      if (cmd === 'start_app_update_download') {
        await hold.promise;
        return { active: true, revision: 10, phase: 'downloading' };
      }
      return { active: false, revision: 11, phase: 'cancelled' };
    });
    useAppUpdaterStore.setState({ report: { can_in_app_install: true } as bridge.AppUpdateCheckReport });
    let starting!: Promise<void>;
    act(() => { starting = updater.installUpdate(); });
    await act(() => vi.advanceTimersByTimeAsync(1_200));
    expect(useAppUpdaterStore.getState().installing).toBe(true);
    expect(count('get_app_update_download_status')).toBe(0);
    await act(async () => { hold.resolve(); await starting; });
    await act(() => vi.advanceTimersByTimeAsync(600));
    expect(useAppUpdaterStore.getState().installing).toBe(false);
    await act(() => vi.advanceTimersByTimeAsync(2_400));
    expect(count('get_app_update_download_status')).toBe(1);
  });

  it('keeps the last known grants during a failed read but accepts a real empty list', async () => {
    const { invoke } = mockDesktop();
    store.setState({ ready: true, hostStatus: fixture.host_status, pairedClients: fixture.paired_clients });
    invoke.mockResolvedValueOnce({
      host_status: { ...fixture.host_status, ipc_connected: true, clients_ready: false }, paired_clients: [],
    });
    await store.getState().pollHostRuntimeState();
    expect(store.getState().pairedClients).toBe(fixture.paired_clients);
    invoke.mockResolvedValueOnce({
      host_status: { ...fixture.host_status, ipc_connected: true, clients_ready: true }, paired_clients: [],
    });
    await store.getState().pollHostRuntimeState();
    expect(store.getState().pairedClients).toEqual([]);
  });

  it('does not replace a live configuration with the startup placeholder', async () => {
    const { invoke } = mockDesktop();
    store.setState({
      ready: true, hostStatus: fixture.host_status, pairedClients: fixture.paired_clients,
      hostConfig: { ipc_connected: true, max_bitrate: 123456 },
    });
    invoke.mockResolvedValueOnce({
      ...fixture, host_status: { ...fixture.host_status, ipc_connected: false, clients_ready: false },
      paired_clients: [], host_config: { ipc_connected: false, max_bitrate: 80000 },
    });
    await store.getState().bootstrap();
    expect(store.getState().hostConfig.max_bitrate).toBe(123456);
    expect(store.getState().pairedClients).toBe(fixture.paired_clients);
  });

  it('coalesces host invalidations without applying stale state or rediscovering peers', async () => {
    const { invoke, count } = mockDesktop();
    store.setState({ ready: true });
    renderHook(useRuntimeSync);
    await act(async () => { await vi.dynamicImportSettled(); });
    const hold = deferred<bridge.HostRuntimePollPayload>();
    invoke.mockImplementationOnce(() => hold.promise);
    const poll = store.getState().pollHostRuntimeState();
    for (let n = 0; n < 8; n++) await emit('vvremote://sync', 'host');
    expect(count('get_host_runtime_poll')).toBe(1);
    await act(async () => {
      hold.resolve({ host_status: fixture.host_status, paired_clients: [] });
      await poll;
    });
    expect(store.getState().hostStatus).toBeNull();
    expect(count('get_host_runtime_poll')).toBe(2);
    expect(count('refresh_controller_fleet')).toBe(0);
  });

  it('reuses unchanged decoded snapshots and refreshes a changed preference after a delayed bootstrap', async () => {
    const { invoke, count } = mockDesktop();
    store.setState({ ready: true, hostStatus: fixture.host_status, pairedClients: fixture.paired_clients });
    invoke.mockResolvedValueOnce(structuredClone({
      host_status: fixture.host_status, paired_clients: fixture.paired_clients,
    }));
    const original = store.getState();
    await original.pollHostRuntimeState();
    expect(store.getState()).toBe(original);
    const hold = deferred<bridge.WorkbenchBootstrapPayload>();
    invoke.mockImplementationOnce(() => hold.promise);
    const read = original.bootstrap();
    await Promise.resolve();
    expect(count('get_workbench_bootstrap')).toBe(1);
    original.updateStreamPreset({ fps: 120 });
    const observed: number[] = [];
    const stop = store.subscribe(state => { observed.push(state.streamPreset.fps); });
    hold.resolve({ ...fixture, controller_profiles: { defaults: { ...original.streamPreset, fps: 30 }, devices: {} } });
    await read;
    stop();
    expect(observed).not.toContain(30);
    expect(count('get_workbench_bootstrap')).toBe(2);
    expect(store.getState().streamPreset.fps).toBe(120);
  });

  it('delivers native drops once after the transfer route loads and discards them on identity changes', async () => {
    mockDesktop();
    const transfer = vi.fn().mockResolvedValue({ ok: true });
    const target = { ...fixture.fleet[0], is_self_host: false, paired: true };
    store.setState({ fleet: [target], queueRemoteFileTransfer: transfer });
    renderHook(useDesktopFileDropRouter);
    await vi.dynamicImportSettled();
    await emit('vibe://file-drop', ['demo.txt']);
    expect(store.getState().deviceSubView.mode).toBe('transfer');
    const first = render(<StrictMode><DeviceTransferView /></StrictMode>);
    await waitFor(() => expect(transfer).toHaveBeenCalledOnce());
    first.unmount();
    await emit('vibe://file-drop', ['next.txt']);
    store.setState({ fleet: [{ ...target, ed25519_pubkey_hex: 'other' }] });
    store.setState({ fleet: [target] });
    render(<DeviceTransferView />);
    expect(transfer).toHaveBeenCalledOnce();
  });
});
