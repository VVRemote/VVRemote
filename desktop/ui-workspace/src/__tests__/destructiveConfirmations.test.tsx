import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ControllerWorkbenchView } from '@/features/controller/ControllerWorkbenchView';
import { HostClientsAndAppsPanel } from '@/features/host/HostClientsAndAppsPanel';
import { syncLanguageFromBackend, tr } from '@/i18n';
import { initialMockBootstrap as fixture } from '@/lib/tauriMockFixture';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

const initial = store.getState();

afterEach(async () => {
  cleanup();
  store.setState(initial, true);
  localStorage.clear();
  await syncLanguageFromBackend('system', 'zh-CN');
});

describe('destructive action confirmations', () => {
  it.each(['en', 'zh-CN'] as const)(
    'gates paired and unpaired host removal behind ModalDialog in %s',
    async (lang) => {
      await syncLanguageFromBackend(lang);
      const pairedHost = {
        ...fixture.fleet[0],
        device_id: 'paired-studio-1',
        display_name: 'Studio {0} PC',
        endpoint: '192.168.10.22:47999',
        paired: true,
        is_self_host: false,
      };
      const unpairedHost = {
        ...fixture.fleet[0],
        device_id: 'unpaired-lab-2',
        display_name: 'Lab Node',
        endpoint: '10.0.0.88:47999',
        paired: false,
        connectable: false,
        is_self_host: false,
      };
      let resolveRemove!: () => void;
      const removeRemoteHost = vi.fn(
        () => new Promise<void>((resolve) => { resolveRemove = resolve; }),
      );
      store.setState({ fleet: [pairedHost, unpairedHost], fleetViewMode: 'cards', removeRemoteHost });
      render(<ControllerWorkbenchView />);

      const pairedBtn = screen.getByRole('button', { name: tr('devices.removeCustom', pairedHost.display_name) });
      expect(pairedBtn).toHaveAttribute('aria-haspopup', 'dialog');
      fireEvent.click(pairedBtn);
      expect(removeRemoteHost).not.toHaveBeenCalled();

      const dialog = screen.getByRole('dialog');
      expect(dialog).toHaveTextContent(tr('devices.removeConfirmTitle'));
      expect(dialog).toHaveTextContent(tr('devices.removePairedBody', pairedHost.display_name));
      expect(dialog).toHaveTextContent(pairedHost.endpoint);
      expect(dialog).toHaveAccessibleDescription(new RegExp(pairedHost.endpoint));

      // Cancel dismisses without calling store action
      fireEvent.click(within(dialog).getByRole('button', { name: tr('stream.cancel') }));
      expect(screen.queryByRole('dialog')).toBeNull();
      expect(removeRemoteHost).not.toHaveBeenCalled();

      // Escape dismisses without calling store action
      fireEvent.click(pairedBtn);
      expect(screen.getByRole('dialog')).toBeInTheDocument();
      fireEvent.keyDown(window, { key: 'Escape' });
      expect(screen.queryByRole('dialog')).toBeNull();
      expect(removeRemoteHost).not.toHaveBeenCalled();

      // Confirm invokes removeRemoteHost, locks dialog while pending, and closes on resolve
      fireEvent.click(pairedBtn);
      const confirmDialog = screen.getByRole('dialog');
      const confirmBtn = within(confirmDialog).getByRole('button', { name: tr('devices.removeConfirmAction') });
      const cancelBtn = within(confirmDialog).getByRole('button', { name: tr('stream.cancel') });
      fireEvent.click(confirmBtn);
      expect(removeRemoteHost).toHaveBeenCalledTimes(1);
      expect(removeRemoteHost).toHaveBeenCalledWith(pairedHost.device_id);
      expect(confirmBtn).toBeDisabled();
      expect(cancelBtn).toBeDisabled();
      fireEvent.keyDown(window, { key: 'Escape' });
      expect(screen.getByRole('dialog')).toBeInTheDocument();

      await act(async () => { resolveRemove(); });
      expect(screen.queryByRole('dialog')).toBeNull();

      // Unpaired host removal uses unpaired description and exact device_id
      const unpairedBtn = screen.getByRole('button', { name: tr('devices.removeUnpaired', unpairedHost.display_name) });
      expect(unpairedBtn).toHaveAttribute('aria-haspopup', 'dialog');
      fireEvent.click(unpairedBtn);
      const unpairedDialog = screen.getByRole('dialog');
      expect(unpairedDialog).toHaveTextContent(tr('devices.removeUnpairedBody', unpairedHost.display_name));
      expect(unpairedDialog).toHaveTextContent(unpairedHost.endpoint);
      fireEvent.click(within(unpairedDialog).getByRole('button', { name: tr('devices.removeConfirmAction') }));
      expect(removeRemoteHost).toHaveBeenCalledWith(unpairedHost.device_id);
      await act(async () => { resolveRemove(); });
      expect(screen.queryByRole('dialog')).toBeNull();
    },
  );

  it.each(['cards', 'compact'] as const)('does not remove a new host that reuses a confirmed device id in %s', async fleetViewMode => {
    const host = { ...fixture.fleet[0], device_id: 'paired-lab', paired: true, is_self_host: false };
    const removeRemoteHost = vi.fn().mockResolvedValue(undefined);
    store.setState({ fleet: [host], fleetViewMode, removeRemoteHost });
    render(<ControllerWorkbenchView />);
    fireEvent.click(screen.getByRole('button', { name: tr('devices.removeCustom', host.display_name) }));
    act(() => store.setState({ fleet: [{ ...host, ed25519_pubkey_hex: 'ab'.repeat(32) }] }));
    const dialog = screen.getByRole('dialog');
    fireEvent.click(within(dialog).getByRole('button', { name: tr('devices.removeConfirmAction') }));
    expect(await within(dialog).findByRole('alert')).toHaveTextContent(tr('devices.removeFailed'));
    expect(removeRemoteHost).not.toHaveBeenCalled();
  });

  it('keeps host removal modal open with role=alert on rejection', async () => {
    await syncLanguageFromBackend('en');
    const host = {
      ...fixture.fleet[0],
      device_id: 'custom-fail-1',
      display_name: 'Failing Host',
      endpoint: '192.168.1.99:47999',
      paired: true,
      is_self_host: false,
    };
    const removeRemoteHost = vi.fn().mockRejectedValueOnce(new Error('disk error'));
    store.setState({ fleet: [host], fleetViewMode: 'cards', removeRemoteHost });
    render(<ControllerWorkbenchView />);

    fireEvent.click(screen.getByRole('button', { name: tr('devices.removeCustom', host.display_name) }));
    const dialog = screen.getByRole('dialog');
    fireEvent.click(within(dialog).getByRole('button', { name: tr('devices.removeConfirmAction') }));

    const alert = await within(dialog).findByRole('alert');
    expect(alert).toHaveTextContent(tr('devices.removeFailed'));
    expect(screen.getByRole('dialog')).toBeInTheDocument();
  });

  it.each(['en', 'zh-CN'] as const)(
    'gates client revocation and shared app deletion in %s with active-session warning',
    async (lang) => {
      await syncLanguageFromBackend(lang);
      const onlineClient = {
        ...fixture.paired_clients[0],
        ed25519_pubkey_hex: 'aa'.repeat(32),
        display_name: 'Active Tablet',
        currently_connected: true,
      };
      const offlineClient = {
        ...fixture.paired_clients[0],
        ed25519_pubkey_hex: 'bb'.repeat(32),
        display_name: 'Spare Laptop',
        currently_connected: false,
      };
      const app = fixture.host_apps.find((a) => a.id !== 'desktop-main')!;
      const revokePairedClient = vi.fn().mockResolvedValue(undefined);
      const deleteHostApp = vi.fn().mockResolvedValue(undefined);
      store.setState({
        pairedClients: [onlineClient, offlineClient],
        hostApps: fixture.host_apps,
        revokePairedClient,
        deleteHostApp,
      });
      render(<HostClientsAndAppsPanel />);

      // Connected client shows disconnect warning
      const revokeOnlineBtn = screen.getByRole('button', { name: tr('access.revoke', onlineClient.display_name) });
      expect(revokeOnlineBtn).toHaveAttribute('aria-haspopup', 'dialog');
      fireEvent.click(revokeOnlineBtn);
      expect(revokePairedClient).not.toHaveBeenCalled();

      let dialog = screen.getByRole('dialog');
      expect(dialog).toHaveTextContent(tr('access.revokeConfirmTitle'));
      expect(dialog).toHaveTextContent(tr('access.revokeConfirmBody', onlineClient.display_name));
      expect(dialog).toHaveTextContent(tr('access.revokeConnectedWarning'));

      fireEvent.click(within(dialog).getByRole('button', { name: tr('stream.cancel') }));
      expect(screen.queryByRole('dialog')).toBeNull();
      expect(revokePairedClient).not.toHaveBeenCalled();

      // Offline client omits disconnect warning
      const revokeOfflineBtn = screen.getByRole('button', { name: tr('access.revoke', offlineClient.display_name) });
      fireEvent.click(revokeOfflineBtn);
      dialog = screen.getByRole('dialog');
      expect(dialog).toHaveTextContent(tr('access.revokeConfirmBody', offlineClient.display_name));
      expect(dialog).not.toHaveTextContent(tr('access.revokeConnectedWarning'));

      // Live store update flips currently_connected while dialog is open
      act(() => {
        store.setState({
          pairedClients: [onlineClient, { ...offlineClient, currently_connected: true }],
        });
      });
      expect(screen.getByRole('dialog')).toHaveTextContent(tr('access.revokeConnectedWarning'));

      // Confirm calls revokePairedClient with exact pubkey
      await act(async () => {
        fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: tr('access.revokeConfirmAction') }));
      });
      expect(revokePairedClient).toHaveBeenCalledTimes(1);
      expect(revokePairedClient).toHaveBeenCalledWith(offlineClient.ed25519_pubkey_hex);
      expect(screen.queryByRole('dialog')).toBeNull();

      // Shared app deletion
      fireEvent.click(screen.getByRole('button', { name: tr('access.manage') }));
      const deleteAppBtn = screen.getByRole('button', { name: tr('access.removeApp', app.name) });
      expect(deleteAppBtn).toHaveAttribute('aria-haspopup', 'dialog');
      fireEvent.click(deleteAppBtn);
      expect(deleteHostApp).not.toHaveBeenCalled();

      dialog = screen.getByRole('dialog');
      expect(dialog).toHaveTextContent(tr('access.removeAppConfirmTitle'));
      expect(dialog).toHaveTextContent(tr('access.removeAppConfirmBody', app.name));
      fireEvent.keyDown(window, { key: 'Escape' });
      expect(screen.queryByRole('dialog')).toBeNull();
      expect(deleteHostApp).not.toHaveBeenCalled();

      fireEvent.click(deleteAppBtn);
      await act(async () => {
        fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: tr('access.removeAppConfirmAction') }));
      });
      expect(deleteHostApp).toHaveBeenCalledTimes(1);
      expect(deleteHostApp).toHaveBeenCalledWith(app.id);
      expect(screen.queryByRole('dialog')).toBeNull();
    },
  );

  it('handles rejection and background target removal safely in HostClientsAndAppsPanel', async () => {
    await syncLanguageFromBackend('en');
    const client = {
      ...fixture.paired_clients[0],
      ed25519_pubkey_hex: 'cc'.repeat(32),
      display_name: 'Transient Client',
      currently_connected: true,
    };
    const app = fixture.host_apps.find((a) => a.id !== 'desktop-main')!;
    const revokePairedClient = vi.fn().mockRejectedValueOnce(new Error('ipc offline'));
    const deleteHostApp = vi.fn().mockRejectedValueOnce(new Error('ipc offline'));
    store.setState({
      pairedClients: [client],
      hostApps: fixture.host_apps,
      revokePairedClient,
      deleteHostApp,
    });
    render(<HostClientsAndAppsPanel />);

    // Open revoke dialog, remove client in background, then fail confirm
    fireEvent.click(screen.getByRole('button', { name: tr('access.revoke', client.display_name) }));
    act(() => { store.setState({ pairedClients: [] }); });
    const revokeDialog = screen.getByRole('dialog');
    expect(revokeDialog).toHaveTextContent(client.display_name);
    fireEvent.click(within(revokeDialog).getByRole('button', { name: tr('access.revokeConfirmAction') }));
    expect(await within(revokeDialog).findByRole('alert')).toHaveTextContent(tr('access.revokeFailed'));
    fireEvent.click(within(revokeDialog).getByRole('button', { name: tr('stream.cancel') }));
    expect(screen.queryByRole('dialog')).toBeNull();

    // Shared app deletion rejection keeps dialog open with alert
    fireEvent.click(screen.getByRole('button', { name: tr('access.manage') }));
    fireEvent.click(screen.getByRole('button', { name: tr('access.removeApp', app.name) }));
    const appDialog = screen.getByRole('dialog');
    fireEvent.click(within(appDialog).getByRole('button', { name: tr('access.removeAppConfirmAction') }));
    expect(await within(appDialog).findByRole('alert')).toHaveTextContent(tr('access.removeAppFailed'));
    expect(screen.getByRole('dialog')).toBeInTheDocument();
  });
});
