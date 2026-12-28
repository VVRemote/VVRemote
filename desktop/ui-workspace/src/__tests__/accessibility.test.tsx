import { StrictMode, useState } from 'react';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { App } from '@/App';
import { ModalDialog, Switch } from '@/components/ui/Primitives';
import { ControllerSettingsCard } from '@/features/controller/ControllerSettingsCard';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import { HostCenterView } from '@/features/host/HostCenterView';
import { ControllerNetworkCard } from '@/features/network/ControllerNetworkCard';
import { JoinMeshNetworkModal } from '@/features/network/JoinMeshNetworkModal';
import { NetworkDiagnosticsView } from '@/features/network/NetworkDiagnosticsView';
import { DEFAULT_EASYTIER_BOOTSTRAP_PEER } from '@/generated/vspConstants';
import { syncLanguageFromBackend, tr } from '@/i18n';
import { pendingPreferences } from '@/store/controllerPreferences';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { DEFAULT_STREAM_PRESET } from '@/store/workbenchTypes';

beforeEach(async () => {
  localStorage.clear();
  await syncLanguageFromBackend('zh-CN');
  useWorkbenchStore.setState({
    activeSection: 'controller',
    fleetViewMode: 'cards',
    deviceSubView: { mode: 'none', deviceId: null },
    settingsTarget: null,
    streamPreset: { ...DEFAULT_STREAM_PRESET },
    hostConfig: {},
    dirtyConfigPatch: {},
  });
});

it('keeps one tab stop per group, links tabs to panels and skips locked audio modes', async () => {
  render(<ControllerSettingsCard />);
  const tabs = screen.getAllByRole('tab');
  expect(tabs.map((tab) => tab.tabIndex)).toEqual([0, -1, -1]);
  expect(screen.getByRole('tablist')).toHaveAccessibleName();
  const bitrate = screen.getByRole('spinbutton', { name: tr('stream.bitrateRange') });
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
  expect(radios.map((radio) => radio.tabIndex)).toEqual([-1, -1, 0]);
  fireEvent.click(screen.getByRole('switch', { name: tr('stream.privacy') }));
  radios[0].focus();
  fireEvent.keyDown(radios[0], { key: 'ArrowDown' });
  expect(radios[0]).toHaveFocus();
  expect(useWorkbenchStore.getState().streamPreset.audioOutputMode).toBe('both');
  await act(async () => {
    await pendingPreferences();
  });
});

function StackedDialogs() {
  const [outer, setOuter] = useState(false);
  const [inner, setInner] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setOuter(true)}>
        Open
      </button>
      <ModalDialog open={outer} title="Outer" onClose={() => setOuter(false)}>
        <button type="button" onClick={() => setInner(true)}>
          Next
        </button>
        <input hidden />
        <fieldset disabled>
          <input />
        </fieldset>
      </ModalDialog>
      <ModalDialog open={inner} title="Inner" onClose={() => setInner(false)}>
        <input aria-label="First" />
        <a href="#help">Help</a>
        <button type="button" hidden>
          Hidden
        </button>
        <button type="button" tabIndex={-1}>
          Excluded
        </button>
      </ModalDialog>
    </>
  );
}

it('confines focus to the top dialog, handles reverse Tab and restores both openers', () => {
  render(
    <StrictMode>
      <StackedDialogs />
    </StrictMode>,
  );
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
  render(<JoinMeshNetworkModal open initialMeshName="Demo" initialPeers={DEFAULT_EASYTIER_BOOTSTRAP_PEER} onClose={() => {}} />);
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
        web: { mode: 'http', server: '' },
        background_checks: false,
      },
      adapters: [],
      web_restart: false,
      can_disable_web_proxy: true,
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
  fireEvent.click(screen.getByRole('button', { name: /^本机（被控）/ }));
  fireEvent.click(await screen.findByRole('button', { name: tr('access.manage') }));
  expect(screen.getByRole('textbox', { name: tr('applications.name') })).toBeRequired();
  expect(screen.getByRole('textbox', { name: tr('access.command') })).toBeEnabled();
  const pin = screen.getByRole('textbox', { name: tr('host.enterPin') });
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
  const latencyTable = within(latency).getByRole('table', { name: tr('diagnostics.latency') });
  const columnHeaders = within(latencyTable).getAllByRole('columnheader');
  expect(columnHeaders).toHaveLength(6);
  for (const header of columnHeaders) expect(header).toHaveAttribute('scope', 'col');
  const expectedRemoteNodes = useWorkbenchStore.getState().fleet.filter((node) => !node.is_self_host);
  expect(expectedRemoteNodes.length).toBeGreaterThan(0);
  const rowHeaders = within(latencyTable).getAllByRole('rowheader');
  expect(rowHeaders).toHaveLength(expectedRemoteNodes.length);
  for (const [index, header] of rowHeaders.entries()) {
    expect(header).toHaveAttribute('scope', 'row');
    expect(header).toHaveTextContent(expectedRemoteNodes[index].display_name);
  }
  expect(main).toHaveFocus();
  await act(async () => {
    await syncLanguageFromBackend('en');
  });
  expect(document.title).toContain('Network');
  expect(main).toHaveAccessibleName('Network');
  expect(screen.getByRole('heading', { level: 1 })).toHaveAccessibleName('Network');
  await act(async () => {
    await syncLanguageFromBackend('zh-CN');
  });
});

it('keeps column scopes and renders the empty-state latency row as a spanning cell without row headers', () => {
  useWorkbenchStore.setState({ fleet: [] });
  render(<NetworkDiagnosticsView />);
  const latencyTable = screen.getByRole('table', { name: tr('diagnostics.latency') });
  const columnHeaders = within(latencyTable).getAllByRole('columnheader');
  expect(columnHeaders).toHaveLength(6);
  for (const header of columnHeaders) expect(header).toHaveAttribute('scope', 'col');
  expect(within(latencyTable).queryAllByRole('rowheader')).toHaveLength(0);
  const emptyCell = within(latencyTable).getByRole('cell', { name: tr('diagnostics.empty') });
  expect(emptyCell.tagName).toBe('TD');
  expect(emptyCell).toHaveAttribute('colspan', '6');
});

it.each([
  {
    lang: 'en' as const,
    portLabel: 'Local port (1024–65534)',
    relayLabel: 'Allow relay',
    relayDesc: 'Allow this server to relay traffic',
    bitrateLabel: 'Peak bitrate (1.5–250 Mbps)',
    pinLabel: 'Enter PIN',
    pinDesc: '6-digit PIN from the controller',
  },
  {
    lang: 'zh-CN' as const,
    portLabel: '本地监听端口 (1024–65534)',
    relayLabel: '允许中转',
    relayDesc: '允许该服务器中转',
    bitrateLabel: '峰值码率（1.5–250 Mbps）',
    pinLabel: '输入 PIN 码',
    pinDesc: '控制端 6 位 PIN 码',
  },
])('matches visible labels to accessible names (SC 2.5.3) in $lang', async ({ lang, portLabel, relayLabel, relayDesc, bitrateLabel, pinLabel, pinDesc }) => {
  await syncLanguageFromBackend(lang);

  const mesh = render(<JoinMeshNetworkModal open initialMeshName="Demo" initialPeers={DEFAULT_EASYTIER_BOOTSTRAP_PEER} onClose={() => {}} />);
  fireEvent.click(screen.getByRole('button', { name: tr('join.advanced') }));
  const port = screen.getByRole('spinbutton', { name: portLabel });
  expect(port).not.toHaveAttribute('aria-label');
  expect(port).toHaveAccessibleName(portLabel);

  fireEvent.click(screen.getByRole('button', { name: tr('join.add') }));
  const uri = screen.getByLabelText(tr('mesh.servers'));
  fireEvent.change(uri, { target: { value: 'udp://relay.example.com:11010' } });
  const relay = screen.getByRole('switch', { name: relayLabel });
  expect(relay).not.toHaveAttribute('aria-label');
  expect(relay).toHaveAttribute('aria-labelledby');
  expect(relay).toHaveAccessibleName(relayLabel);
  expect(relay).toHaveAccessibleDescription(relayDesc);
  mesh.unmount();

  const settings = render(<ControllerSettingsCard />);
  const bitrate = screen.getByRole('spinbutton', { name: bitrateLabel });
  expect(bitrate).not.toHaveAttribute('aria-label');
  expect(bitrate).toHaveAccessibleName(bitrateLabel);
  settings.unmount();

  const host = render(<HostCenterView />);
  const pin = screen.getByRole('textbox', { name: pinLabel });
  expect(pin).not.toHaveAttribute('aria-label');
  expect(pin).toHaveAccessibleName(pinLabel);
  expect(pin).toHaveAttribute('aria-describedby', 'controller-pin-status');
  expect(pin).toHaveAttribute('aria-description', pinDesc);
  host.unmount();
});

it('supports aria-labelledby, id, and aria-description on Switch while enforcing an accessible name at compile time', () => {
  render(
    <>
      <span id="demo-switch-label">Enable relay</span>
      <Switch id="demo-switch" aria-labelledby="demo-switch-label" aria-description="Allow traffic relay" checked={false} onCheckedChange={() => {}} />
    </>,
  );
  const toggle = screen.getByRole('switch', { name: 'Enable relay' });
  expect(toggle).toHaveAttribute('id', 'demo-switch');
  expect(toggle).toHaveAttribute('aria-labelledby', 'demo-switch-label');
  expect(toggle).toHaveAttribute('aria-description', 'Allow traffic relay');
  expect(toggle).not.toHaveAttribute('aria-label');

  // Compile-time guardrails verified by tsc --noEmit:
  void (() => (
    <>
      {/* @ts-expect-error Switch requires either ariaLabel or aria-labelledby */}
      <Switch checked={false} onCheckedChange={() => {}} />
      {/* @ts-expect-error Switch rejects providing both ariaLabel and aria-labelledby */}
      <Switch ariaLabel="A" aria-labelledby="b" checked={false} onCheckedChange={() => {}} />
    </>
  ));
});
