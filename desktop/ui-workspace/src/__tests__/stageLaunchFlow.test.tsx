import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '@/App';
import { syncLanguageFromBackend, tr } from '@/i18n';
import * as bridge from '@/lib/tauriBridge';
import type { FleetDeviceCard, StageLaunchRequest, StageSupervisorStatus } from '@/lib/tauriBridge';
import { stageResult } from '@/store/controllerStoreSlice';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const studioHost: FleetDeviceCard = {
  device_id: 'dev-studio',
  display_name: 'Studio RTX',
  os_family: 'windows',
  endpoint: '192.0.2.88:47999',
  ed25519_pubkey_hex: 'ab'.repeat(32),
  route_badge: 'lan_direct',
  rtt_ms: 2,
  gpu_encoder: 'NVENC AV1',
  max_resolution: '3840x2160',
  max_fps: 120,
  hdr10_capable: true,
  paired: true,
  is_self_host: false,
  connectable: true,
  online: true,
  apps: [
    { app_id: 1, title: 'Full desktop', category: 'desktop', supports_hdr10: true },
    { app_id: 2, title: 'Blender 4.3', category: '3d', supports_hdr10: true },
  ],
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

beforeEach(async () => {
  localStorage.clear();
  await syncLanguageFromBackend('en');
  useWorkbenchStore.setState(useWorkbenchStore.getInitialState(), true);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  useWorkbenchStore.setState(useWorkbenchStore.getInitialState(), true);
});

describe('stage launch single-flight, cancel, and global retry banner', () => {
  it('blocks duplicate clicks across fleet cards, shows connecting status, and cancels cleanly', async () => {
    const pendingLaunch = deferred<StageSupervisorStatus>();
    const launchRequests: StageLaunchRequest[] = [];
    const cancelSpy = vi.fn<() => StageSupervisorStatus>(() => ({
      phase: 'idle',
      active_worker_pid: null,
      last_exit_code: 0,
      security_alert_banner: null,
      webview_destroyed_for_zero_ram: false,
    }));

    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd, args) => {
      if (cmd === 'launch_controller_stage') {
        launchRequests.push((args as { request: StageLaunchRequest }).request);
        return pendingLaunch.promise;
      }
      if (cmd === 'cancel_stage_launch') {
        const res = cancelSpy();
        pendingLaunch.resolve(res);
        return res;
      }
      return {};
    });

    useWorkbenchStore.setState({
      ready: true,
      controllerReady: true,
      activeSection: 'controller',
      fleetViewMode: 'cards',
      deviceSubView: { mode: 'none', deviceId: null },
      fleet: [studioHost],
      bootstrap: vi.fn(async () => {}),
    });

    render(<App />);

    const card = screen.getByRole('article', { name: 'Studio RTX' });
    const openBtn = within(card).getByRole('button', { name: tr('nav.openDesktop') });

    fireEvent.click(openBtn);
    fireEvent.click(openBtn);

    await waitFor(() => expect(launchRequests).toHaveLength(1));
    expect(openBtn).toBeDisabled();

    const statuses = screen.getAllByRole('status');
    expect(statuses.some((el) => el.textContent?.includes(tr('connection.connectingTo', 'Studio RTX')))).toBe(true);

    const cancelBtn = screen.getByRole('button', { name: tr('connection.cancel') });
    fireEvent.click(cancelBtn);

    await waitFor(() => expect(cancelSpy).toHaveBeenCalledTimes(1));
    expect(bridge.invokeDesktopCommand).toHaveBeenCalledWith('cancel_stage_launch', { sessionId: studioHost.ed25519_pubkey_hex });
    await waitFor(() => expect(screen.queryByRole('button', { name: tr('connection.cancel') })).toBeNull());
    expect(screen.queryByRole('alert')).toBeNull();
    expect(within(card).getByRole('button', { name: tr('nav.openDesktop') })).not.toBeDisabled();
  });

  it('disables compact grid and quick connect triggers while launching', async () => {
    const pendingLaunch = deferred<StageSupervisorStatus>();
    const launchCalls = vi.fn(() => pendingLaunch.promise);

    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
      if (cmd === 'launch_controller_stage') return launchCalls();
      return {};
    });

    useWorkbenchStore.setState({
      ready: true,
      controllerReady: true,
      activeSection: 'controller',
      fleetViewMode: 'compact',
      deviceSubView: { mode: 'none', deviceId: null },
      fleet: [studioHost],
      bootstrap: vi.fn(async () => {}),
    });

    render(<App />);

    const quickInput = screen.getByLabelText(tr('connection.addressOrKey'));
    fireEvent.change(quickInput, { target: { value: studioHost.endpoint } });

    const compactCard = within(screen.getByRole('article', { name: studioHost.display_name }));
    const takeControlBtn = compactCard.getByRole('button', { name: tr('nav.openDesktop') });
    fireEvent.click(takeControlBtn);
    fireEvent.click(takeControlBtn);

    await waitFor(() => expect(launchCalls).toHaveBeenCalledTimes(1));
    expect(takeControlBtn).toBeDisabled();
    const connectingButtons = screen.getAllByRole('button', { name: tr('connection.connecting') });
    expect(connectingButtons.length).toBeGreaterThanOrEqual(2);
    for (const btn of connectingButtons) expect(btn).toBeDisabled();

    await act(async () => {
      pendingLaunch.resolve({
        phase: 'exited_cleanly',
        active_worker_pid: null,
        last_exit_code: 0,
        security_alert_banner: null,
        webview_destroyed_for_zero_ram: true,
      });
    });
  });

  it('shows global error banner on DeviceAppListView and replays exact host and appId on Retry', async () => {
    const launchRequests: StageLaunchRequest[] = [];
    const plainMessage = 'The remote session ended unexpectedly. Check that the host is online and try again.';

    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd, args) => {
      if (cmd === 'launch_controller_stage') {
        const req = (args as { request: StageLaunchRequest }).request;
        launchRequests.push(req);
        if (launchRequests.length === 1) {
          return {
            phase: 'failed',
            active_worker_pid: null,
            last_exit_code: 1,
            security_alert_banner: plainMessage,
            webview_destroyed_for_zero_ram: false,
          } satisfies StageSupervisorStatus;
        }
        return {
          phase: 'exited_cleanly',
          active_worker_pid: null,
          last_exit_code: 0,
          security_alert_banner: null,
          webview_destroyed_for_zero_ram: true,
        } satisfies StageSupervisorStatus;
      }
      if (cmd === 'dismiss_stage_security_banner') {
        return {
          phase: 'idle',
          active_worker_pid: null,
          last_exit_code: 0,
          security_alert_banner: null,
          webview_destroyed_for_zero_ram: false,
        } satisfies StageSupervisorStatus;
      }
      return {};
    });

    useWorkbenchStore.setState({
      ready: true,
      controllerReady: true,
      activeSection: 'controller',
      deviceSubView: { mode: 'apps', deviceId: studioHost.device_id },
      fleet: [studioHost],
      bootstrap: vi.fn(async () => {}),
    });

    render(<App />);

    const launchBlender = await screen.findByRole('button', {
      name: tr('applications.launchNamed', 'Blender 4.3'),
    });
    fireEvent.click(launchBlender);

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(tr('connection.failedHost', 'Studio RTX'));
    expect(alert).toHaveTextContent(plainMessage);
    expect(screen.getByRole('button', { name: tr('connection.close') })).toBeVisible();

    const retryBtn = screen.getByRole('button', { name: tr('connection.retry') });
    fireEvent.click(retryBtn);

    await waitFor(() => expect(launchRequests).toHaveLength(2));
    expect(launchRequests[0]).toMatchObject({
      target_endpoint: studioHost.endpoint,
      pinned_server_ed25519_hex: studioHost.ed25519_pubkey_hex,
      app_id: 2,
    });
    expect(launchRequests[1]).toMatchObject({
      target_endpoint: studioHost.endpoint,
      pinned_server_ed25519_hex: studioHost.ed25519_pubkey_hex,
      app_id: 2,
    });
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
  });

  it('disables WorkspaceTopbar Open Desktop during launch and shows global error banner on failure', async () => {
    const pendingLaunch = deferred<StageSupervisorStatus>();
    const launchRequests: StageLaunchRequest[] = [];

    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd, args) => {
      if (cmd === 'launch_controller_stage') {
        launchRequests.push((args as { request: StageLaunchRequest }).request);
        return pendingLaunch.promise;
      }
      if (cmd === 'dismiss_stage_security_banner') {
        return {
          phase: 'idle',
          active_worker_pid: null,
          last_exit_code: 0,
          security_alert_banner: null,
          webview_destroyed_for_zero_ram: false,
        } satisfies StageSupervisorStatus;
      }
      return {};
    });

    useWorkbenchStore.setState({
      ready: true,
      controllerReady: true,
      activeSection: 'controller',
      deviceSubView: { mode: 'apps', deviceId: studioHost.device_id },
      fleet: [studioHost],
      bootstrap: vi.fn(async () => {}),
    });

    render(<App />);
    await screen.findByRole('button', { name: tr('applications.launchNamed', 'Blender 4.3') });

    const header = screen.getByRole('banner');
    const topbarOpen = within(header).getByRole('button', { name: tr('nav.openDesktop') });
    fireEvent.click(topbarOpen);
    fireEvent.click(topbarOpen);

    await waitFor(() => expect(launchRequests).toHaveLength(1));
    expect(topbarOpen).toBeDisabled();

    await act(async () => {
      pendingLaunch.resolve({
        phase: 'failed',
        active_worker_pid: null,
        last_exit_code: -1,
        security_alert_banner: 'The host stopped responding. Reconnection timed out.',
        webview_destroyed_for_zero_ram: false,
      });
    });

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(tr('connection.failedHost', 'Studio RTX'));
    expect(alert).toHaveTextContent('The host stopped responding. Reconnection timed out.');

    fireEvent.click(screen.getByRole('button', { name: tr('connection.close') }));
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
  });

  it('reconstructs the retry target from a fresh workbench and only follows the paired public key', async () => {
    const status: StageSupervisorStatus = {
      phase: 'failed', active_worker_pid: null, last_exit_code: -408,
      security_alert_banner: 'Lost connection', webview_destroyed_for_zero_ram: true,
      retry_target: [studioHost.ed25519_pubkey_hex, 2],
    };
    const moved = { ...studioHost, endpoint: '192.0.2.120:47999', device_id: 'moved' };
    const replaced = { ...studioHost, ed25519_pubkey_hex: 'cd'.repeat(32) };
    const store = useWorkbenchStore;
    const connect = vi.fn(async () => {});
    const dismiss = vi.fn(async () => {});
    store.setState({ ...stageResult(status, [studioHost]), fleet: [replaced],
      connectToRemoteDevice: connect, dismissSecurityBanner: dismiss });
    await store.getState().retryLastStageLaunch();
    expect(connect).not.toHaveBeenCalled();
    expect(dismiss).toHaveBeenCalledTimes(1);
    store.setState({ fleet: [replaced, moved] });
    await store.getState().retryLastStageLaunch();
    expect(connect).toHaveBeenCalledWith(moved, 2);
    expect(stageResult(status, [{ ...moved, paired: false }]).lastFailedLaunch).toBeNull();
    expect(stageResult({ ...status, phase: 'security_pin_rejected' }, [moved]).lastFailedLaunch).toBeNull();
  });

  it('does not let an old launch overwrite the session after cancellation', async () => {
    const old = deferred<StageSupervisorStatus>();
    const next = deferred<StageSupervisorStatus>();
    const idle: StageSupervisorStatus = { phase: 'idle', active_worker_pid: null, last_exit_code: 0,
      security_alert_banner: null, webview_destroyed_for_zero_ram: false };
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand')
      .mockImplementationOnce(() => old.promise)
      .mockResolvedValueOnce(idle)
      .mockImplementationOnce(() => next.promise);
    const state = useWorkbenchStore.getState;
    const first = state().connectToRemoteDevice(studioHost, 1);
    await waitFor(() => expect(invoke).toHaveBeenCalledTimes(1));
    await state().cancelStageLaunch(state().pendingLaunches[0]);
    const second = state().connectToRemoteDevice(studioHost, 2);
    await waitFor(() => expect(invoke).toHaveBeenCalledTimes(3));
    old.resolve({ ...idle, phase: 'failed', security_alert_banner: 'old failure' });
    await first;
    expect(state().pendingLaunches[0]?.appId).toBe(2);
    expect(state().lastFailedLaunch).toBeNull();
    next.resolve(idle);
    await second;
    expect(state().pendingLaunches).toHaveLength(0);
    expect(state().stageStatus).toEqual(idle);
  });
});
