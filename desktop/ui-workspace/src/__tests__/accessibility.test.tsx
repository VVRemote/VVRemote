import { StrictMode, useState } from 'react';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { App } from '@/App';
import { ModalDialog } from '@/components/ui/Primitives';
import { ControllerSettingsCard } from '@/features/controller/ControllerSettingsCard';
import { AuthorizedDeviceName } from '@/features/host/AuthorizedDeviceName';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import { ControllerNetworkCard } from '@/features/network/ControllerNetworkCard';
import { JoinMeshNetworkModal } from '@/features/network/JoinMeshNetworkModal';
import { AppUpdateBanner } from '@/features/update/AppUpdateBanner';
import { useAppUpdaterStore } from '@/features/update/useAppUpdater';
import { DEFAULT_EASYTIER_BOOTSTRAP_PEER } from '@/generated/vspConstants';
import { syncLanguageFromBackend, tr } from '@/i18n';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import { pendingPreferences } from '@/store/controllerPreferences';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { DEFAULT_STREAM_PRESET } from '@/store/workbenchTypes';

beforeEach(async () => {
  localStorage.clear();
  await syncLanguageFromBackend('zh-CN');
  useWorkbenchStore.setState({
    activeSection: 'controller', fleetViewMode: 'cards',
    deviceSubView: { mode: 'none', deviceId: null }, settingsTarget: null,
    streamPreset: { ...DEFAULT_STREAM_PRESET }, hostConfig: {}, dirtyConfigPatch: {},
  });
  useAppUpdaterStore.setState({
    ignoredVersion: '', dismissedSessionVersion: '', checking: false,
    installing: false, downloadPhase: 'idle', downloadPercent: null,
    report: null, feedback: null,
  });
});

it('keeps one tab stop per group, links tabs to panels and skips locked audio modes', async () => {
  render(<ControllerSettingsCard />);
  const tabs = screen.getAllByRole('tab');
  expect(tabs.map(tab => tab.tabIndex)).toEqual([0, -1, -1]);
  expect(screen.getByRole('tablist')).toHaveAccessibleName();
  const bitrate = screen.getByRole('spinbutton', { name: tr('stream.bitrate') });
  bitrate.focus();
  fireEvent.change(bitrate, { target: { value: '350' } });
  fireEvent.keyDown(bitrate, { key: 'Enter' });
  expect(bitrate).toHaveFocus();
  expect(bitrate).toHaveValue(250);
  act(() => tabs[0].focus());
  fireEvent.keyDown(tabs[0], { key: 'ArrowLeft' });
  expect(tabs[2]).toHaveFocus();
  expect(tabs[2]).toHaveAttribute('aria-selected', 'true');
  expect(screen.getByRole('tabpanel')).toHaveAccessibleName(tr('stream.routeRelay'));
  for (const tab of tabs) {
    const panel = document.getElementById(tab.getAttribute('aria-controls')!);
    expect(panel).toHaveAttribute('aria-labelledby', tab.id);
  }
  fireEvent.keyDown(tabs[2], { key: 'Home' });
  fireEvent.keyDown(tabs[0], { key: 'ArrowRight' });
  expect(tabs[1]).toHaveFocus();
  fireEvent.keyDown(tabs[1], { key: 'End' });
  expect(tabs[2]).toHaveFocus();
  const radios = screen.getAllByRole('radio');
  radios[0].focus();
  fireEvent.keyDown(radios[0], { key: 'ArrowUp' });
  expect(radios[2]).toHaveFocus();
  expect(radios[2]).toBeChecked();
  expect(radios.map(radio => radio.tabIndex)).toEqual([-1, -1, 0]);
  fireEvent.click(screen.getByRole('switch', { name: tr('stream.privacy') }));
  radios[0].focus();
  fireEvent.keyDown(radios[0], { key: 'ArrowDown' });
  expect(radios[0]).toHaveFocus();
  expect(useWorkbenchStore.getState().streamPreset.audioOutputMode).toBe('both');
  await act(async () => { await pendingPreferences(); });
});

function StackedDialogs() {
  const [outer, setOuter] = useState(false);
  const [inner, setInner] = useState(false);
  return <>
    <button onClick={() => setOuter(true)}>Open</button>
    <ModalDialog open={outer} title="Outer" onClose={() => setOuter(false)}>
      <button onClick={() => setInner(true)}>Next</button>
      <input hidden /><fieldset disabled><input /></fieldset>
    </ModalDialog>
    <ModalDialog open={inner} title="Inner" onClose={() => setInner(false)}>
      <input aria-label="First" />
      <a href="#help">Help</a>
      <button hidden>Hidden</button><button tabIndex={-1}>Excluded</button>
    </ModalDialog>
  </>;
}

it('confines focus to the top dialog, handles reverse Tab and restores both openers', () => {
  render(<StrictMode><StackedDialogs /></StrictMode>);
  const opener = screen.getByText('Open');
  opener.focus();
  fireEvent.click(opener);
  const outer = screen.getByRole('dialog', { name: 'Outer' });
  const next = within(outer).getByText('Next');
  expect(outer.contains(document.activeElement)).toBe(true);
  fireEvent.keyDown(document.activeElement!, { key: 'Tab', shiftKey: true });
  expect(next).toHaveFocus();
  fireEvent.click(next);
  const inner = screen.getByRole('dialog', { name: 'Inner' });
  const close = within(inner).getByRole('button', { name: tr('nav.closeDialog') });
  const help = within(inner).getByRole('link');
  expect(within(inner).getByLabelText('First')).toHaveFocus();
  opener.focus();
  expect(inner.contains(document.activeElement)).toBe(true);
  close.focus();
  fireEvent.keyDown(close, { key: 'Tab', shiftKey: true });
  expect(help).toHaveFocus();
  fireEvent.keyDown(help, { key: 'Tab' });
  expect(close).toHaveFocus();
  fireEvent.keyDown(close, { key: 'Escape', isComposing: true });
  expect(inner).toBeInTheDocument();
  fireEvent.keyDown(close, { key: 'Escape' });
  expect(inner).not.toBeInTheDocument();
  expect(next).toHaveFocus();
  fireEvent.keyDown(next, { key: 'Escape' });
  expect(opener).toHaveFocus();
});

it('retains focus and blocks dismissal while every dialog action is disabled', () => {
  const close = vi.fn();
  const dialog = (busy: boolean) => (
    <ModalDialog title="Confirm" open closeDisabled={busy} onClose={close}>
      <input aria-label="Name" disabled={busy} />
    </ModalDialog>
  );
  const { rerender } = render(dialog(false));
  const panel = screen.getByRole('dialog');
  const name = screen.getByLabelText('Name');
  expect(name).toHaveFocus();
  rerender(dialog(true));
  expect(name).not.toHaveFocus();
  expect(panel.contains(document.activeElement)).toBe(true);
  fireEvent.keyDown(window, { key: 'Tab' });
  fireEvent.keyDown(window, { key: 'Escape' });
  fireEvent.click(panel);
  expect(close).not.toHaveBeenCalled();
  rerender(dialog(false));
  fireEvent.keyDown(window, { key: 'Tab' });
  expect(screen.getByRole('button', { name: tr('nav.closeDialog') })).toHaveFocus();
});

it('names the settings search and connects numeric validation to the field', () => {
  render(<HostAdvancedCatalogPanel />);
  fireEvent.change(screen.getByRole('textbox', { name: tr('advanced.search') }), { target: { value: 'max_bitrate' } });
  const bitrate = screen.getByRole('spinbutton', { name: tr('encoder.maxBitrate') });
  fireEvent.change(bitrate, { target: { value: '-1' } });
  expect(bitrate).toHaveAttribute('aria-invalid', 'true');
  expect(bitrate).toHaveAccessibleDescription(/不得小于/);
  fireEvent.change(bitrate, { target: { value: '50000' } });
  expect(bitrate).not.toHaveAttribute('aria-invalid', 'true');
  expect(bitrate).not.toHaveAccessibleDescription(/不得小于/);
});

it('connects address and port errors in the mesh dialog without losing the original invoker', () => {
  render(<JoinMeshNetworkModal open initialMeshName="Demo" initialPeers={DEFAULT_EASYTIER_BOOTSTRAP_PEER}
    onClose={() => {}} />);
  const add = screen.getByRole('button', { name: tr('join.add') });
  act(() => add.focus());
  fireEvent.click(add);
  const uri = screen.getByLabelText(tr('mesh.servers'));
  fireEvent.change(uri, { target: { value: 'bad://invalid:90000' } });
  expect(uri).toHaveAttribute('aria-invalid', 'true');
  expect(uri).toHaveAccessibleDescription(tr('join.invalid'));
  fireEvent.keyDown(uri, { key: 'Escape' });
  expect(screen.getByRole('button', { name: tr('join.add') })).toHaveFocus();
  fireEvent.click(screen.getByRole('button', { name: tr('join.advanced') }));
  const port = screen.getByRole('spinbutton');
  fireEvent.change(port, { target: { value: '-1' } });
  expect(port).toHaveAttribute('aria-invalid', 'true');
  expect(port).toHaveAccessibleDescription();
});

it('directs proxy validation to the failing field when both routes have a proxy', () => {
  useWorkbenchStore.setState({
    controllerNetwork: {
      preferences: {
        stream: { mode: 'socks5', server: '', bypass_private: true },
        web: { mode: 'http', server: '' }, background_checks: false,
      },
      adapters: [], web_restart: false, can_disable_web_proxy: true,
    },
  });
  render(<ControllerNetworkCard />);
  fireEvent.click(screen.getByRole('button', { name: tr('network.settings') }));
  const stream = screen.getByLabelText(tr('network.streamProxy'));
  const web = screen.getByLabelText(tr('network.webProxy'));
  const save = screen.getByRole('button', { name: tr('network.save') });
  fireEvent.click(save);
  expect(stream).toHaveFocus();
  expect(stream).toHaveAttribute('aria-invalid', 'true');
  expect(stream).toHaveAccessibleDescription(/代理 IP 地址/);
  expect(web).not.toHaveAttribute('aria-invalid', 'true');
  fireEvent.change(stream, { target: { value: '127.0.0.1:8080' } });
  fireEvent.click(save);
  expect(web).toHaveFocus();
  expect(web).toHaveAttribute('aria-invalid', 'true');
  expect(web).toHaveAccessibleDescription(/代理 IP 地址/);
  expect(stream).not.toHaveAttribute('aria-invalid', 'true');
  expect(stream).not.toHaveAccessibleDescription(/代理 IP 地址/);
});

it('labels the app library fields and uses the modal focus behavior for the audio installer', async () => {
  render(<App />);
  await screen.findByText('RTX-4090 渲染工作站');
  fireEvent.click(screen.getByRole('button', { name: /^被控设置/ }));
  fireEvent.click(await screen.findByRole('button', { name: tr('access.manage') }));
  expect(screen.getByRole('textbox', { name: tr('applications.name') })).toBeRequired();
  expect(screen.getByRole('textbox', { name: tr('access.command') })).toBeEnabled();
  const pin = screen.getByRole('textbox', { name: tr('host.controllerPin') });
  fireEvent.change(pin, { target: { value: 'x' } });
  expect(pin).toHaveAttribute('aria-invalid', 'true');
  expect(pin).toHaveAccessibleDescription(tr('errors.invalidPin'));
  const install = screen.getByRole('button', { name: tr('virtualAudio.install') });
  install.focus();
  fireEvent.click(install);
  const modal = screen.getByRole('dialog', { name: tr('virtualAudio.download') });
  expect(modal.contains(document.activeElement)).toBe(true);
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  expect(modal).not.toBeInTheDocument();
  expect(install).toHaveFocus();
});

it('skips navigation and updates the main landmark and document title across routes and languages', async () => {
  render(<App />);
  const openFiles = await screen.findByRole('button', { name: /文件与剪贴板 RTX/ });
  const main = screen.getByRole('main');
  expect(screen.getAllByRole('banner')).toHaveLength(1);
  expect(screen.queryByRole('contentinfo')).not.toBeInTheDocument();
  const skip = screen.getByRole('link', { name: /跳到主/ });
  expect(skip).toHaveAttribute('href', '#' + main.id);
  fireEvent.click(skip);
  expect(main).toHaveFocus();
  const toggle = screen.getByRole('button', { name: tr('nav.collapseNavigation') });
  toggle.focus();
  fireEvent.click(toggle);
  expect(screen.getByRole('button', { name: tr('nav.expandNavigation') })).toHaveFocus();
  expect(screen.getByRole('navigation')).toHaveAccessibleName(tr('nav.workspace'));
  fireEvent.click(toggle);
  openFiles.focus();
  fireEvent.click(openFiles);
  const drop = await screen.findByRole('button', { name: tr('transfer.dropHere') });
  expect(drop.tagName).toBe('BUTTON');
  expect(main).toHaveFocus();
  expect(main).toHaveAccessibleName(/文件与剪贴板/);
  expect(document.title).toContain(tr('nav.files'));
  expect(document.title).toContain(tr('nav.brand'));
  fireEvent.click(screen.getByRole('button', { name: tr('transfer.typeRemote') }));
  expect(within(screen.getByRole('dialog')).getByRole('textbox')).toHaveAccessibleName();
  fireEvent.keyDown(window, { key: 'Escape' });
  fireEvent.click(screen.getByRole('button', { name: tr('nav.network') }));
  const latency = await screen.findByRole('region', { name: tr('diagnostics.latency') });
  expect(latency.tabIndex).toBe(0);
  expect(main).toHaveFocus();
  await act(async () => { await syncLanguageFromBackend('en'); });
  expect(document.title).toContain('Network');
  expect(main).toHaveAccessibleName('Network');
  expect(screen.getByRole('heading', { level: 1 })).toHaveAccessibleName('Network');
  await act(async () => { await syncLanguageFromBackend('zh-CN'); });
});

it('preserves and restores keyboard focus across AppUpdateBanner install, launch, cancel, and ignore transitions', () => {
  const originalInstallUpdate = useAppUpdaterStore.getState().installUpdate;
  const report = {
    current_version: '1.1.1', current_build: 10100, latest_version: '1.2.0', latest_build: 10200,
    preview: false, has_update: true, can_in_app_install: true, asset_name: 'vv-remote-setup.exe',
    asset_url: 'https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/vv-remote-setup.exe',
    asset_size_bytes: 1024, sha256_url: 'https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/SHA256SUMS.txt',
    expected_sha256: '0'.repeat(64), release_url: 'https://github.com/VVRemote/VVRemote/releases/latest',
    release_notes: 'Fixes focus restoration', published_at: '2026-01-01T00:00:00Z',
  };
  useWorkbenchStore.setState({ ready: true, stageStatus: null, pairingTicket: null });
  useAppUpdaterStore.setState({
    report,
    installUpdate: async () => useAppUpdaterStore.setState({ installing: true, downloadPhase: 'downloading', downloadPercent: 25 }),
  });
  try {
    render(<><AppUpdateBanner /><main id="workspace-main" tabIndex={0}>Main</main><button type="button">Outside</button></>);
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
  useWorkbenchStore.setState({ renameClient: () => new Promise<boolean>((resolve) => { resolveRename = resolve; }) });
  try {
    const { unmount } = render(<><AuthorizedDeviceName device={device} /><button type="button">Outside</button></>);
    const outside = screen.getByRole('button', { name: 'Outside' });
    fireEvent.click(screen.getByRole('button', { name: tr('access.rename', device.display_name) }));
    const input = screen.getByRole('textbox', { name: tr('access.editName') });
    expect(input).toHaveFocus();

    fireEvent.change(input, { target: { value: 'New Device Name' } });
    act(() => { input.blur(); });
    fireEvent.click(screen.getByRole('button', { name: tr('network.save') }));
    expect(input).toBeDisabled();
    expect(document.activeElement).toBe(document.body);

    await act(async () => { resolveRename(false); await Promise.resolve(); });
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
    await act(async () => { resolveRename(false); await Promise.resolve(); });
    expect(outside).toHaveFocus();
    unmount();
  } finally {
    useWorkbenchStore.setState({ renameClient: originalRenameClient });
  }
});
