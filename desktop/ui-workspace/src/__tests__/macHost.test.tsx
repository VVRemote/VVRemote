import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import { HostClientsAndAppsPanel } from '@/features/host/HostClientsAndAppsPanel';
import { HostCenterView } from '@/features/host/HostCenterView';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import * as bridge from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const initial = useWorkbenchStore.getState();
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  useWorkbenchStore.setState(initial);
});

describe('Mac host', () => {
  const hostStatus = { ...initialMockBootstrap.host_status, os_family: 'macos' };
  it('requests each grant only on a click and reads changes after returning from System Settings', async () => {
    const preview = vi.fn().mockResolvedValue(undefined);
    const autostart = vi.fn().mockResolvedValue({ enabled: true, service_registered: false, user_logon_registered: true });
    const save = vi.fn().mockResolvedValue(undefined);
    useWorkbenchStore.setState({ hostStatus, captureLocalHostPreview: preview, toggleAutostart: autostart,
      commitScopedConfigPatch: save });
    vi.spyOn(bridge, 'hasTauriInternals').mockReturnValue(true);
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockResolvedValue({screen: false, input: false});
    render(<HostCenterView />);
    expect(invoke).toHaveBeenCalledWith('macos_host_permissions', {request: null});
    expect(preview).not.toHaveBeenCalled();
    expect(screen.queryByRole('switch', {name: '隐私黑屏'})).toBeNull();
    const allow = screen.getByRole('button', {name:'授权屏幕与系统录音'});
    await waitFor(() => expect(allow).toBeEnabled());
    invoke.mockResolvedValue({screen: true, input: false});
    fireEvent.click(allow);
    expect(invoke).toHaveBeenLastCalledWith('macos_host_permissions', {request: 'screen'});
    expect(await screen.findByText('已授权')).toBeVisible();
    const input = screen.getByRole('button', {name:'授权辅助功能'});
    fireEvent.click(input);
    expect(invoke).toHaveBeenLastCalledWith('macos_host_permissions', {request: 'input'});
    invoke.mockResolvedValue({screen: true, input: true});
    fireEvent.focus(window);
    await waitFor(() => expect(screen.getAllByText('已授权')).toHaveLength(2));
    expect(invoke).toHaveBeenLastCalledWith('macos_host_permissions', {request: null});
    expect(preview).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(screen.getByRole('switch', {name:'登录后自动启动'})); });
    expect(autostart).toHaveBeenCalledWith(true);
    expect(save).not.toHaveBeenCalled();
  });

  it('filters unsupported settings in categories and search', () => {
    useWorkbenchStore.setState({ hostStatus });
    render(<HostAdvancedCatalogPanel />);
    fireEvent.click(screen.getByRole('switch', { name: '显示配置键' }));
    expect(screen.getByText('max_bitrate')).toBeVisible();
    expect(screen.queryByRole('button', {name:'画面采集'})).toBeNull();
    const search = screen.getByRole('textbox');
    fireEvent.change(search, {target:{value:'winlogon'}});
    expect(screen.queryByText('vsp_allow_winlogon_secure_desktop')).toBeNull();
    fireEvent.change(search, {target:{value:'easytier_listener_port'}});
    expect(screen.getByText('easytier_listener_port')).toBeVisible();
    fireEvent.change(search, {target:{value:'vsp_'}});
    expect(screen.getByText('vsp_zero_tax_dynamic_fec')).toBeVisible();
    expect(screen.queryByText('vsp_ltr_frame_repair')).toBeNull();
  });
});

it('keeps Windows startup independent of stream permissions and removes the retired controls', async () => {
  const toggleAutostart = vi.fn().mockResolvedValue({ enabled: true, service_registered: true, user_logon_registered: true });
  const save = vi.fn().mockResolvedValue(undefined);
  useWorkbenchStore.setState({
    hostStatus: {...initialMockBootstrap.host_status, os_family: 'windows'},
    hostConfig: {vsp_allow_winlogon_secure_desktop: true},
    pairedClients: [{ed25519_pubkey_hex:'ac'.repeat(32),display_name:'Tablet',
      permissions_mask:0xff,currently_connected:true,last_seen_unix_sec:1}],
    autostartStatus: null, toggleAutostart, commitScopedConfigPatch:save,
  });
  const {unmount}=render(<HostCenterView/>);
  const startup=screen.getByRole('switch',{name:'开机自启动'});
  expect(startup).not.toBeChecked();
  await act(async () => { fireEvent.click(startup); });
  expect(toggleAutostart).toHaveBeenCalledWith(true);
  expect(save).not.toHaveBeenCalled();
  unmount();
  const devices=render(<HostClientsAndAppsPanel/>);
  expect(screen.getByText('Tablet')).toBeVisible();
  expect(screen.queryByText('管理员权限')).toBeNull();
  devices.unmount();
  render(<HostAdvancedCatalogPanel/>);
  fireEvent.click(screen.getByRole('switch', { name: '显示配置键' }));
  fireEvent.change(screen.getByRole('textbox'),{target:{value:'winlogon'}});
  expect(screen.queryByText('vsp_allow_winlogon_secure_desktop')).toBeNull();
  expect(screen.queryByText(/允许操作 UAC/)).toBeNull();
  fireEvent.change(screen.getByRole('textbox'), {target: {value: 'vsp_'}});
  expect(screen.getByText('vsp_zero_tax_dynamic_fec')).toBeVisible();
  expect(screen.queryByText('vsp_ltr_frame_repair')).toBeNull();
});
