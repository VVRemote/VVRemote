import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { FleetCardsGrid, FleetCompactGrid } from '@/features/controller/FleetCardsAndWall';
import { syncLanguageFromBackend, tr } from '@/i18n';
import { initialMockBootstrap as fixture } from '@/lib/tauriMockFixture';
import type { FleetDeviceCard } from '@/lib/tauriBridge';

afterEach(async () => {
  cleanup();
  await syncLanguageFromBackend('system', 'zh-CN');
});

function makeHandlers() {
  return {
    onSettings: vi.fn(),
    onOpenSubView: vi.fn(),
    onConnect: vi.fn(),
    onBuildShortcut: vi.fn(),
    onRefresh: vi.fn(),
    onRequestPinPair: vi.fn(),
    onRequestKeyPair: vi.fn(),
    onRemoveCustomHost: vi.fn(),
  };
}

describe('FleetCompactGrid', () => {
  it('renders all remote hosts (paired and unpaired) with full action parity and zero preview placeholders', async () => {
    await syncLanguageFromBackend('en');
    const pairedCustom: FleetDeviceCard = {
      ...fixture.fleet[0],
      device_id: 'custom-rtx4090',
      display_name: 'RTX 4090 Workstation',
    };
    const unpairedLan: FleetDeviceCard = {
      ...fixture.fleet[2],
      device_id: 'unpaired-lan-box',
      display_name: 'LAN Lab Box',
      endpoint: '192.168.1.99:47999',
      route_badge: 'lan_direct',
      paired: false,
      connectable: false,
    };
    const unpairedRelay: FleetDeviceCard = {
      ...fixture.fleet[2],
      display_name: 'Arch Linux workstation',
    };
    const selfHost: FleetDeviceCard = fixture.fleet[3];

    const handlers = makeHandlers();
    const { container } = render(
      <FleetCompactGrid
        fleet={[pairedCustom, unpairedLan, unpairedRelay, selfHost]}
        {...handlers}
      />,
    );

    // Self-host is excluded; all 3 remote hosts render
    const articles = screen.getAllByRole('article');
    expect(articles).toHaveLength(3);
    expect(container.querySelector('.aspect-video')).toBeNull();
    expect(screen.queryByText(/15 FPS preview|Live desktop preview/i)).toBeNull();

    // Paired custom host exposes all 5 routine actions + Remove + Open desktop
    const pairedCard = screen.getByRole('article', { name: 'RTX 4090 Workstation' });
    fireEvent.click(within(pairedCard).getByRole('button', { name: tr('devices.settingsFor', 'RTX 4090 Workstation') }));
    expect(handlers.onSettings).toHaveBeenCalledWith(pairedCustom);

    fireEvent.click(within(pairedCard).getByRole('button', { name: tr('devices.filesFor', 'RTX 4090 Workstation') }));
    expect(handlers.onOpenSubView).toHaveBeenCalledWith('custom-rtx4090', 'transfer');

    fireEvent.click(within(pairedCard).getByRole('button', { name: tr('devices.appsFor', 'RTX 4090 Workstation') }));
    expect(handlers.onOpenSubView).toHaveBeenCalledWith('custom-rtx4090', 'apps');

    fireEvent.click(within(pairedCard).getByRole('button', { name: tr('devices.removeCustom', 'RTX 4090 Workstation') }));
    expect(handlers.onRemoveCustomHost).toHaveBeenCalledWith(pairedCustom);

    fireEvent.click(within(pairedCard).getByRole('button', { name: tr('devices.shortcutFor', 'RTX 4090 Workstation') }));
    expect(handlers.onBuildShortcut).toHaveBeenCalledWith(pairedCustom);

    fireEvent.click(within(pairedCard).getByRole('button', { name: tr('nav.openDesktop') }));
    expect(handlers.onConnect).toHaveBeenCalledWith(pairedCustom);

    // Unpaired physical LAN host exposes Remove + Pair by PIN + Pair by key
    const lanCard = screen.getByRole('article', { name: 'LAN Lab Box' });
    fireEvent.click(within(lanCard).getByRole('button', { name: tr('devices.removeUnpaired', 'LAN Lab Box') }));
    expect(handlers.onRemoveCustomHost).toHaveBeenCalledWith(unpairedLan);

    fireEvent.click(within(lanCard).getByRole('button', { name: tr('devices.pinPairing') }));
    expect(handlers.onRequestPinPair).toHaveBeenCalledWith(unpairedLan);

    fireEvent.click(within(lanCard).getByRole('button', { name: tr('devices.keyPairing') }));
    expect(handlers.onRequestKeyPair).toHaveBeenCalledWith(unpairedLan);

    // Unpaired relay host exposes Pair by key and omits Pair by PIN
    const relayCard = screen.getByRole('article', { name: 'Arch Linux workstation' });
    expect(within(relayCard).queryByRole('button', { name: tr('devices.pinPairing') })).toBeNull();
    fireEvent.click(within(relayCard).getByRole('button', { name: tr('devices.keyPairing') }));
    expect(handlers.onRequestKeyPair).toHaveBeenCalledWith(unpairedRelay);

    // Every button has an accessible name
    for (const btn of screen.getAllByRole('button')) {
      expect(btn).toHaveAccessibleName();
    }
  });

  it.each([FleetCardsGrid, FleetCompactGrid])('keeps offline devices visible and locks both launch actions in %s', Grid => {
    const online = { ...fixture.fleet[0], display_name: 'Online' };
    const offline = { ...fixture.fleet[1], display_name: 'Unavailable', online: false, rtt_ms: 8 };
    const devices = [online, offline];
    const handlers = makeHandlers();
    const { rerender } = render(<Grid fleet={devices} {...handlers} />);
    const unavailable = within(screen.getByRole('article', { name: offline.display_name }));
    expect(unavailable.getByText(new RegExp(tr('access.offline')))).toBeVisible();
    expect(unavailable.queryByText(/8 ms/)).toBeNull();
    expect(unavailable.getByRole('button', { name: tr('nav.openDesktop') })).toBeDisabled();

    rerender(<Grid fleet={devices} launches={[{ deviceId: online.device_id, displayName: online.display_name,
      pinnedEd25519Hex: online.ed25519_pubkey_hex, appId: 1 }]} {...handlers} />);
    expect(screen.getByRole('button', { name: tr('connection.connecting') })).toBeDisabled();
    expect(screen.getByRole('button', { name: tr('nav.openDesktop') })).toBeDisabled();
  });

  it('renders empty state with refresh action when no remote hosts exist', async () => {
    await syncLanguageFromBackend('en');
    const handlers = makeHandlers();
    render(<FleetCompactGrid fleet={[fixture.fleet[3]]} {...handlers} />);
    expect(screen.getByText(tr('devices.empty'))).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: tr('nav.refresh') }));
    expect(handlers.onRefresh).toHaveBeenCalledTimes(1);
  });
});
