import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { HostCenterView } from '@/features/host/HostCenterView';
import { tr } from '@/i18n';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import * as bridge from '@/lib/tauriBridge';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

const initial = store.getState();
const host = { ...initialMockBootstrap.host_status, os_family: 'windows', ipc_connected: true,
  client_connected: true, privacy_curtain_active: false };

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  store.setState(initial, true);
});

it('does not infer a visible curtain from a successful request', async () => {
  vi.spyOn(bridge, 'hasTauriInternals').mockReturnValue(true);
  vi.spyOn(bridge, 'invokeDesktopCommand').mockResolvedValue({ accepted: true, enabled: true });
  const refresh = vi.fn(async () => {});
  store.setState({ hostStatus: host, pollHostRuntimeState: refresh });
  await expect(store.getState().togglePrivacyCurtain(true)).rejects.toThrow(tr('host.curtainFailed'));
  expect(refresh).toHaveBeenCalledTimes(2);
  expect(store.getState().hostStatus?.privacy_curtain_active).toBe(false);
});

it('keeps a privacy lock separate from the curtain toggle and reports failed recovery', async () => {
  vi.spyOn(bridge, 'hasTauriInternals').mockReturnValue(false);
  const restore = vi.fn().mockRejectedValue(new Error('unavailable'));
  store.setState({ hostStatus: { ...host, privacy_screen_locked: true }, recoverVirtualDisplay: restore });
  render(<HostCenterView />);
  expect(screen.getByRole('switch', { name: tr('host.blank') })).toBeDisabled();
  expect(restore).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole('button', { name: tr('host.restore') }));
  expect(await screen.findByText(tr('host.restoreFailed'))).toBeVisible();
});
