import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';
import { AuthorizedDeviceName } from '@/features/host/AuthorizedDeviceName';
import { AppUpdateBanner } from '@/features/update/AppUpdateBanner';
import { useAppUpdaterStore } from '@/features/update/useAppUpdater';
import { tr } from '@/i18n';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const updater = useAppUpdaterStore.getState();
const initial = useWorkbenchStore.getState();

afterEach(() => {
  cleanup();
  localStorage.clear();
  useAppUpdaterStore.setState(updater, true);
  useWorkbenchStore.setState(initial, true);
});

it('preserves and restores keyboard focus across AppUpdateBanner install, launch, cancel, and ignore transitions', () => {
  const originalInstallUpdate = useAppUpdaterStore.getState().installUpdate;
  const report = {
    current_version: '1.1.1',
    current_build: 10100,
    latest_version: '1.2.0',
    latest_build: 10200,
    preview: false,
    has_update: true,
    can_in_app_install: true,
    asset_name: 'vv-remote-setup.exe',
    asset_url: 'https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/vv-remote-setup.exe',
    asset_size_bytes: 1024,
    sha256_url: 'https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/SHA256SUMS.txt',
    expected_sha256: '0'.repeat(64),
    release_url: 'https://github.com/VVRemote/VVRemote/releases/latest',
    release_notes: 'Fixes focus restoration',
    published_at: '2026-01-01T00:00:00Z',
  };
  useWorkbenchStore.setState({ ready: true, stageStatus: null, pairingTicket: null });
  useAppUpdaterStore.setState({
    report,
    installUpdate: async () => useAppUpdaterStore.setState({ installing: true, downloadPhase: 'downloading', downloadPercent: 25 }),
  });
  try {
    render(
      <>
        <AppUpdateBanner />
        <main id="workspace-main" tabIndex={0}>
          Main
        </main>
        <button type="button">Outside</button>
      </>,
    );
    const main = screen.getByRole('main');
    const outside = screen.getByRole('button', { name: 'Outside' });

    const install = screen.getByRole('button', { name: tr('update.downloadInstall') });
    act(() => install.focus());
    fireEvent.click(install);
    expect(screen.getByRole('button', { name: tr('update.cancelDownload') })).toHaveFocus();

    act(() => useAppUpdaterStore.setState({ downloadPhase: 'launching' }));
    expect(screen.queryByRole('button', { name: tr('update.cancelDownload') })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: tr('update.openGithub') })).toHaveFocus();

    act(() => useAppUpdaterStore.setState({ downloadPhase: 'downloading' }));
    const cancelAgain = screen.getByRole('button', { name: tr('update.cancelDownload') });
    act(() => cancelAgain.focus());
    fireEvent.click(cancelAgain);
    expect(screen.getByRole('button', { name: tr('update.downloadInstall') })).toHaveFocus();

    act(() => useAppUpdaterStore.setState({ report: { ...report, can_in_app_install: false }, installing: true, downloadPhase: 'downloading' }));
    const cancelNoInstall = screen.getByRole('button', { name: tr('update.cancelDownload') });
    act(() => cancelNoInstall.focus());
    fireEvent.click(cancelNoInstall);
    expect(screen.getByRole('button', { name: tr('update.openGithub') })).toHaveFocus();

    act(() => useAppUpdaterStore.setState({ report }));
    const ignore = screen.getByRole('button', { name: tr('update.ignore') });
    act(() => ignore.focus());
    fireEvent.click(ignore);
    expect(screen.queryByRole('button', { name: tr('update.openGithub') })).not.toBeInTheDocument();
    expect(main).toHaveFocus();

    act(() => useAppUpdaterStore.setState({ ignoredVersion: '', dismissedSessionVersion: '' }));
    act(() => outside.focus());
    act(() => useAppUpdaterStore.setState({ dismissedSessionVersion: String(report.latest_build) }));
    expect(outside).toHaveFocus();

    act(() => useAppUpdaterStore.setState({ dismissedSessionVersion: '' }));
    act(() => screen.getByRole('button', { name: tr('update.openGithub') }).focus());
    const dialog = document.createElement('dialog');
    dialog.setAttribute('open', '');
    document.body.appendChild(dialog);
    try {
      act(() => useAppUpdaterStore.setState({ dismissedSessionVersion: String(report.latest_build) }));
      expect(main).not.toHaveFocus();
    } finally {
      dialog.remove();
    }
  } finally {
    useAppUpdaterStore.setState({ installUpdate: originalInstallUpdate });
  }
});

it('restores input focus with aria-invalid and error description when device rename fails', async () => {
  const originalRenameClient = useWorkbenchStore.getState().renameClient;
  const device = initialMockBootstrap.paired_clients[0];
  let resolveRename!: (ok: boolean) => void;
  useWorkbenchStore.setState({
    renameClient: () =>
      new Promise<boolean>((resolve) => {
        resolveRename = resolve;
      }),
  });
  try {
    const { unmount } = render(
      <>
        <AuthorizedDeviceName device={device} />
        <button type="button">Outside</button>
      </>,
    );
    const outside = screen.getByRole('button', { name: 'Outside' });
    fireEvent.click(screen.getByRole('button', { name: tr('access.rename', device.display_name) }));
    const input = screen.getByRole('textbox', { name: tr('access.editName') });
    expect(input).toHaveFocus();

    fireEvent.change(input, { target: { value: 'New Device Name' } });
    act(() => {
      input.blur();
    });
    fireEvent.click(screen.getByRole('button', { name: tr('network.save') }));
    expect(input).toBeDisabled();
    expect(document.activeElement).toBe(document.body);

    await act(async () => {
      resolveRename(false);
      await Promise.resolve();
    });
    expect(input).toBeEnabled();
    expect(input).toHaveFocus();
    expect(input).toHaveAttribute('aria-invalid', 'true');
    expect(input).toHaveAccessibleDescription(tr('access.nameFailed'));
    expect(screen.getByRole('alert')).toHaveTextContent(tr('access.nameFailed'));

    fireEvent.change(input, { target: { value: 'Another Name' } });
    expect(input).not.toHaveAttribute('aria-invalid', 'true');
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: tr('network.save') }));
    act(() => outside.focus());
    await act(async () => {
      resolveRename(false);
      await Promise.resolve();
    });
    expect(outside).toHaveFocus();
    unmount();
  } finally {
    useWorkbenchStore.setState({ renameClient: originalRenameClient });
  }
});
