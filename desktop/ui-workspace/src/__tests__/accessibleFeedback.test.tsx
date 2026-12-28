import { readFileSync } from 'node:fs';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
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
import { initialMockBootstrap as fixture } from '@/lib/tauriMockFixture';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

const initial = store.getState();
afterEach(async () => {
  cleanup();
  vi.useRealTimers();
  store.setState(initial, true);
  localStorage.clear();
  await syncLanguageFromBackend('system', 'zh-CN');
});

const css = readFileSync('src/styles/globals.css', 'utf8');

function luminance(hex: string) {
  const [r, g, b] = hex.match(/../g)!.map((pair) => {
    const value = Number.parseInt(pair, 16) / 255;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

describe('workbench contrast and user scaling', () => {
  it.each([':root', '.dark'])('checks text and control boundaries in %s', (selector) => {
    const block = css.split(selector + ' {')[1].split('}')[0];
    const palette = Object.fromEntries([...block.matchAll(/--vd-([\w-]+):\s*#([a-f0-9]{6})/gi)].map(([, name, hex]) => [name, luminance(hex)]));
    function check(fg: string, bg: string, minimum: number) {
      const a = palette[fg];
      const b = palette[bg];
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
    const { container } = render(
      <>
        <Button variant="outline">Example</Button>
        <Switch checked={false} ariaLabel="Demo" onCheckedChange={() => {}} />
        <Input aria-label="Address" placeholder="Address" />
        <Textarea aria-label="Content" placeholder="Content" />
        <SelectField value="a" options={[{ value: 'a', label: 'A' }]} ariaLabel="Choice" onChange={() => {}} />
      </>,
    );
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

  it('prevents flex compression on labeled buttons and avoids clipping advanced settings selects', () => {
    const sizes = ['xs', 'sm', 'md', 'lg', 'icon', 'compactIcon'] as const;
    const { unmount } = render(
      <>
        {sizes.map((size) => (
          <Button key={size} size={size} aria-label={`btn-${size}`}>
            {size}
          </Button>
        ))}
        <Button size="md" className="shrink" aria-label="btn-override">
          override
        </Button>
      </>,
    );
    for (const size of sizes) {
      expect(screen.getByRole('button', { name: `btn-${size}` })).toHaveClass('shrink-0', 'whitespace-nowrap');
    }
    const overridden = screen.getByRole('button', { name: 'btn-override' });
    expect(overridden).toHaveClass('shrink');
    expect(overridden).not.toHaveClass('shrink-0');
    unmount();

    store.setState({ fleet: [fixture.fleet[0]] });
    const transfer = render(<DeviceTransferView />);
    const macInput = screen.getByLabelText(tr('transfer.targetMac'));
    expect(macInput).toHaveClass('min-w-0', 'flex-1');
    expect(screen.getByRole('button', { name: tr('transfer.wake') })).toHaveClass('shrink-0');
    transfer.unmount();

    store.setState({ hostStatus: fixture.host_status, hostConfig: fixture.host_config });
    render(<HostAdvancedCatalogPanel />);
    fireEvent.click(screen.getByRole('button', { name: tr('encoder.section') }));
    const selects = screen.getAllByRole('combobox');
    expect(selects.length).toBeGreaterThan(0);
    for (const select of selects) {
      expect(select).toHaveClass('w-full', 'sm:w-auto', 'sm:min-w-64', 'sm:max-w-sm');
      expect(select).not.toHaveClass('sm:w-56');
    }
  });
});

describe('names, state changes and live feedback', () => {
  it.each(['zh-CN', 'en'] as const)('identifies per-client controls and shared app deletion in %s', async (lang) => {
    await syncLanguageFromBackend(lang);
    const client = { ...fixture.paired_clients[0], display_name: 'Desk {0}', permissions_mask: VSP_PERM_INPUT };
    store.setState({
      pairedClients: [client],
      hostApps: fixture.host_apps,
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

  it('names collapsed navigation actions and exposes the active device layout and visible route badges', () => {
    const routes = [
      { route_badge: 'lan_direct' as const, id: 'host-lan', name: 'Host LAN', rtt_ms: 1, expected: tr('devices.lan') },
      { route_badge: 'p2p_hole_punched' as const, id: 'host-p2p', name: 'Host P2P', rtt_ms: 14, expected: tr('devices.p2p') },
      { route_badge: 'mesh_pending' as const, id: 'host-mesh', name: 'Host Mesh', rtt_ms: 22, expected: tr('devices.checking') },
      { route_badge: 'relay_pending_auth' as const, id: 'host-relay', name: 'Host Relay', rtt_ms: 36, expected: tr('devices.relay') },
      { route_badge: 'socks5' as const, id: 'host-socks', name: 'Host Proxy', rtt_ms: 0, expected: tr('devices.proxy') },
    ];
    store.setState({
      sidebarCollapsed: true,
      fleet: routes.map((r) => ({
        ...fixture.fleet[0],
        device_id: r.id,
        display_name: r.name,
        route_badge: r.route_badge,
        rtt_ms: r.rtt_ms,
        paired: true,
      })),
      fleetViewMode: 'cards',
      hostStatus: { ...fixture.host_status, client_connected: true },
    });
    render(
      <>
        <WorkspaceSidebar />
        <ControllerWorkbenchView />
      </>,
    );
    expect(screen.getByRole('button', { name: tr('nav.disconnect') })).toHaveAttribute('aria-label');
    for (const item of within(screen.getByRole('navigation')).getAllByRole('button')) {
      expect(item).toHaveAttribute('aria-label');
    }
    fireEvent.click(screen.getByRole('button', { name: tr('connection.compact'), pressed: false }));
    expect(screen.getByRole('button', { name: tr('connection.compact'), pressed: true })).toBeEnabled();
    expect(screen.getByRole('button', { name: tr('connection.cards'), pressed: false })).toBeEnabled();
    for (const r of routes) {
      const card = screen.getByRole('article', { name: r.name });
      expect(within(card).getByText(r.expected)).toBeVisible();
      expect(within(card).queryByRole('img', { name: r.expected })).toBeNull();
    }
    const proxyCard = screen.getByRole('article', { name: 'Host Proxy' });
    expect(within(proxyCard).queryByText(/^SOCKS5\s*·/)).toBeNull();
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
    fireEvent.change(screen.getByRole('textbox', { name: tr('advanced.search') }), { target: { value: 'no-such-setting-3f31' } });
    expect(screen.getByText(tr('advanced.noResults'))).toHaveAttribute('role', 'status');
  });

  it('names the QR, keeps its countdown quiet and announces a copy error without the invitation', async () => {
    store.setState({
      hostStatus: fixture.host_status,
      pairingTicket: {
        invitation_id: 'example',
        short_pin: '',
        ttl_seconds: 30,
        enrollment_uri: 'vsp://example.invalid',
        host_ed25519_pubkey_hex: fixture.host_status.host_ed25519_pubkey_hex,
      },
    });
    render(<HostCenterView />);
    expect(screen.getByRole('img', { name: tr('host.qrCode') })).toBeInTheDocument();
    expect(screen.getByRole('timer').closest('[role=status],[aria-live]')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: tr('host.copyKey') }));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(tr('host.copyFailed'));
    expect(alert).not.toHaveTextContent('vsp://');
  });

  it('alternates between an error and the existing polite pairing status without announcing the input', async () => {
    const pairRemoteDevice = vi.fn().mockResolvedValueOnce({ ok: false, message: 'Unavailable' }).mockResolvedValueOnce({ ok: true, message: 'Paired' });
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
      ttl_seconds: 3,
      short_pin: '',
      enrollment_uri: 'vsp://example.invalid',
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
    const transfer = new Promise<never>((_, reject) => {
      fail = () => reject(new Error('offline'));
    });
    store.setState({ fleet: [fixture.fleet[0]], queueRemoteFileTransfer: () => transfer });
    render(<DeviceTransferView />);
    const file = new File(['test'], 'demo.txt');
    fireEvent.drop(screen.getByRole('button', { name: tr('transfer.dropHere') }), { dataTransfer: { files: [file] } });
    const progress = screen.getByRole('progressbar', { name: tr('transfer.progressFor', file.name) });
    expect(progress).not.toHaveAttribute('aria-valuenow');
    await act(async () => {
      fail();
    });
    expect(screen.getByRole('alert')).toHaveTextContent(file.name);
    expect(screen.getByRole('alert')).toHaveTextContent(tr('transfer.failure'));
    expect(progress).not.toBeInTheDocument();
  });

  it('names system check icons, renders a visible latency legend, and announces only probe results', async () => {
    store.setState({ fleet: [fixture.fleet[0]], hostStatus: fixture.host_status, telemetry: fixture.telemetry, probeMeshNodes: async () => ({ ok: false, note: 'No route', probed_count: 0, nodes: [] }) });
    render(<NetworkDiagnosticsView />);
    expect(screen.getByRole('img', { name: tr('diagnostics.checkOk', 'UDP') })).toBeInTheDocument();
    const captureBar = screen.getByRole('img', { name: `${tr('diagnostics.capture')} 1.12 ms` });
    const encodeBar = screen.getByRole('img', { name: `${tr('encoder.section')} 2.34 ms` });
    expect(captureBar.closest('[role=status],[aria-live]')).toBeNull();
    expect(encodeBar).toHaveClass('vd-latency-stripe');
    const legend = screen.getByRole('list');
    expect(legend.closest('[role=status],[aria-live]')).toBeNull();
    const items = within(legend).getAllByRole('listitem');
    expect(items).toHaveLength(2);
    expect(items[0]).toHaveTextContent(`${tr('diagnostics.capture')}1.12 ms (32%)`);
    expect(items[1]).toHaveTextContent(`${tr('encoder.section')}2.34 ms (68%)`);
    expect(items[1].querySelector('[aria-hidden="true"]')).toHaveClass('vd-latency-stripe');
    fireEvent.click(screen.getByRole('button', { name: tr('diagnostics.testDevice', fixture.fleet[0].display_name) }));
    expect(await screen.findByRole('alert')).toHaveTextContent('No route');
  });

  it('filters latency legend to active stages and hides it when processing time is zero or inactive', () => {
    store.setState({
      fleet: [fixture.fleet[0]],
      hostStatus: fixture.host_status,
      telemetry: { ...fixture.telemetry, capture_dur_us: 1500, encode_dur_us: 0, host_processing_us: 1500 },
    });
    const view = render(<NetworkDiagnosticsView />);
    const items = within(screen.getByRole('list')).getAllByRole('listitem');
    expect(items).toHaveLength(1);
    expect(items[0]).toHaveTextContent(`${tr('diagnostics.capture')}1.50 ms (100%)`);
    expect(screen.queryByRole('img', { name: new RegExp(tr('encoder.section')) })).toBeNull();

    act(() =>
      store.setState({
        telemetry: { capture_dur_us: 0, encode_dur_us: 0, host_processing_us: 0 },
      }),
    );
    view.rerender(<NetworkDiagnosticsView />);
    expect(screen.queryByRole('list')).toBeNull();
    expect(screen.queryByRole('img', { name: new RegExp(tr('diagnostics.capture')) })).toBeNull();
  });
});
