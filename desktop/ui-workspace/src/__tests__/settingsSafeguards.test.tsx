import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ControllerWorkbenchView } from '@/features/controller/ControllerWorkbenchView';
import { HostCenterView } from '@/features/host/HostCenterView';
import { HostSettingsCenterView } from '@/features/host/HostSettingsCenterView';
import { tr } from '@/i18n';
import * as bridge from '@/lib/tauriBridge';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import { pendingPreferences } from '@/store/controllerPreferences';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const state = useWorkbenchStore.getState;
const initial = state();
const pc = initialMockBootstrap.fleet.find(item => item.paired && !item.is_self_host)!;
const key = pc.ed25519_pubkey_hex.toLowerCase();
const startup = { enabled: false, service_registered: false, user_logon_registered: false };

beforeEach(() => {
  useWorkbenchStore.setState({
    fleet: [pc], hostStatus: { ...initialMockBootstrap.host_status, os_family: 'windows' },
    autostartStatus: startup,
    devicePresets: { [key]: { ...initial.streamPreset, fps: 60, experimentRequests: -1 } },
    deviceOverrides: { [key]: ['fps'] },
  });
});

afterEach(async () => {
  cleanup();
  await pendingPreferences();
  vi.restoreAllMocks();
  useWorkbenchStore.setState(initial);
});

async function defaultsDialog() {
  render(<ControllerWorkbenchView />);
  fireEvent.click(screen.getByRole('button', { name: new RegExp(tr('connection.defaults')) }));
  const dialog = within(screen.getByRole('dialog', { name: tr('settings.tabStreaming') }));
  await dialog.findByLabelText(tr('stream.editTarget'));
  return dialog;
}

describe('default settings dialog', () => {
  it('edits only the selected host, including inheritance, without changing page navigation', async () => {
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockResolvedValue(undefined);
    const dialog = await defaultsDialog();
    const select = dialog.getByLabelText(tr('stream.editTarget'));
    fireEvent.change(dialog.getByLabelText(tr('stream.bitrateRange')), { target: { value: '42' } });
    fireEvent.change(select, { target: { value: key } });
    expect(state().deviceSubView).toEqual({ mode: 'none', deviceId: null });
    expect(state().settingsTarget).toBeNull();
    expect(dialog.getByLabelText(tr('stream.bitrateRange'))).toHaveValue(initial.streamPreset.bitrateKbps / 1000);
    const fps = dialog.getByLabelText(tr('stream.fpsLimit'));
    expect(fps).toHaveValue('60');
    fireEvent.change(fps, { target: { value: '90' } });
    expect(state().devicePresets[key].fps).toBe(90);
    expect(state().streamPreset.fps).toBe(initial.streamPreset.fps);
    fireEvent.click(dialog.getByRole('button', { name: tr('stream.manageOverrides', 1) }));
    const follow = within(screen.getByRole('dialog', { name: tr('stream.followChoose') }));
    fireEvent.click(follow.getByRole('button', { name: tr('stream.selectAll') }));
    fireEvent.click(follow.getByRole('button', { name: tr('stream.applyDefaults') }));
    expect(state().deviceOverrides[key]).toEqual([]);
    fireEvent.change(select, { target: { value: '' } });
    fireEvent.change(dialog.getByLabelText(tr('stream.fpsLimit')), { target: { value: '120' } });
    expect(state().activeSection).toBe('controller');
    expect(state().devicePresets[key].fps).toBe(120);
    expect(state().streamPreset.fps).toBe(120);
    await act(async () => { await pendingPreferences(); });
    expect(invoke.mock.calls.map(([, args]) => args)).toEqual([
      { hostKey: key, settings: { fps: 90 } },
      { hostKey: key, settings: { fps: null } },
      { hostKey: null, settings: { fps: 120 } },
    ]);
  });

  it('discards drafts across routes and falls back to defaults if the selected key disappears', async () => {
    const dialog = await defaultsDialog();
    fireEvent.change(dialog.getByLabelText(tr('stream.editTarget')), { target: { value: key } });
    const bitrate = () => dialog.getByLabelText(tr('stream.bitrateRange'));
    fireEvent.change(bitrate(), { target: { value: '42' } });
    fireEvent.click(dialog.getByRole('tab', { name: tr('stream.routeP2p') }));
    expect(bitrate()).toHaveValue(initial.streamPreset.bitrateKbps / 1000);
    fireEvent.change(bitrate(), { target: { value: '33' } });
    act(() => useWorkbenchStore.setState({ fleet: [{ ...pc, paired: false }] }));
    expect(dialog.getByLabelText(tr('stream.editTarget'))).toHaveValue('');
    expect(bitrate()).toHaveValue(initial.streamPreset.bitrateKbps / 1000);
    act(() => useWorkbenchStore.setState({ fleet: [pc] }));
    expect(dialog.getByLabelText(tr('stream.editTarget'))).toHaveValue('');
    expect(state().deviceOverrides[key]).toEqual(['fps']);
    expect(state().streamPreset.p2pBitrateKbps).toBe(0);
  });

  it('rolls back a late failure only on its own target and keeps the next save', async () => {
    vi.spyOn(bridge, 'invokeDesktopCommand').mockRejectedValueOnce(new Error('disk full'))
      .mockResolvedValue(undefined);
    const dialog = await defaultsDialog();
    const select = dialog.getByLabelText(tr('stream.editTarget'));
    const fps = dialog.getByLabelText(tr('stream.fpsLimit'));
    fireEvent.change(select, { target: { value: key } });
    fireEvent.change(fps, { target: { value: '90' } });
    fireEvent.change(select, { target: { value: '' } });
    fireEvent.change(fps, { target: { value: '120' } });
    await act(async () => { await pendingPreferences(); });
    expect(fps).toHaveValue('120');
    expect(dialog.queryByRole('alert')).toBeNull();
    fireEvent.change(select, { target: { value: key } });
    expect(fps).toHaveValue('60');
    expect(dialog.getByRole('alert')).toHaveTextContent(tr('errors.settingsSaveFailed'));
    fireEvent.click(dialog.getByRole('button', { name: tr('connection.close') }));
    fireEvent.click(screen.getByRole('button', { name: new RegExp(tr('connection.defaults')) }));
    expect(await screen.findByLabelText(tr('stream.editTarget'))).toHaveValue('');
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('does not show a superseded failure when a later retry saved the same field', async () => {
    vi.spyOn(bridge, 'invokeDesktopCommand').mockRejectedValueOnce(new Error('disk full'))
      .mockResolvedValue(undefined);
    const dialog = await defaultsDialog();
    const fps = dialog.getByLabelText(tr('stream.fpsLimit'));
    fireEvent.change(fps, { target: { value: '90' } });
    fireEvent.change(fps, { target: { value: '120' } });
    await act(async () => { await pendingPreferences(); });
    expect(fps).toHaveValue('120');
    expect(dialog.queryByRole('alert')).toBeNull();
  });

  it('still reports a failed write if the next edit saves a different field', async () => {
    vi.spyOn(bridge, 'invokeDesktopCommand').mockRejectedValueOnce(new Error('disk full'))
      .mockResolvedValue(undefined);
    const dialog = await defaultsDialog();
    fireEvent.change(dialog.getByLabelText(tr('stream.fpsLimit')), { target: { value: '90' } });
    fireEvent.change(dialog.getByLabelText(tr('stream.codec')), { target: { value: 'av1' } });
    await act(async () => { await pendingPreferences(); });
    expect(state().streamPreset).toMatchObject({ fps: initial.streamPreset.fps, codec: 'av1' });
    expect(dialog.getByRole('alert')).toHaveTextContent(tr('errors.settingsSaveFailed'));
  });
});

describe('local preference failures', () => {
  it('reports a startup request that returned a different state', async () => {
    vi.spyOn(bridge, 'invokeDesktopCommand').mockResolvedValue(startup);
    render(<HostCenterView />);
    const toggle = screen.getByRole('switch', { name: tr('settings.startup') });
    await act(async () => { fireEvent.click(toggle); });
    expect(toggle).not.toBeChecked();
    expect(screen.getByRole('alert')).toHaveTextContent(tr('settings.startupUnchanged'));
  });

  it('distinguishes Windows user opt-out from system-wide automatic service startup', async () => {
    useWorkbenchStore.setState({ autostartStatus: { ...startup, enabled: true, service_registered: true } });
    vi.spyOn(bridge, 'invokeDesktopCommand').mockResolvedValue({ ...startup, service_registered: true });
    render(<HostCenterView />);
    const toggle = screen.getByRole('switch', { name: tr('settings.startup') });
    await act(async () => { fireEvent.click(toggle); });
    expect(toggle).not.toBeChecked();
    expect(screen.getByRole('alert')).toHaveTextContent(tr('settings.startupServiceActive'));
  });

  it('disables startup during a write, handles a rejected command and allows retry', async () => {
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockRejectedValueOnce(new Error('denied'))
      .mockResolvedValue({ ...startup, enabled: true, user_logon_registered: true });
    render(<HostCenterView />);
    const toggle = screen.getByRole('switch', { name: tr('settings.startup') });
    fireEvent.click(toggle);
    expect(toggle).toBeDisabled();
    fireEvent.click(toggle);
    await act(async () => { await pendingPreferences(); });
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(toggle).toBeEnabled();
    expect(toggle).not.toBeChecked();
    expect(screen.getByRole('alert')).toHaveTextContent(tr('settings.startupFailed'));
    fireEvent.click(toggle);
    await act(async () => { await pendingPreferences(); });
    expect(invoke).toHaveBeenCalledTimes(2);
    expect(toggle).toBeChecked();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('attributes a directory write failure to local storage and skips the host write', async () => {
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockRejectedValue({
      code: 'settings.saveFailed', technical_detail: 'disk full',
    });
    render(<HostSettingsCenterView />);
    const input = screen.getByLabelText(tr('settings.downloadFolder'));
    fireEvent.change(input, { target: { value: 'D:\\Incoming' } });
    fireEvent.blur(input);
    await act(async () => { await pendingPreferences(); });
    expect(screen.getByRole('alert')).not.toHaveTextContent(tr('errors.network'));
    expect(screen.getByRole('alert')).toHaveTextContent(tr('settings.folderSaveFailed'));
    expect(screen.getByRole('alert').querySelector('details')).toHaveTextContent('disk full');
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(state().streamPreset.downloadDir).toBe(initial.streamPreset.downloadDir);
    expect(input).toHaveValue('D:\\Incoming');
  });

  it('keeps a local directory after a host sync failure and can retry the same path', async () => {
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new Error('host offline')).mockResolvedValue({});
    render(<HostSettingsCenterView />);
    const input = screen.getByLabelText(tr('settings.downloadFolder'));
    const path = 'D:\\Incoming';
    fireEvent.change(input, { target: { value: path } });
    fireEvent.keyDown(input, { key: 'Enter' });
    fireEvent.blur(input);
    await act(async () => { await pendingPreferences(); });
    expect(invoke).toHaveBeenCalledTimes(2);
    expect(state().streamPreset.downloadDir).toBe(path);
    expect(state().hostMutationError).toBeNull();
    expect(screen.getByRole('alert')).toHaveTextContent(tr('settings.folderSyncFailed'));
    fireEvent.keyDown(input, { key: 'Enter' });
    await act(async () => { await pendingPreferences(); });
    expect(invoke).toHaveBeenCalledTimes(4);
    expect(screen.getByText(tr('settings.savedFolder', path))).toBeVisible();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('serializes directory changes, keeping later drafts and unrelated profile errors intact', async () => {
    const profileError = { message: 'stream settings failed' };
    useWorkbenchStore.setState({ settingsError: profileError });
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new Error('host offline')).mockResolvedValue({});
    render(<HostSettingsCenterView />);
    const input = screen.getByLabelText(tr('settings.downloadFolder'));
    for (const path of ['D:\\First', 'D:\\Second']) {
      fireEvent.change(input, { target: { value: path } });
      fireEvent.keyDown(input, { key: 'Enter' });
    }
    fireEvent.change(input, { target: { value: 'D:\\Draft' } });
    await act(async () => { await pendingPreferences(); });
    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual([
      'save_controller_settings', 'host_save_config', 'save_controller_settings', 'host_save_config',
    ]);
    expect(state().streamPreset.downloadDir).toBe('D:\\Second');
    expect(state().settingsError).toBe(profileError);
    expect(input).toHaveValue('D:\\Draft');
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByText(tr('settings.savedFolder', 'D:\\Second'))).toBeNull();
  });

  it('distinguishes cancelling a folder selection from an error and ignores an obsolete pick', async () => {
    vi.spyOn(bridge, 'hasTauriInternals').mockReturnValue(true);
    const pick = vi.fn().mockResolvedValueOnce({ ok: false, cancelled: true })
      .mockRejectedValueOnce(new Error('dialog unavailable'))
      .mockResolvedValueOnce({ ok: true, cancelled: false, path: 'D:\\First' });
    const save = vi.fn();
    useWorkbenchStore.setState({ pickTransferDirectory: pick, saveDownloadDirectory: save });
    render(<HostSettingsCenterView />);
    const change = screen.getByRole('button', { name: tr('settings.changeFolder') });
    await act(async () => { fireEvent.click(change); });
    expect(screen.queryByRole('alert')).toBeNull();
    await act(async () => { fireEvent.click(change); });
    expect(screen.getByRole('alert')).toHaveTextContent(tr('settings.folderPickFailed'));
    const input = screen.getByLabelText(tr('settings.downloadFolder'));
    await act(async () => {
      fireEvent.click(change);
      fireEvent.change(input, { target: { value: 'D:\\Draft' } });
    });
    expect(input).toHaveValue('D:\\Draft');
    expect(save).not.toHaveBeenCalled();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('does not commit a picker response after its settings page closes', async () => {
    vi.spyOn(bridge, 'hasTauriInternals').mockReturnValue(true);
    const save = vi.fn();
    const pick = vi.fn().mockResolvedValue({ ok: true, cancelled: false, path: 'D:\\Obsolete' });
    useWorkbenchStore.setState({ pickTransferDirectory: pick, saveDownloadDirectory: save });
    const view = render(<HostSettingsCenterView />);
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: tr('settings.changeFolder') }));
      view.unmount();
    });
    expect(pick).toHaveBeenCalledOnce();
    expect(save).not.toHaveBeenCalled();
  });
});
