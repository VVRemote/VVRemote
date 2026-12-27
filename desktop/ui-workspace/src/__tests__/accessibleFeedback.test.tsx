import { readFileSync } from 'node:fs';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { emit } from '@tauri-apps/api/event';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { App } from '@/App';
import { WorkspaceSidebar } from '@/components/layout/WorkspaceSidebar';
import { Button, Input, SelectField, Switch, Textarea } from '@/components/ui/Primitives';
import { ControllerSettingsCard } from '@/features/controller/ControllerSettingsCard';
import { ControllerWorkbenchView } from '@/features/controller/ControllerWorkbenchView';
import { DeviceTransferView } from '@/features/controller/ScreenWallAndToolsView';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import { HostCenterView } from '@/features/host/HostCenterView';
import { HostPairingInvitation } from '@/features/host/HostPairingInvitation';
import { HostClientsAndAppsPanel } from '@/features/host/HostClientsAndAppsPanel';
import { JoinMeshNetworkModal } from '@/features/network/JoinMeshNetworkModal';
import { NetworkDiagnosticsView } from '@/features/network/NetworkDiagnosticsView';
import { DEFAULT_EASYTIER_BOOTSTRAP_PEER, VSP_PERM_INPUT } from '@/generated/vspConstants';
import { syncLanguageFromBackend, tr } from '@/i18n';
import * as bridge from '@/lib/tauriBridge';
import { initialMockBootstrap as fixture } from '@/lib/tauriMockFixture';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

const initial = store.getState();
afterEach(async () => {
  await vi.dynamicImportSettled();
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

const css = readFileSync('src/styles/globals.css', 'utf8');

function luminance(hex: string) {
  const [r, g, b] = hex.match(/../g)!.map(pair => {
    const value = parseInt(pair, 16) / 255;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

describe('workbench contrast and user scaling', () => {
  it.each([':root', '.dark'])('checks text and control boundaries in %s', selector => {
    const block = css.split(selector + ' {')[1].split('}')[0];
    const palette = Object.fromEntries([...block.matchAll(/--vd-([\w-]+):\s*#([a-f0-9]{6})/gi)]
      .map(([, name, hex]) => [name, luminance(hex)]));
    function check(fg: string, bg: string, minimum: number) {
      const a = palette[fg], b = palette[bg];
      const contrast = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
      expect(contrast, [selector, fg, bg].join(' ')).toBeGreaterThanOrEqual(minimum);
    }
    for (const bg of ['lowest', 'low', 'container', 'surface', 'high', 'highest']) {
      check('outline', bg, 3);
      check('muted', bg, 4.5);
      check('fg', bg, 4.5);
      for (const tone of ['primary', 'secondary', 'tertiary', 'error']) check(tone, bg, 4.5);
    }
    for (const tone of ['primary', 'secondary', 'tertiary', 'error']) {
      check('on-' + tone, tone, 4.5);
      check('on-' + tone + '-box', tone + '-box', 4.5);
      check(tone, tone + '-box', 3);
    }
  });

  it('uses opaque field edges, placeholders and inactive labels at every density', () => {
    const { container } = render(<>
      <Button variant="outline">Example</Button>
      <Switch checked={false} ariaLabel="Demo" onCheckedChange={() => {}} />
      <Input aria-label="Address" placeholder="Address" />
      <Textarea aria-label="Content" placeholder="Content" />
      <SelectField value="a" options={[{ value: 'a', label: 'A' }]} ariaLabel="Choice" onChange={() => {}} />
    </>);
    for (const el of container.querySelectorAll('input,textarea,select,button')) {
      expect(el).toHaveClass('border-vd-outline');
      if (el.hasAttribute('placeholder')) expect(el).toHaveClass('placeholder:text-vd-muted', 'placeholder:opacity-100');
    }
    render(<ControllerSettingsCard />);
    for (const tab of screen.getAllByRole('tab', { selected: false })) {
      expect(tab).toHaveClass('text-vd-muted');
      expect(tab.className).not.toMatch(/\bopacity-/);
    }
    expect(css).toMatch(/font-size:\s*calc\(100%\s*\*\s*var\(--vd-ui-scale\)\)/);
    for (const axis of ['height', 'width']) {
      expect(css).toContain('min-' + axis + ': max(24px, 1.5rem)');
    }
  });
});

describe('names, state changes and live feedback', () => {
  it.each(['zh-CN', 'en'] as const)('identifies per-client controls and shared app deletion in %s', async lang => {
    await syncLanguageFromBackend(lang);
    const client = { ...fixture.paired_clients[0], display_name: 'Desk {0}', permissions_mask: VSP_PERM_INPUT };
    store.setState({
      pairedClients: [client], hostApps: fixture.host_apps,
      updateClientPermissions: async (_, permissions_mask) => store.setState({ pairedClients: [{ ...client, permissions_mask }] }),
    });
    render(<HostClientsAndAppsPanel />);
    const name = tr('access.permissionFor', tr('access.input'), client.display_name);
    fireEvent.click(screen.getByRole('button', { name, pressed: true }));
    expect(screen.getByRole('button', { name, pressed: false })).toBeEnabled();
    fireEvent.click(screen.getByRole('button', { name: tr('access.manage'), expanded: false }));
    expect(screen.getByRole('button', { name: tr('access.collapse'), expanded: true })).toBeEnabled();
    expect(screen.getByRole('button', { name: tr('access.removeApp', fixture.host_apps[1].name) })).toBeEnabled();
    for (const button of screen.getAllByRole('button')) expect(button).toHaveAccessibleName();
  });

  it('names collapsed navigation actions and exposes the active device layout and route', () => {
    store.setState({ sidebarCollapsed: true, fleet: [fixture.fleet[0]], fleetViewMode: 'cards',
      hostStatus: { ...fixture.host_status, client_connected: true } });
    render(<><WorkspaceSidebar /><ControllerWorkbenchView /></>);
    expect(screen.getByRole('button', { name: tr('nav.disconnect') })).toHaveAttribute('aria-label');
    for (const item of within(screen.getByRole('navigation')).getAllByRole('button')) {
      expect(item).toHaveAttribute('aria-label');
    }
    fireEvent.click(screen.getByRole('button', { name: tr('connection.wall'), pressed: false }));
    expect(screen.getByRole('button', { name: tr('connection.cards'), pressed: false })).toBeEnabled();
    expect(screen.getByRole('img', { name: tr('devices.lan') })).toBeInTheDocument();
  });

  it('exposes the advanced settings disclosure and associates the expanded region', () => {
    render(<JoinMeshNetworkModal open initialMeshName="Demo" initialPeers={DEFAULT_EASYTIER_BOOTSTRAP_PEER} onClose={() => {}} />);
    const button = screen.getByRole('button', { name: tr('join.advanced'), expanded: false });
    fireEvent.click(button);
    expect(button).toHaveAttribute('aria-expanded', 'true');
    expect(document.getElementById(button.getAttribute('aria-controls')!)).toContainElement(screen.getByRole('spinbutton'));
  });

  it('exposes category changes and the empty search result', () => {
    render(<HostAdvancedCatalogPanel />);
    const previous = screen.getByRole('button', { pressed: true });
    const next = screen.getAllByRole('button', { pressed: false })[0];
    fireEvent.click(next);
    expect(previous).toHaveAttribute('aria-pressed', 'false');
    expect(next).toHaveAttribute('aria-pressed', 'true');
    fireEvent.change(screen.getByRole('textbox', { name: tr('advanced.search') }),
      { target: { value: 'no-such-setting-3f31' } });
    expect(screen.getByText(tr('advanced.noResults'))).toHaveAttribute('role', 'status');
  });

  it('names the QR, keeps its countdown quiet and announces a copy error without the invitation', async () => {
    store.setState({ hostStatus: fixture.host_status, pairingTicket: {
      invitation_id: 'example', short_pin: '', ttl_seconds: 30, enrollment_uri: 'vsp://example.invalid',
      host_ed25519_pubkey_hex: fixture.host_status.host_ed25519_pubkey_hex,
    } });
    render(<HostCenterView />);
    expect(screen.getByRole('img', { name: tr('host.qrCode') })).toBeInTheDocument();
    expect(screen.getByRole('timer').closest('[role=status],[aria-live]')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: tr('host.copyKey') }));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(tr('host.copyFailed'));
    expect(alert).not.toHaveTextContent('vsp://');
  });

  it('alternates between an error and the existing polite pairing status without announcing the input', async () => {
    const pairRemoteDevice = vi.fn().mockResolvedValueOnce({ ok: false, message: 'Unavailable' })
      .mockResolvedValueOnce({ ok: true, message: 'Paired' });
    store.setState({ pairRemoteDevice });
    render(<ControllerWorkbenchView />);
    const live = screen.getByRole('status');
    const field = screen.getByLabelText(tr('connection.addressOrKey'));
    fireEvent.change(field, { target: { value: 'vsp://example.invalid' } });
    const connect = screen.getByRole('button', { name: tr('connection.connect') });
    fireEvent.click(connect);
    expect(await screen.findByRole('alert')).toHaveTextContent('Unavailable');
    fireEvent.click(connect);
    expect(await screen.findByText('Paired')).toBe(live);
    expect(live).not.toHaveTextContent('vsp://');
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('announces expiry once after a hidden interval without resetting the invitation lifetime', () => {
    vi.useFakeTimers();
    const ticket = {
      ttl_seconds: 3, short_pin: '', enrollment_uri: 'vsp://example.invalid',
      host_ed25519_pubkey_hex: fixture.host_status.host_ed25519_pubkey_hex,
    };
    const invite = (active: boolean) => <HostPairingInvitation ticket={ticket} mesh={null} active={active} />;
    const view = render(invite(true));
    const live = screen.getByRole('status');
    act(() => vi.advanceTimersByTime(1000));
    expect(screen.getByRole('timer')).toHaveTextContent(tr('host.remaining', 2));
    expect(live).toBeEmptyDOMElement();
    view.rerender(invite(false));
    act(() => vi.advanceTimersByTime(3000));
    view.rerender(invite(true));
    expect(live).toHaveTextContent(tr('host.expired'));
    expect(screen.queryByRole('img')).toBeNull();
    expect(screen.getByRole('button', { name: tr('host.copyKey') })).toBeDisabled();
  });

  it('names the pending transfer without inventing a percentage, then announces a rejected dispatch', async () => {
    let fail!: () => void;
    const transfer = new Promise<never>((_, reject) => { fail = () => reject(new Error('offline')); });
    store.setState({ fleet: [fixture.fleet[0]], queueRemoteFileTransfer: () => transfer });
    render(<DeviceTransferView />);
    const file = new File(['test'], 'demo.txt');
    fireEvent.drop(screen.getByRole('button', { name: tr('transfer.dropHere') }), { dataTransfer: { files: [file] } });
    const progress = screen.getByRole('progressbar', { name: tr('transfer.progressFor', file.name) });
    expect(progress).not.toHaveAttribute('aria-valuenow');
    await act(async () => { fail(); });
    expect(screen.getByRole('alert')).toHaveTextContent(file.name);
    expect(screen.getByRole('alert')).toHaveTextContent(tr('transfer.failure'));
    expect(progress).not.toBeInTheDocument();
  });

  it('names system check icons and announces only probe results, not changing telemetry', async () => {
    store.setState({ fleet: [fixture.fleet[0]], hostStatus: fixture.host_status, telemetry: fixture.telemetry,
      probeMeshNodes: async () => ({ ok: false, note: 'No route', probed_count: 0, nodes: [] }) });
    render(<NetworkDiagnosticsView />);
    expect(screen.getByRole('img', { name: tr('diagnostics.checkOk', 'UDP') })).toBeInTheDocument();
    const stage = screen.getByRole('img', { name: new RegExp(tr('diagnostics.capture')) });
    expect(stage.closest('[role=status],[aria-live]')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: tr('diagnostics.testDevice', fixture.fleet[0].display_name) }));
    expect(await screen.findByRole('alert')).toHaveTextContent('No route');
  });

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
    await vi.dynamicImportSettled();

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
    await vi.dynamicImportSettled();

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
