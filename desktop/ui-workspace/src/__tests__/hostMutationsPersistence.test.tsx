import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DeviceAppListView } from '@/features/controller/DeviceDetailViews';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import { HostCenterView } from '@/features/host/HostCenterView';
import { HostClientsAndAppsPanel } from '@/features/host/HostClientsAndAppsPanel';
import { HostSettingsCenterView } from '@/features/host/HostSettingsCenterView';
import { JoinMeshNetworkModal } from '@/features/network/JoinMeshNetworkModal';
import { tr } from '@/i18n';
import * as bridge from '@/lib/tauriBridge';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import { pendingPreferences } from '@/store/controllerPreferences';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { DEFAULT_STREAM_PRESET } from '@/store/workbenchTypes';

function resetStore(overrides: Partial<ReturnType<typeof useWorkbenchStore.getState>> = {}) {
  const fixture = structuredClone(initialMockBootstrap);
  useWorkbenchStore.setState({
    ready: true,
    controllerReady: true,
    activeSection: 'host',
    deviceSubView: { mode: 'none', deviceId: null },
    hostStatus: { ...fixture.host_status },
    hostDiagnostics: fixture.host_diagnostics ? { ...fixture.host_diagnostics } : null,
    hostConfig: { ...fixture.host_config },
    dirtyConfigPatch: {},
    hostMutationPending: {},
    hostMutationError: null,
    pairedClients: structuredClone(fixture.paired_clients),
    hostApps: structuredClone(fixture.host_apps),
    fleet: structuredClone(fixture.fleet),
    streamPreset: { ...DEFAULT_STREAM_PRESET, downloadDir: fixture.default_download_dir ?? '' },
    devicePresets: {},
    deviceOverrides: {},
    settingsTarget: null,
    settingsError: null,
    customAppsByHost: {},
    ...overrides,
  });
}

describe('host mutations and settings persistence', () => {
  beforeEach(() => {
    localStorage.clear();
    resetStore();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('preserves concurrent dirtyConfigPatch edits made while commitConfigPatch is in flight', async () => {
    let resolveSave!: (value: Record<string, unknown>) => void;
    const savePromise = new Promise<Record<string, unknown>>((resolve) => {
      resolveSave = resolve;
    });

    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
      if (cmd === 'host_save_config') return savePromise;
      return {} as never;
    });

    const store = useWorkbenchStore.getState;
    store().stageConfigField('vsp_quic_port', 48000);
    store().stageConfigField('max_bitrate', 80000);

    const commitPromise = store().commitConfigPatch();

    // User edits a third field AND updates max_bitrate to a newer value while save is in flight
    store().stageConfigField('sunshine_name', 'Edited-Mid-Save');
    store().stageConfigField('max_bitrate', 95000);

    resolveSave({
      ...store().hostConfig,
      vsp_quic_port: 48000,
      max_bitrate: 80000,
    });
    await commitPromise;

    expect(store().dirtyConfigPatch).toEqual({
      sunshine_name: 'Edited-Mid-Save',
      max_bitrate: 95000,
    });
  });

  it('shows an error alert and preserves dirtyConfigPatch in HostAdvancedCatalogPanel when host IPC is offline', async () => {
    resetStore({
      hostStatus: {
        ...structuredClone(initialMockBootstrap.host_status),
        ipc_connected: false,
      },
      dirtyConfigPatch: { max_bitrate: 75000 },
    });

    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
      if (cmd === 'host_save_config') throw new Error('offline');
      return {} as never;
    });

    render(<HostAdvancedCatalogPanel />);
    const saveButton = screen.getByRole('button', { name: tr('advanced.save') });
    expect(saveButton).toBeDisabled();

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(tr('advanced.offline'));
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({ max_bitrate: 75000 });
    expect(screen.getByRole('button', { name: tr('host.startService') })).toBeVisible();
  });

  it('keeps JoinMeshNetworkModal open with an alert when host_save_config fails', async () => {
    resetStore({
      hostStatus: {
        ...structuredClone(initialMockBootstrap.host_status),
        ipc_connected: false,
      },
    });

    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd, args) => {
      if (cmd === 'validate_easytier_uris') {
        return bridge.validateEasyTierUrisLocal((args as bridge.DesktopCommandArgs['validate_easytier_uris']).rawUris);
      }
      if (cmd === 'host_save_config') {
        throw new Error('host offline');
      }
      return {} as never;
    });

    const onClose = vi.fn();
    render(
      <JoinMeshNetworkModal
        open
        onClose={onClose}
        initialMeshName="studio-mesh"
        initialPeers="tcp://example.invalid:11010"
      />,
    );

    const dialog = screen.getByRole('dialog');
    const joinButton = within(dialog).getByRole('button', { name: tr('join.join') });
    fireEvent.click(joinButton);

    await waitFor(() => {
      expect(within(dialog).getByRole('alert')).toHaveTextContent(tr('host.serviceStopped'));
    });
    expect(onClose).not.toHaveBeenCalled();
  });

  it('surfaces alerts in HostCenterView and HostClientsAndAppsPanel and preserves app draft on failure', async () => {
    resetStore({
      hostStatus: {
        ...structuredClone(initialMockBootstrap.host_status),
        ipc_connected: false,
        client_connected: true,
        input_paused: false,
      },
    });

    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
      if (
        cmd === 'host_set_pause_input' ||
        cmd === 'host_update_client_permissions' ||
        cmd === 'host_save_app'
      ) {
        throw new Error('offline');
      }
      return {} as never;
    });

    const { unmount } = render(<HostCenterView />);
    fireEvent.click(screen.getByRole('button', { name: tr('host.pauseInput') }));

    await waitFor(() => {
      const alerts = screen.getAllByRole('alert');
      expect(alerts.some((el) => el.textContent?.includes(tr('host.serviceStopped')))).toBe(true);
    });
    expect(useWorkbenchStore.getState().hostStatus?.input_paused).toBe(false);
    unmount();

    render(<HostClientsAndAppsPanel />);
    const client = useWorkbenchStore.getState().pairedClients[0];
    const permButton = screen.getByRole('button', {
      name: tr('access.permissionFor', tr('access.input'), client.display_name),
    });
    fireEvent.click(permButton);

    await waitFor(() => {
      expect(screen.getByRole('alert')).toHaveTextContent(tr('host.serviceStopped'));
    });

    // Open app library and try to save a new host app while offline; inputs must be preserved
    fireEvent.click(screen.getByRole('button', { name: tr('access.manage') }));
    const nameInput = screen.getByLabelText(tr('applications.name'));
    const cmdInput = screen.getByLabelText(tr('access.command'));
    fireEvent.change(nameInput, { target: { value: 'Blender' } });
    fireEvent.change(cmdInput, { target: { value: '/usr/bin/blender' } });
    fireEvent.click(screen.getByRole('button', { name: tr('access.add') }));

    await waitFor(() => {
      expect(screen.getAllByRole('alert').length).toBeGreaterThanOrEqual(2);
    });
    expect(nameInput).toHaveValue('Blender');
    expect(cmdInput).toHaveValue('/usr/bin/blender');
  });

  it('rolls back addCustomRemoteApp on IPC failure, keeps modal open with error, and renders persisted tile.cmd', async () => {
    const targetDevice = structuredClone(initialMockBootstrap.fleet[0]);
    targetDevice.apps.push({
      app_id: 202,
      title: 'Persisted Tool',
      category: 'custom',
      supports_hdr10: false,
      cmd: 'C:\\Tools\\tool.exe --fast',
    });

    resetStore({
      fleet: [targetDevice],
      deviceSubView: { mode: 'apps', deviceId: targetDevice.device_id },
    });

    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
      if (cmd === 'register_remote_custom_app') {
        throw new Error('store write failed');
      }
      return {} as never;
    });

    render(<DeviceAppListView />);
    expect(screen.getByText('C:\\Tools\\tool.exe --fast')).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: tr('applications.addCustom') }));
    const dialog = screen.getByRole('dialog');
    fireEvent.change(within(dialog).getByPlaceholderText(tr('applications.example')), {
      target: { value: 'Godot' },
    });
    fireEvent.change(within(dialog).getByLabelText(tr('applications.path')), {
      target: { value: '/opt/godot' },
    });
    fireEvent.click(within(dialog).getByRole('button', { name: tr('applications.add') }));

    await waitFor(() => {
      expect(within(dialog).getByRole('alert')).toBeVisible();
    });
    expect(screen.getByRole('dialog')).toBeVisible();
    expect(useWorkbenchStore.getState().customAppsByHost[targetDevice.device_id]).toBeUndefined();
    expect(JSON.parse(localStorage.getItem('vvremote-custom-remote-apps') || '{}')).toEqual({});
  });

  it('persists manually typed downloadDir on blur/Enter and preserves it across bootstrap reload', async () => {
    const invokeSpy = vi.spyOn(bridge, 'invokeDesktopCommand');
    render(<HostSettingsCenterView />);

    const dirInput = screen.getByLabelText(tr('settings.downloadFolder'));
    const nextDir = 'D:\\Incoming\\VVRemote';
    fireEvent.change(dirInput, { target: { value: nextDir } });
    fireEvent.blur(dirInput);

    await act(async () => {
      await pendingPreferences();
    });

    await waitFor(() => {
      expect(invokeSpy).toHaveBeenCalledWith('save_controller_settings', {
        hostKey: null,
        settings: { downloadDir: nextDir },
      });
      expect(invokeSpy).toHaveBeenCalledWith('host_save_config', {
        patch: { vsp_file_transfer_dir: nextDir },
      });
    });

    await act(async () => {
      await useWorkbenchStore.getState().bootstrap('changed');
    });

    expect(useWorkbenchStore.getState().streamPreset.downloadDir).toBe(nextDir);
  });

  it('preserves cards when the host reports an unsuccessful mutation in a valid IPC response', async () => {
    const state = useWorkbenchStore.getState;
    const { pairedClients, hostApps, fleet } = state();
    vi.spyOn(bridge, 'invokeDesktopCommand')
      .mockResolvedValueOnce({ revoked: false })
      .mockResolvedValueOnce({ deleted: false })
      .mockResolvedValueOnce({ removed: false });
    await expect(state().revokePairedClient(pairedClients[0].ed25519_pubkey_hex)).rejects.toThrow();
    await expect(state().deleteHostApp(hostApps[0].id)).rejects.toThrow();
    await expect(state().removeRemoteHost(fleet[0].device_id)).rejects.toThrow();
    expect(state().pairedClients).toBe(pairedClients);
    expect(state().hostApps).toBe(hostApps);
    expect(state().fleet).toBe(fleet);
    expect(state().hostMutationPending).toEqual({});
  });
});
