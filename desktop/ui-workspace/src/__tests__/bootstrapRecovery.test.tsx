import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { App } from '@/App';
import { AppErrorBoundary } from '@/components/layout/AppErrorBoundary';
import { syncLanguageFromBackend, tr } from '@/i18n';
import { defaultNetworkPreferences } from '@/lib/networkPreferences';
import * as bridge from '@/lib/tauriBridge';
import { initialMockBootstrap as fixture } from '@/lib/tauriMockFixture';
import { sanitizeBootstrapError, sanitizeBootstrapWarnings } from '@/store/refresh';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

afterEach(async () => {
  await vi.dynamicImportSettled();
  cleanup();
  store.setState(store.getInitialState(), true);
  localStorage.clear();
  vi.restoreAllMocks();
  await syncLanguageFromBackend('system', 'zh-CN');
});

describe('bootstrap failure recovery, partial degradation, and root error boundary', () => {
  it('keeps pairing URLs out of diagnostic details and bounds error and warning text', () => {
    const invitation = 'Unexpected vsp://example.invalid/pair';
    expect(sanitizeBootstrapError(new Error(invitation), 'fallback')).toBe('fallback');
    expect(sanitizeBootstrapWarnings([invitation, 'same', 'same\u0007', ' ', 3])).toEqual(['same']);
    expect(sanitizeBootstrapError('x'.repeat(510), '')).toHaveLength(500);
    expect(sanitizeBootstrapWarnings(['x'.repeat(510)])[0]).toHaveLength(500);
  });

  it('exits Loading on cold-start bootstrap rejection and recovers when the user clicks Retry', async () => {
    await syncLanguageFromBackend('en');
    let attempts = 0;
    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
      if (cmd === 'get_workbench_bootstrap') {
        attempts += 1;
        if (attempts === 1) {
          throw new Error('IPC bridge unavailable: host pipe timeout');
        }
        return structuredClone(fixture);
      }
      if (cmd === 'get_controller_network') {
        return {
          preferences: { background_checks: false },
          adapters: [],
          can_disable_web_proxy: true,
          web_restart: false,
        };
      }
      return {};
    });

    render(<App />);

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(tr('bootstrap.failedTitle'));
    expect(alert).toHaveTextContent('IPC bridge unavailable: host pipe timeout');
    expect(screen.queryByText(tr('common.loading'))).not.toBeInTheDocument();
    expect(store.getState().ready).toBe(false);
    expect(store.getState().bootstrapping).toBe(false);

    fireEvent.click(screen.getByRole('button', { name: tr('bootstrap.retry') }));

    await waitFor(() => {
      expect(store.getState().ready).toBe(true);
      expect(store.getState().bootstrapError).toBeNull();
    });
    expect(screen.queryByText(tr('bootstrap.failedTitle'))).not.toBeInTheDocument();
    expect(screen.getByText('RTX-4090 渲染工作站')).toBeInTheDocument();
  });

  it('preserves ready workspace and reports a non-destructive alert when a background refresh fails', async () => {
    await syncLanguageFromBackend('en');
    let attempts = 0;
    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
      if (cmd === 'get_workbench_bootstrap') {
        attempts += 1;
        if (attempts === 1) return structuredClone(fixture);
        throw new Error('transient ipc failure');
      }
      if (cmd === 'get_controller_network') {
        return {
          preferences: { background_checks: false },
          adapters: [],
          can_disable_web_proxy: true,
          web_restart: false,
        };
      }
      return {};
    });

    render(<App />);
    await waitFor(() => expect(store.getState().ready).toBe(true));
    expect(screen.getByText('RTX-4090 渲染工作站')).toBeInTheDocument();

    await act(async () => {
      await store.getState().bootstrap('changed');
    });

    expect(store.getState().ready).toBe(true);
    expect(store.getState().bootstrapError).toBe('transient ipc failure');
    expect(screen.getByText('RTX-4090 渲染工作站')).toBeInTheDocument();
    expect(screen.queryByText(tr('bootstrap.failedTitle'))).not.toBeInTheDocument();

    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent(tr('bootstrap.refreshFailed'));
    expect(alert).toHaveTextContent('transient ipc failure');

    fireEvent.click(screen.getByRole('button', { name: tr('bootstrap.dismiss') }));
    expect(store.getState().bootstrapError).toBeNull();
    expect(screen.queryByText(tr('bootstrap.refreshFailed'))).not.toBeInTheDocument();
  });

  it('surfaces bootstrap_warnings as a dismissible banner while allowing all tabs to render', async () => {
    await syncLanguageFromBackend('en');
    const degradedPayload = {
      ...structuredClone(fixture),
      fleet: [],
      autostart_status: null,
      bootstrap_warnings: [
        'Device list unavailable during startup · peer cache error',
        'Launch-at-login check unavailable during startup · registry denied',
      ],
    };
    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
      if (cmd === 'get_workbench_bootstrap') return degradedPayload;
      if (cmd === 'get_controller_network') {
        return {
          preferences: { ...defaultNetworkPreferences, background_checks: false },
          adapters: [],
          can_disable_web_proxy: true,
          web_restart: false,
        };
      }
      return {};
    });

    render(<App />);
    await waitFor(() => expect(store.getState().ready).toBe(true));

    expect(store.getState().autostartStatus).toBeNull();
    expect(store.getState().fleet).toEqual([]);
    expect(screen.getByText(tr('bootstrap.warningsTitle'))).toBeInTheDocument();
    expect(screen.getByText(/peer cache error/)).toBeInTheDocument();
    expect(screen.getByText(/registry denied/)).toBeInTheDocument();

    // Verify host, network, and settings tabs all render cleanly under degradation
    for (const label of [tr('nav.host'), tr('nav.network'), tr('nav.settings'), tr('nav.remote')]) {
      fireEvent.click(screen.getByRole('button', { name: label }));
      await act(() => vi.dynamicImportSettled());
      expect(screen.getByText(tr('bootstrap.warningsTitle'))).toBeInTheDocument();
    }

    fireEvent.click(screen.getByRole('button', { name: tr('bootstrap.dismiss') }));
    expect(store.getState().bootstrapWarnings).toEqual([]);
    expect(screen.queryByText(tr('bootstrap.warningsTitle'))).not.toBeInTheDocument();
  });

  it('catches uncaught render errors in AppErrorBoundary and invokes Reload', async () => {
    await syncLanguageFromBackend('zh-CN');
    const consoleSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const onReload = vi.fn();

    function ExplodingChild(): never {
      throw new Error('render kaboom');
    }

    render(
      <AppErrorBoundary onReload={onReload}>
        <ExplodingChild />
      </AppErrorBoundary>,
    );

    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent(tr('errorBoundary.title'));
    expect(alert).toHaveTextContent(tr('errorBoundary.description'));
    expect(alert).toHaveTextContent('render kaboom');

    fireEvent.click(screen.getByRole('button', { name: tr('errorBoundary.reload') }));
    expect(onReload).toHaveBeenCalledTimes(1);
    expect(consoleSpy).toHaveBeenCalled();
  });
});
