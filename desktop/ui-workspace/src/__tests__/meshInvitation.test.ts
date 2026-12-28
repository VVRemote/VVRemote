import { describe, expect, it, vi } from 'vitest';
import {
  currentMesh,
  isOverlayIpv4,
  parseDirectOverlayInvite,
  parseMeshInvite,
  withMesh,
  withOverlayHost,
  pairMeshInvitation,
} from '@/lib/meshInvitation';
import { DEFAULT_EASYTIER_BOOTSTRAP_PEER as seed } from '@/generated/vspConstants';
import { buildPairingQrCells } from '@/lib/qrMatrixSvg';
import { type HostDiagnosticsSnapshot } from '@/lib/tauriBridge';
import type { WorkbenchStore } from '@/store/workbenchTypes';

const rpc = vi.hoisted(() => vi.fn());
vi.mock('@/lib/tauriBridge', async (get) => ({
  ...(await get<typeof import('@/lib/tauriBridge')>()), invokeDesktopCommand: rpc,
}));

const plain = 'vsp://pair?host=192.168.1.2%3A48019&fp=' + 'a2'.repeat(32) + '&token=' + '3c'.repeat(16);
const host = {
  easytier_enabled: true, easytier_network_name: '家 office', easytier_network_secret: 'A+B &#=',
  easytier_peers: 'wss://test.invalid:4443, udp://mesh.invalid:11010',
};
const diagnostics = { easytier_running: true, easytier_local_ipv4: '10.144.8.5/24' } as HostDiagnosticsSnapshot;
const full = withMesh(plain, currentMesh(host, diagnostics));
describe('QR network invitations', () => {
  it('shares just the official entry and omits it when explicitly disabled', () => {
    const peers = currentMesh({ ...host, easytier_peers: seed }, diagnostics);
    const raw = withMesh(plain, peers);
    expect(buildPairingQrCells(raw)).not.toBeNull();
    expect(parseMeshInvite(raw)?.peers).toEqual(seed);
    expect(currentMesh({ ...host, easytier_peers: '' }, diagnostics)).toBeNull();
  });
  it('keeps ordinary codes unchanged and encodes invitations longer than the old 230 byte limit', () => {
    expect(withMesh(plain, null)).toBe(plain);
    expect(parseMeshInvite(plain)).toBeNull();
    expect(currentMesh(host, null)).toBeNull();
    expect(currentMesh({ ...host, easytier_enabled: false }, diagnostics)).toBeNull();
    expect(full.length).toBeGreaterThan(230);
    expect(buildPairingQrCells(full)!.size).toBeGreaterThan(53);
    expect(buildPairingQrCells('a'.repeat(2500))).toBeNull();
  });

  it('preserves Unicode and symbols but strips the room settings from the handshake', () => {
    const result = parseMeshInvite(full)!;
    expect(result.room).toBe(host.easytier_network_name);
    expect(result.secret).toBe(host.easytier_network_secret);
    expect(result.peers).toBe(host.easytier_peers);
    const query = new URL(result.request).searchParams;
    expect(Array.from(query.keys())).toEqual(['host', 'fp', 'token']);
    expect(query.get('host')).toBe('10.144.8.5:48019');
    expect(query.get('fp')).toBe('a2'.repeat(32));
  });

  it('rejects duplicated identities, partial imports and non-mesh destinations', () => {
    for (const bad of [full + '&fp=bad', full + '&room=other', plain + '&secret=x',
         full.replace('10.144.8.5','127.0.0.1'), full.replace('test.invalid','localhost')]) {
      expect(() => parseMeshInvite(bad)).toThrow();
    }
  });

  it.each([true, false])('only commits settings on verified pairing, ok=%s', async ok => {
    const previous = { ...host, easytier_network_name: 'old' };
    const state = { hostConfig: { ...previous }, dirtyConfigPatch: {},
      commitScopedConfigPatch: async (patch: object) => { Object.assign(state.hostConfig, patch); },
    } as unknown as WorkbenchStore;
    rpc.mockResolvedValueOnce({host_diagnostics: {easytier_peers: [{virtual_ipv4: '10.144.8.5'}]}});
    const connect = vi.fn().mockResolvedValue({ok, message: ''});
    expect((await pairMeshInvitation(() => state, full, connect)).ok).toBe(ok);
    expect(connect).toHaveBeenCalledWith(parseMeshInvite(full)!.request);
    expect(state.hostConfig).toEqual(ok ? host : previous);
  });
});

it('imports only active addresses and never inherits a grant from a different room', async()=>{
  const cfg = {...host,easytier_network_name:'old',easytier_enable_relay:true,easytier_p2p_only:false,
    easytier_server_relay_rules:{'udp://mesh.invalid:11010':true},
    easytier_saved_servers:[{uri:'udp://paused.invalid:11010',enabled:false,name:'inactive'}]};
  expect(withMesh(plain,currentMesh(cfg,diagnostics))).not.toContain('paused.invalid');
  const state = {hostConfig: cfg,dirtyConfigPatch:{},commitScopedConfigPatch: async (patch:object)=>{
    Object.assign(cfg,patch);
  }} as unknown as WorkbenchStore;
  rpc.mockResolvedValueOnce({host_diagnostics:{easytier_peers:[{virtual_ipv4:'10.144.8.5'}]}});
  expect((await pairMeshInvitation(()=>state,full,async()=>({ok:true,message:''}))).ok).toBe(true);
  expect(cfg.easytier_server_relay_rules).toEqual({});
  expect(cfg.easytier_p2p_only).toBe(true);
  expect(cfg.easytier_enable_relay).toBe(false);
});

describe('Direct third-party overlay invitations', () => {
  const fp = 'a2'.repeat(32);
  const token = '3c'.repeat(16);

  it('validates Tailscale 100.64.0.0/10, ZeroTier, and WireGuard host invitations without EasyTier room fields', () => {
    for (const ip of ['100.64.12.34', '100.127.255.1', '10.8.0.2', '10.147.20.5', '172.25.0.4', '192.168.192.9']) {
      expect(isOverlayIpv4(ip)).toBe(true);
      const rewritten = withOverlayHost(plain, ip);
      expect(rewritten).not.toBe('');
      const parsed = parseDirectOverlayInvite(rewritten);
      expect(parsed).not.toBeNull();
      expect(parsed!.host).toBe(`${ip}:48019`);
      expect(parsed!.fp).toBe(fp);
      expect(parsed!.token).toBe(token);
      expect(parseMeshInvite(rewritten)).toBeNull();
      const query = new URL(parsed!.request).searchParams;
      expect(Array.from(query.keys())).toEqual(['host', 'fp', 'token']);
      expect(query.get('host')).toBe(`${ip}:48019`);
    }
  });

  it('rejects Fake-IP, loopback, EasyTier subnets, and public WAN in direct overlay invitations', () => {
    for (const badIp of ['198.18.0.1', '198.19.254.1', '127.0.0.1', '10.144.8.5', '10.126.1.2', '58.213.44.9']) {
      expect(isOverlayIpv4(badIp)).toBe(false);
      expect(withOverlayHost(plain, badIp)).toBe('');
      const directUri = `vsp://pair?host=${badIp}%3A48019&fp=${fp}&token=${token}`;
      expect(parseDirectOverlayInvite(directUri)).toBeNull();
    }
    // EasyTier room invitations are handled by parseMeshInvite, not parseDirectOverlayInvite.
    expect(parseDirectOverlayInvite(full)).toBeNull();
  });
});

describe('live mesh join phases and failure diagnostics', () => {
  it('emits ordered join phases from applying_config through pairing_rpc', async () => {
    vi.useFakeTimers();
    try {
      const previous = { ...host, easytier_network_name: 'old' };
      const state = {
        hostConfig: { ...previous },
        dirtyConfigPatch: {},
        commitScopedConfigPatch: async (patch: object) => { Object.assign(state.hostConfig, patch); },
      } as unknown as WorkbenchStore;
      rpc
        .mockResolvedValueOnce({ host_diagnostics: { easytier_running: false } })
        .mockResolvedValueOnce({ host_diagnostics: { easytier_running: true, easytier_route_sync_pending: true, easytier_peers: [] } })
        .mockResolvedValueOnce({ host_diagnostics: { easytier_running: true, easytier_route_sync_pending: false, easytier_peers: [] } })
        .mockResolvedValueOnce({ host_diagnostics: { easytier_running: true, easytier_peers: [{ virtual_ipv4: '10.144.8.5' }] } });
      const phases: string[] = [];
      const pending = pairMeshInvitation(
        () => state,
        full,
        async () => ({ ok: true, message: 'ok' }),
        p => phases.push(p.phase),
      );
      await vi.advanceTimersByTimeAsync(2000);
      const res = await pending;
      expect(res.ok).toBe(true);
      expect(phases).toEqual([
        'applying_config',
        'starting_mesh',
        'syncing_routes',
        'discovering_peer',
        'pairing_rpc',
      ]);
    } finally {
      vi.useRealTimers();
    }
  });

  it('short-circuits on easytier_error and rolls back previous config', async () => {
    const previous = { ...host, easytier_network_name: 'old' };
    const state = {
      hostConfig: { ...previous },
      dirtyConfigPatch: {},
      commitScopedConfigPatch: async (patch: object) => { Object.assign(state.hostConfig, patch); },
    } as unknown as WorkbenchStore;
    rpc.mockResolvedValueOnce({
      host_diagnostics: { easytier_running: true, easytier_error: 'bootstrap handshake refused' },
    });
    const res = await pairMeshInvitation(() => state, full, async () => ({ ok: true, message: 'ok' }));
    expect(res.ok).toBe(false);
    expect(res.message).not.toContain('bootstrap handshake refused');
    expect(res.message.length).toBeGreaterThan(0);
    expect(state.hostConfig).toEqual(previous);
  });

  it('reports stalled route sync on timeout and rolls back config', async () => {
    vi.useFakeTimers();
    try {
      const previous = { ...host, easytier_network_name: 'old' };
      const state = {
        hostConfig: { ...previous },
        dirtyConfigPatch: {},
        commitScopedConfigPatch: async (patch: object) => { Object.assign(state.hostConfig, patch); },
      } as unknown as WorkbenchStore;
      rpc.mockResolvedValue({
        host_diagnostics: {
          easytier_running: true,
          easytier_route_sync_pending: true,
          easytier_route_sync_stalled: true,
          easytier_peers: [],
        },
      });
      const pending = pairMeshInvitation(() => state, full, async () => ({ ok: true, message: 'ok' }));
      await vi.advanceTimersByTimeAsync(21000);
      const res = await pending;
      expect(res.ok).toBe(false);
      expect(res.message.toLowerCase()).toMatch(/stall|停滞/);
      expect(state.hostConfig).toEqual(previous);
    } finally {
      rpc.mockReset();
      vi.useRealTimers();
    }
  });
});
