import { tr } from '@/i18n';
import { type HostDiagnosticsSnapshot, type HostRuntimePollPayload, invokeDesktopCommand, validateEasyTierUrisLocal } from './tauriBridge';
import type { WorkbenchStore } from '@/store/workbenchTypes';

export interface MeshInvite {
  mesh: string;
  room: string;
  secret: string;
  peers: string;
}

const validText = (value: string, limit: number) =>
  value.length <= limit && !/[\u0000-\u001f\u007f]/.test(value);

function parseCanonicalIpv4(ip: string): number[] | null {
  const octets = ip.trim().split('.');
  if (octets.length !== 4 || !octets.every(v => /^(0|[1-9]\d{0,2})$/.test(v) && +v < 256)) return null;
  return octets.map(Number);
}

export function isOverlayIpv4(ip: string): boolean {
  const o = parseCanonicalIpv4(ip);
  if (!o) return false;
  // Reject loopback, unspecified, link-local, multicast/reserved, Clash Fake-IP, and EasyTier subnets.
  if (o[0] === 0 || o[0] === 127 || o[0] >= 224) return false;
  if (o[0] === 169 && o[1] === 254) return false;
  if (o[0] === 198 && (o[1] === 18 || o[1] === 19)) return false;
  if (o[0] === 10 && (o[1] === 144 || o[1] === 126)) return false;
  // Accept RFC 6598 CGNAT / Tailscale (100.64.0.0/10) and RFC 1918 WireGuard / ZeroTier subnets.
  if (o[0] === 100 && o[1] >= 64 && o[1] <= 127) return true;
  if (o[0] === 10) return true;
  if (o[0] === 172 && o[1] >= 16 && o[1] <= 31) return true;
  if (o[0] === 192 && o[1] === 168) return true;
  return false;
}

function normalize(settings: MeshInvite): MeshInvite | null {
  const { mesh, room, secret, peers } = settings;
  const octets = parseCanonicalIpv4(mesh);
  if (!octets || !(mesh.startsWith('10.144.') || mesh.startsWith('10.126.'))) return null;
  if (!room.trim() || !validText(room, 128) || !validText(secret, 512) || !peers || peers.length > 1400
    || /[@\\#\u0000]/.test(peers)) return null;
  const report = validateEasyTierUrisLocal(peers);
  if (!report.valid_uris.length || report.valid_uris.length > 8
    || report.rejected_entries.length || report.stripped_loopback_or_synthetic.length) return null;
  return { mesh, room: room.trim(), secret, peers: report.valid_uris.join(', ') };
}

export function currentMesh(config: Record<string, unknown>, diagnostics: HostDiagnosticsSnapshot | null) {
  if (!config.easytier_enabled || !diagnostics?.easytier_running) return null;
  return normalize({
    mesh: diagnostics.easytier_local_ipv4?.split('/')[0] ?? '',
    room: String(config.easytier_network_name ?? ''),
    secret: String(config.easytier_network_secret ?? ''),
    peers: String(config.easytier_peers ?? ''),
  });
}

export function withMesh(invitation: string, settings: MeshInvite | null) {
  if (!settings) return invitation;
  const url = new URL(invitation);
  if (url.protocol !== 'vsp:' || url.host !== 'pair' || (url.searchParams.get('token')?.length ?? 0) < 16)
    return '';
  for (const [key, value] of Object.entries(settings)) url.searchParams.set(key, value);
  return url.toString();
}

export function withOverlayHost(invitation: string, overlayHost: string | null | undefined): string {
  const target = overlayHost?.trim() ?? '';
  if (!target) return invitation;
  let url: URL;
  try { url = new URL(invitation); } catch { return ''; }
  if (url.protocol !== 'vsp:' || url.host !== 'pair' || (url.searchParams.get('token')?.length ?? 0) < 16)
    return '';
  const match = /^([^:]+)(?::(\d{1,5}))?$/.exec(target);
  if (!match || !isOverlayIpv4(match[1])) return '';
  const existingHost = url.searchParams.get('host') ?? '';
  const existingPort = Number(existingHost.match(/:(\d{1,5})$/)?.[1]);
  const port = match[2] ? Number(match[2]) : existingPort;
  if (!port || port > 65535) return '';
  url.searchParams.set('host', `${match[1]}:${port}`);
  for (const key of ['mesh', 'room', 'secret', 'peers']) url.searchParams.delete(key);
  return url.toString();
}

export interface DirectOverlayInvite {
  host: string;
  fp: string;
  token: string;
  request: string;
}

export function parseDirectOverlayInvite(raw: string): DirectOverlayInvite | null {
  const trimmed = raw.trim();
  if (!trimmed.startsWith('vsp://')) return null;
  let url: URL;
  try { url = new URL(trimmed); } catch { return null; }
  const q = url.searchParams;
  if (['room', 'secret', 'peers'].some(key => q.has(key))) return null;
  if (trimmed.length > 8192 || url.host !== 'pair' || url.hash || url.username || url.password) return null;
  if (['host', 'fp', 'token'].some(key => q.getAll(key).length !== 1)) return null;
  const fp = q.get('fp')!;
  const token = q.get('token')!;
  if (!/^[a-f0-9]{64}$/i.test(fp) || !/^[a-f0-9]{32}$/i.test(token)) return null;
  const host = q.get('host')!;
  const hostMatch = /^([^:]+):(\d{1,5})$/.exec(host);
  if (!hostMatch) return null;
  const port = Number(hostMatch[2]);
  if (!port || port > 65535) return null;
  const candidateIp = q.has('mesh') ? (q.getAll('mesh').length === 1 ? q.get('mesh')! : '') : hostMatch[1];
  if (!isOverlayIpv4(candidateIp)) return null;
  const address = `${candidateIp}:${port}`;
  const request = new URL('vsp://pair');
  request.searchParams.set('host', address);
  request.searchParams.set('fp', fp);
  request.searchParams.set('token', token);
  return { host: address, fp, token, request: request.toString() };
}

// Use only the pinned host and the one-time token for the actual pairing RPC.
// The room secret stays on the two devices that import or export the invitation.
export function parseMeshInvite(raw: string) {
  if (!raw.trim().startsWith('vsp://')) return null;
  const url = new URL(raw.trim());
  const q = url.searchParams;
  const fields = ['mesh', 'room', 'secret', 'peers'];
  if (!fields.some(key => q.has(key))) return null;
  const invalid = () => { throw new Error('invalid invitation'); };
  if (raw.length > 8192 || url.host !== 'pair' || url.hash || url.username || url.password
    || [...fields, 'host', 'fp', 'token'].some(key => q.getAll(key).length !== 1)
    || !/^[a-f0-9]{64}$/i.test(q.get('fp')!) || !/^[a-f0-9]{32}$/i.test(q.get('token')!)) return invalid();
  const host = q.get('host')!;
  const port = Number(host.match(/:(\d{1,5})$/)?.[1]);
  const invite = normalize({ mesh: q.get('mesh')!, room: q.get('room')!, secret: q.get('secret')!, peers: q.get('peers')! });
  if (!invite || !port || port > 65535) return invalid();
  const address = invite.mesh + ':' + port;
  const request = new URL('vsp://pair');
  request.searchParams.set('host', address);
  request.searchParams.set('fp', q.get('fp')!);
  request.searchParams.set('token', q.get('token')!);
  return { ...invite, request: request.toString() };
}

export const hasMeshInvite = (s: string) => s.trim().startsWith('vsp://') && /[?&]mesh=/.test(s);
let joining = false;

export type MeshJoinPhase =
  | 'applying_config'
  | 'starting_mesh'
  | 'syncing_routes'
  | 'discovering_peer'
  | 'pairing_rpc';

export interface MeshJoinProgress {
  phase: MeshJoinPhase;
  elapsedMs: number;
}

export function formatMeshJoinProgress(progress: MeshJoinProgress): string {
  const sec = String(Math.floor(progress.elapsedMs / 1000));
  switch (progress.phase) {
    case 'applying_config': return tr('connection.meshPhaseApplying', sec);
    case 'starting_mesh': return tr('connection.meshPhaseStarting', sec);
    case 'syncing_routes': return tr('connection.meshPhaseSyncing', sec);
    case 'discovering_peer': return tr('connection.meshPhaseDiscovering', sec);
    case 'pairing_rpc': return tr('connection.meshPhasePairing', sec);
  }
}

export async function pairMeshInvitation(
  get: () => WorkbenchStore,
  raw: string,
  pair: (clean: string) => Promise<{ ok: boolean; message: string }>,
  onProgress?: (progress: MeshJoinProgress) => void,
) {
  const failed = (key: Parameters<typeof tr>[0] = 'connection.meshJoinFailed') => ({ ok: false, message: tr(key) });
  let invitation;
  try { invitation = parseMeshInvite(raw); }
  catch { return { ok: false, message: tr('connection.meshInvalid') }; }
  if (!invitation || joining) return failed();
  const { mesh, room, secret, peers, request } = invitation;
  const patch: Record<string, unknown> = {
    easytier_enabled: true, easytier_network_name: room, easytier_network_secret: secret, easytier_peers: peers,
  };
  // An invitation only shares access to the mesh. It cannot grant relay
  // rights, even if a previous room used one of the same server addresses.
  const existing = get().hostConfig;
  if (existing.easytier_peers !== peers || existing.easytier_network_name !== room ||
      existing.easytier_network_secret !== secret) {
    if (existing.easytier_server_relay_rules != null) patch.easytier_server_relay_rules = {};
    if (existing.easytier_enable_relay != null) patch.easytier_enable_relay = false;
    if (existing.easytier_p2p_only != null) patch.easytier_p2p_only = true;
  }
  const keys = Object.keys(patch);
  const matches = () => keys.every(k => k === 'easytier_server_relay_rules'
    ? get().hostConfig[k] != null && Object.keys(get().hostConfig[k] as object).length === 0
    : get().hostConfig[k] === patch[k]);
  const previous = Object.fromEntries(keys.map(k => [k, get().hostConfig[k] ?? (k === 'easytier_enabled' ? false : '')]));
  if (keys.some(k => k in get().dirtyConfigPatch)) return failed();
  const change = !matches();
  joining = true;
  let paired = false;
  const startedAt = performance.now();
  const report = (phase: MeshJoinPhase) =>
    onProgress?.({ phase, elapsedMs: Math.max(0, Math.round(performance.now() - startedAt)) });
  let lastPhase: MeshJoinPhase = 'starting_mesh';
  let routeSyncStalled = false;
  try {
    if (change) {
      report('applying_config');
      await get().commitScopedConfigPatch(patch);
    }
    const end = performance.now() + 20000;
    while (performance.now() < end) {
      const state = await invokeDesktopCommand<HostRuntimePollPayload>('get_host_runtime_poll', {
        includeDiagnostics: true,
      });
      const diag = state.host_diagnostics;
      if (diag?.easytier_error?.trim()) {
        return failed('connection.meshBootstrapError');
      }
      if (diag?.easytier_peers?.some(p => p.virtual_ipv4 === mesh)) {
        report('pairing_rpc');
        const res = await pair(request);
        paired = res.ok;
        return res;
      }
      routeSyncStalled = false;
      if (!diag?.easytier_running) {
        lastPhase = 'starting_mesh';
      } else if (diag.easytier_route_sync_stalled) {
        lastPhase = 'syncing_routes';
        routeSyncStalled = true;
      } else if (diag.easytier_route_sync_pending) {
        lastPhase = 'syncing_routes';
      } else {
        lastPhase = 'discovering_peer';
      }
      report(lastPhase);
      await new Promise(resolve => setTimeout(resolve, 500));
    }
    if (routeSyncStalled) return failed('connection.meshRouteStalled');
    if (lastPhase === 'starting_mesh') return failed('connection.meshStartFailed');
    if (lastPhase === 'syncing_routes') return failed('connection.meshRouteSyncTimeout');
    return failed('connection.meshPeerNotFound');
  } catch { return failed(); }
  finally {
    try {
      if (!paired && change && matches()) await get().commitScopedConfigPatch(previous);
    } catch {
      return { ok: false, message: tr('connection.checkMesh') };
    } finally { joining = false; }
  }
}
