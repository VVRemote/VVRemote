import { Channel } from '@tauri-apps/api/core';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { FleetDeviceCard } from '@/lib/tauriBridge';
import type { PeerReady } from '@/lib/tauriCommandArgs';
import { initialMockBootstrap as fixture } from '@/lib/tauriMockFixture';
import { invokeDesktopCommand } from '@/lib/tauriBridge';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

const [first, second] = fixture.fleet;
const state = store.getState;
const ready = (device: FleetDeviceCard, appId: number): PeerReady => ({
  device_id: device.device_id,
  ed25519_pubkey_hex: device.ed25519_pubkey_hex.toUpperCase(),
  endpoint: device.endpoint,
  rtt_ms: 19,
  catalog: {
    name: 'Updated ' + device.device_id, running_app_id: appId,
    apps: [{ app_id: appId, title: 'Fresh catalog', category: 'game', supports_hdr10: false }],
  },
});

function report(...peers: PeerReady[]) {
  return {
    rtt_ms: Object.fromEntries(peers.map(p => [p.device_id, p.rtt_ms])),
    catalogs: Object.fromEntries(peers.map(p => [p.device_id, p.catalog])),
    targets: Object.fromEntries(peers.map(p => [p.device_id, {
      endpoint: p.endpoint, ed25519_pubkey_hex: p.ed25519_pubkey_hex,
    }])),
    nat: fixture.nat_diagnostics,
  };
}

function desktop() {
  const requests: Array<{ channel: Channel<PeerReady>; finish: (value: ReturnType<typeof report>) => void }> = [];
  mockIPC((cmd, args) => {
    if (cmd === 'refresh_controller_fleet') return [first, second];
    if (cmd === 'prewarm_controller_peers') {
      const { onPeer } = args as { onPeer: Channel<PeerReady> };
      return new Promise<ReturnType<typeof report>>(resolve => requests.push({ channel: onPeer, finish: resolve }));
    }
    throw new Error('Unexpected IPC command ' + cmd);
  });
  return async function start() {
    const count = requests.length;
    const done = state().refreshControllerNetwork(true);
    await vi.waitFor(() => expect(requests).toHaveLength(count + 1));
    const { channel, finish } = requests[count];
    expect(channel).toBeInstanceOf(Channel);
    return { channel, finish, done };
  };
}

afterEach(() => {
  clearMocks();
  Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
  store.setState(store.getInitialState(), true);
});

describe('streaming paired device catalogs during prewarm', () => {
  it('allows the preview bridge to return an empty report without constructing a channel', async () => {
    expect(await invokeDesktopCommand('prewarm_controller_peers')).toEqual({
      rtt_ms: {}, catalogs: {}, targets: {}, nat: null,
    });
    await state().refreshControllerNetwork(true);
    expect(state().fleet).toEqual([]);
  });

  it('publishes the fast peer before the slow peer and NAT, then preserves newer and unrelated app states', async () => {
    const start = desktop();
    store.setState({ runningAppIds: { [first.device_id]: 55, [second.device_id]: 88, other: 10 } });
    const { channel, finish, done } = await start();
    const quick = ready(first, 0);
    const slow = ready(second, 24);
    channel.onmessage(quick);
    expect(state().fleet[0]).toMatchObject({
      apps: quick.catalog.apps, display_name: quick.catalog.name, rtt_ms: 19,
    });
    expect(state().fleet[1]).toBe(second);
    expect(state().runningAppIds).toEqual({ [second.device_id]: 88, other: 10 });
    expect(state().natDiagnostics).toBeNull();
    state().syncDeviceCatalog(first.device_id, first.ed25519_pubkey_hex, [], 62);
    finish(report(quick, slow));
    await done;
    expect(state().fleet[0].apps).toEqual([]);
    expect(state().fleet[1].apps).toEqual(slow.catalog.apps);
    expect(state().runningAppIds).toEqual({ [first.device_id]: 62, [second.device_id]: 24, other: 10 });
    expect(state().natDiagnostics).toEqual(fixture.nat_diagnostics);
    channel.onmessage(ready(second, 99));
    expect(state().runningAppIds[second.device_id]).toBe(24);
  });

  it.each([
    ['only the apps changed', [], 7],
    ['only the running app changed', first.apps, 0],
    ['a refresh confirmed the same content', first.apps, 7],
  ] as const)('preserves a manual refresh over a cache-only report when %s', async (_, apps, running) => {
    const start = desktop();
    store.setState({ runningAppIds: { [first.device_id]: 7 } });
    const { finish, done } = await start();
    state().syncDeviceCatalog(first.device_id, first.ed25519_pubkey_hex, [...apps], running);
    // A cached device never emits onPeer. Its old copy arrives with the final NAT result.
    finish(report(ready(first, 45), ready(second, 9)));
    await done;
    expect(state().fleet[0]).toMatchObject({ display_name: first.display_name, apps, rtt_ms: 19 });
    expect(state().runningAppIds[first.device_id]).toBe(running || undefined);
    expect(state().runningAppIds[second.device_id]).toBe(9);
    expect(state().natDiagnostics).toEqual(fixture.nat_diagnostics);
    const next = await start();
    next.finish(report(ready(first, 96)));
    await next.done;
    expect(state().runningAppIds[first.device_id]).toBe(96);
  });

  it('guards per-device display changes even without a fleet change or a manual refresh event', async () => {
    const { finish, done } = await desktop()();
    store.setState({ runningAppIds: { [first.device_id]: 72 } });
    store.setState({ fleet: [first, { ...second, apps: [], display_name: 'New name' }] });
    finish(report(ready(first, 1), ready(second, 8)));
    await done;
    expect(state().runningAppIds).toEqual({ [first.device_id]: 72 });
    expect(state().fleet[0]).toEqual({ ...first, rtt_ms: 19 });
    expect(state().fleet[1]).toMatchObject({ display_name: 'New name', apps: [], rtt_ms: 19 });
  });

  it.each([
    ['revoked', { paired: false }],
    ['replaced', { ed25519_pubkey_hex: second.ed25519_pubkey_hex }],
    ['moved', { endpoint: second.endpoint }],
    ['self', { is_self_host: true }],
  ] as const)('rejects late channel and report data after the target is %s', async (_, change) => {
    const { channel, finish, done } = await desktop()();
    const changed = { ...first, ...change, apps: [], rtt_ms: 7 };
    store.setState({ fleet: [changed, second], runningAppIds: { [first.device_id]: 91 } });
    const stale = ready(first, 45);
    channel.onmessage(stale);
    expect(state().fleet[0]).toBe(changed);
    finish(report(stale));
    await done;
    expect(state().fleet[0]).toBe(changed);
    expect(state().runningAppIds).toEqual({ [first.device_id]: 91 });
  });

  it('does not accept data after a revoke/re-pair cycle or for a device added mid-batch', async () => {
    const { channel, finish, done } = await desktop()();
    const added = { ...first, device_id: 'new', ed25519_pubkey_hex: '1'.repeat(64) };
    store.setState({ fleet: [{ ...first, paired: false }, second] });
    store.setState({ fleet: [first, second, added] });
    channel.onmessage(ready(first, 1));
    channel.onmessage(ready(added, 2));
    finish(report(ready(first, 1), ready(added, 2)));
    await done;
    expect(state().fleet).toEqual([first, second, added]);
    expect(state().runningAppIds).toEqual({});
  });

  it('validates the native source key and endpoint independently from the current card', async () => {
    const { channel, finish, done } = await desktop()();
    const wrongPin = { ...ready(first, 1), ed25519_pubkey_hex: second.ed25519_pubkey_hex };
    const wrongAddress = { ...ready(second, 2), endpoint: first.endpoint };
    channel.onmessage(wrongPin);
    channel.onmessage(wrongAddress);
    finish(report(wrongPin, wrongAddress));
    await done;
    expect(state().fleet).toEqual([first, second]);
    expect(state().runningAppIds).toEqual({});
    state().syncDeviceCatalog(first.device_id, wrongPin.ed25519_pubkey_hex, [], 10);
    expect(state().fleet).toEqual([first, second]);
    expect(state().runningAppIds).toEqual({});
  });

  it('ignores the entire previous generation on a new route, including late NAT and disabled prewarm', async () => {
    const start = desktop();
    const old = await start();
    const fresh = await start();
    fresh.channel.onmessage(ready(first, 7));
    old.channel.onmessage(ready(first, 100));
    old.finish(report(ready(second, 99)));
    await old.done;
    expect(state().runningAppIds).toEqual({ [first.device_id]: 7 });
    expect(state().natDiagnostics).toBeNull();
    await state().refreshControllerNetwork(false);
    fresh.channel.onmessage(ready(second, 90));
    fresh.finish(report(ready(second, 90)));
    await fresh.done;
    expect(state().fleet).toEqual([first, second]);
    expect(state().runningAppIds).toEqual({ [first.device_id]: 7 });
    expect(state().natDiagnostics).toBeNull();
  });

  it('keeps the last running app for an RTT-only result and ignores a missing native target', async () => {
    const { finish, done } = await desktop()();
    store.setState({ runningAppIds: { [first.device_id]: 61, [second.device_id]: 62 } });
    const summary = report(ready(first, 0), ready(second, 42));
    delete summary.catalogs[first.device_id];
    delete summary.targets[second.device_id];
    finish(summary);
    await done;
    expect(state().fleet[0]).toEqual({ ...first, rtt_ms: 19 });
    expect(state().fleet[1]).toBe(second);
    expect(state().runningAppIds).toEqual({ [first.device_id]: 61, [second.device_id]: 62 });
  });
});
