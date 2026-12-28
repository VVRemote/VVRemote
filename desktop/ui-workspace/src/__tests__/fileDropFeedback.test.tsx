import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { emit } from '@tauri-apps/api/event';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { App } from '@/App';
import { syncLanguageFromBackend, tr } from '@/i18n';
import * as bridge from '@/lib/tauriBridge';
import { initialMockBootstrap as fixture } from '@/lib/tauriMockFixture';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

const initial = store.getState();
afterEach(async () => {
  await act(() => vi.dynamicImportSettled());
  cleanup();
  clearMocks();
  Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
  Reflect.deleteProperty(window, '__TAURI_EVENT_PLUGIN_INTERNALS__');
  vi.useRealTimers();
  vi.restoreAllMocks();
  store.setState(initial, true);
  localStorage.clear();
  await syncLanguageFromBackend('system', 'zh-CN');
});

describe('desktop file drop feedback', () => {
  it('persists file drop error alerts past 4200ms, separates the dismiss button from the live region, and restores focus to #workspace-main', async () => {
    vi.useFakeTimers();
    mockIPC(() => {}, { shouldMockEvents: true });
    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
      if (cmd === 'get_workbench_bootstrap' || cmd === 'cached_controller_fleet') return fixture;
      if (cmd === 'refresh_controller_fleet') return fixture.fleet;
      if (cmd === 'get_app_update_download_status') return { active: false };
      if (cmd === 'get_host_runtime_poll') return { stage_status: fixture.stage_status };
      if (cmd === 'get_controller_network') return { preferences: { background_checks: false } };
      if (cmd === 'pending_desktop_exit') return null;
      return {};
    });
    store.setState({
      ready: true,
      activeSection: 'host',
      hostStatus: { ...fixture.host_status, client_connected: false },
      fleet: [],
      bootstrap: async () => {},
    });

    render(<App />);
    await act(() => vi.dynamicImportSettled());

    await act(async () => {
      await emit('vibe://file-drop', ['/tmp/report.pdf']);
    });

    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent(tr('drop.noConnection'));
    const dismissButton = screen.getByRole('button', { name: tr('common.dismissNotice') });
    expect(alert).not.toContainElement(dismissButton);

    act(() => vi.advanceTimersByTime(10000));
    expect(screen.getByRole('alert')).toHaveTextContent(tr('drop.noConnection'));

    dismissButton.focus();
    expect(document.activeElement).toBe(dismissButton);
    fireEvent.click(dismissButton);

    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByRole('button', { name: tr('common.dismissNotice') })).toBeNull();
    expect(document.activeElement).toBe(document.getElementById('workspace-main'));
  });

  it('cancels stale success drop timers when a subsequent drop fails and still auto-clears standalone success notices', async () => {
    vi.useFakeTimers();
    mockIPC(() => {}, { shouldMockEvents: true });
    const pushResults = [
      { ok: true },
      { ok: false, error: 'Disk full on controller' },
      { ok: true },
    ];
    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
      if (cmd === 'host_push_files_to_controller') return pushResults.shift() ?? { ok: true };
      if (cmd === 'get_workbench_bootstrap' || cmd === 'cached_controller_fleet') return fixture;
      if (cmd === 'refresh_controller_fleet') return fixture.fleet;
      if (cmd === 'get_app_update_download_status') return { active: false };
      if (cmd === 'get_host_runtime_poll') return { stage_status: fixture.stage_status };
      if (cmd === 'get_controller_network') return { preferences: { background_checks: false } };
      if (cmd === 'pending_desktop_exit') return null;
      return {};
    });
    store.setState({
      ready: true,
      activeSection: 'controller',
      hostStatus: { ...fixture.host_status, client_connected: true, active_client_name: 'Tablet' },
      bootstrap: async () => {},
    });

    render(<App />);
    await act(() => vi.dynamicImportSettled());

    // First drop succeeds and schedules a 4200ms timer.
    await act(async () => {
      await emit('vibe://file-drop', ['/tmp/first.txt']);
    });
    expect(screen.getByText(tr('push.sent', 'first.txt'))).toHaveAttribute('role', 'status');

    // Second drop fails after 2000ms; must cancel the first drop's timer.
    act(() => vi.advanceTimersByTime(2000));
    await act(async () => {
      await emit('vibe://file-drop', ['/tmp/second.txt']);
    });
    expect(screen.getByRole('alert')).toHaveTextContent('Disk full on controller');

    // Advancing past the original 4200ms and well beyond must keep the error alert visible.
    act(() => vi.advanceTimersByTime(10000));
    expect(screen.getByRole('alert')).toHaveTextContent('Disk full on controller');

    // Third drop succeeds and should auto-clear after 4200ms.
    await act(async () => {
      await emit('vibe://file-drop', ['/tmp/third.txt']);
    });
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByText(tr('push.sent', 'third.txt'))).toHaveAttribute('role', 'status');

    act(() => vi.advanceTimersByTime(4200));
    expect(screen.queryByText(tr('push.sent', 'third.txt'))).toBeNull();
    expect(screen.queryByRole('button', { name: tr('common.dismissNotice') })).toBeNull();
  });
});
