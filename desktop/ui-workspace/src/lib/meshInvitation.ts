import { tr } from '@/i18n';
import {
  type HostDiagnosticsSnapshot,
  type HostRuntimePollPayload,
  invokeDesktopCommand,
  type PairRemoteHostResult,
  validateEasyTierUrisLocal,
} from './tauriBridge';
import {
  decodeRelayBundle,
  encodeRelayBundle,
  isValidServerPubkeyHex,
  RELAY_BUNDLE_PREFIX,
  RELAY_BUNDLE_VERSION,
  type RelayServerPin,
} from './relayBundle';
import type { WorkbenchStore } from '@/store/workbenchTypes';

export interface MeshInvite {
  mesh: string;
  room: string;
  secret: string;
  peers: string;
  servers?: RelayServerPin[];
}

export interface ParsedMeshInvite extends MeshInvite {
  request: string;
  legacyPlaintext: boolean;
}

export interface MeshInviteParseOptions {
  passphrase?: string;
  allowLegacyPlaintext?: boolean;
}

export type MeshInviteErrorCode = 'invalid' | 'passphrase_required' | 'decrypt_failed' | 'legacy_confirmation_required';

export class MeshInviteError extends Error {
  constructor(public readonly code: MeshInviteErrorCode, message = code) {
    super(message);
    this.name = 'MeshInviteError';
  }
}

const validText = (value: string, limit: number) =>
  value.length <= limit && !/[\u0000-\u001f\u007f]/.test(value);

function normalize(settings: MeshInvite): MeshInvite | null {
  const { mesh, room, secret, peers } = settings;
  const octets = mesh.split('.');
  if (octets.length !== 4 || !octets.every(v => /^(0|[1-9]\d{0,2})$/.test(v) && +v < 256)
    || !(mesh.startsWith('10.144.') || mesh.startsWith('10.126.'))) return null;
  if (!room.trim() || !validText(room, 128) || !validText(secret, 512) || !peers || peers.length > 1400
    || /[@\\#\u0000]/.test(peers)) return null;
  const report = validateEasyTierUrisLocal(peers);
  if (!report.valid_uris.length || report.valid_uris.length > 8
    || report.rejected_entries.length || report.stripped_loopback_or_synthetic.length) return null;
  const validSet = new Set(report.valid_uris);
  const servers: RelayServerPin[] = [];
  for (const srv of settings.servers ?? []) {
    const srvRep = validateEasyTierUrisLocal(srv.uri);
    if (srvRep.valid_uris.length !== 1 || srvRep.rejected_entries.length || srvRep.stripped_loopback_or_synthetic.length) {
      return null;
    }
    const normUri = srvRep.valid_uris[0];
    if (!validSet.has(normUri)) continue;
    if (srv.server_pubkey_hex !== undefined && !isValidServerPubkeyHex(srv.server_pubkey_hex)) return null;
    servers.push({
      ...(srv.name?.trim() ? { name: srv.name.trim().slice(0, 64) } : {}),
      uri: normUri,
      ...(srv.server_pubkey_hex ? { server_pubkey_hex: srv.server_pubkey_hex } : {}),
    });
  }
  return { mesh, room: room.trim(), secret, peers: report.valid_uris.join(', '), ...(servers.length ? { servers } : {}) };
}

export function currentMesh(config: Record<string, unknown>, diagnostics: HostDiagnosticsSnapshot | null): MeshInvite | null {
  if (!config.easytier_enabled || !diagnostics?.easytier_running) return null;
  const peersRaw = String(config.easytier_peers ?? '');
  const activeUris = new Set(validateEasyTierUrisLocal(peersRaw).valid_uris);
  const saved = Array.isArray(config.easytier_saved_servers) ? config.easytier_saved_servers : [];
  const servers: RelayServerPin[] = [];
  for (const row of saved) {
    if (!row || typeof row !== 'object') continue;
    const entry = row as Record<string, unknown>;
    if (typeof entry.uri !== 'string') continue;
    const norm = validateEasyTierUrisLocal(entry.uri).valid_uris[0];
    if (!norm || !activeUris.has(norm)) continue;
    const pubkey = typeof entry.serverPubkeyHex === 'string'
      ? entry.serverPubkeyHex
      : typeof entry.server_pubkey_hex === 'string'
        ? entry.server_pubkey_hex
        : undefined;
    if (pubkey && isValidServerPubkeyHex(pubkey)) {
      servers.push({ uri: norm, server_pubkey_hex: pubkey });
    }
  }
  return normalize({
    mesh: diagnostics.easytier_local_ipv4?.split('/')[0] ?? '',
    room: String(config.easytier_network_name ?? ''),
    secret: String(config.easytier_network_secret ?? ''),
    peers: peersRaw,
    servers,
  });
}

/**
 * Attaches an encrypted `vsp-relay://enc1/` bundle to a `vsp://pair` URI.
 * Never writes plaintext `secret=` or room parameters into the invitation URL.
 */
export function withMesh(invitation: string, settings: MeshInvite | null, encryptedBundle?: string): string {
  if (!settings) return invitation;
  if (!encryptedBundle || !encryptedBundle.startsWith(RELAY_BUNDLE_PREFIX)) return '';
  let url: URL;
  try {
    url = new URL(invitation);
  } catch {
    return '';
  }
  if (url.protocol !== 'vsp:' || url.host !== 'pair' || (url.searchParams.get('token')?.length ?? 0) < 16) {
    return '';
  }
  url.searchParams.delete('mesh');
  url.searchParams.delete('room');
  url.searchParams.delete('secret');
  url.searchParams.delete('peers');
  url.searchParams.set('bundle', encryptedBundle);
  return url.toString();
}

export async function buildEncryptedMeshInvite(
  invitation: string,
  settings: MeshInvite | null,
  passphrase: string,
): Promise<string> {
  if (!settings) return invitation;
  const clean = normalize(settings);
  if (!clean) return '';
  const bundle = await encodeRelayBundle(
    {
      v: RELAY_BUNDLE_VERSION,
      mesh: clean.mesh,
      room: clean.room,
      secret: clean.secret,
      peers: clean.peers.split(',').map(p => p.trim()).filter(Boolean),
      ...(clean.servers?.length ? { servers: clean.servers } : {}),
    },
    passphrase,
  );
  return withMesh(invitation, clean, bundle);
}

export const isEncryptedMeshInvite = (s: string) => s.trim().startsWith('vsp://') && /[?&]bundle=/.test(s);
export const isLegacyPlaintextMeshInvite = (s: string) =>
  s.trim().startsWith('vsp://') && /[?&](?:mesh|room|secret|peers)=/.test(s) && !/[?&]bundle=/.test(s);
export const hasMeshInvite = (s: string) => isEncryptedMeshInvite(s) || isLegacyPlaintextMeshInvite(s);

function buildCleanRequest(mesh: string, port: number, fp: string, token: string): string {
  const request = new URL('vsp://pair');
  request.searchParams.set('host', `${mesh}:${port}`);
  request.searchParams.set('fp', fp);
  request.searchParams.set('token', token);
  return request.toString();
}

// Use only the pinned host and the one-time token for the actual pairing RPC.
// The room secret stays encrypted in transit and is never forwarded to the pairing RPC.
export async function parseMeshInvite(
  raw: string,
  options: MeshInviteParseOptions = {},
): Promise<ParsedMeshInvite | null> {
  const trimmed = raw.trim();
  if (!trimmed.startsWith('vsp://')) return null;
  let url: URL;
  try {
    url = new URL(trimmed);
  } catch {
    throw new MeshInviteError('invalid');
  }
  const q = url.searchParams;
  const legacyFields = ['mesh', 'room', 'secret', 'peers'];
  const hasBundle = q.has('bundle');
  const hasLegacy = legacyFields.some(key => q.has(key));
  if (!hasBundle && !hasLegacy) return null;
  if (hasBundle && hasLegacy) throw new MeshInviteError('invalid');
  if (trimmed.length > 8192 || url.host !== 'pair' || url.hash || url.username || url.password
    || ['host', 'fp', 'token'].some(key => q.getAll(key).length !== 1)
    || !/^[a-f0-9]{64}$/i.test(q.get('fp')!) || !/^[a-f0-9]{32}$/i.test(q.get('token')!)) {
    throw new MeshInviteError('invalid');
  }
  const host = q.get('host')!;
  const port = Number(host.match(/:(\d{1,5})$/)?.[1]);
  if (!port || port > 65535) throw new MeshInviteError('invalid');

  if (hasBundle) {
    if (q.getAll('bundle').length !== 1) throw new MeshInviteError('invalid');
    const bundle = q.get('bundle')!;
    if (!bundle.startsWith(RELAY_BUNDLE_PREFIX)) throw new MeshInviteError('invalid');
    if (!options.passphrase) throw new MeshInviteError('passphrase_required');
    let decoded;
    try {
      decoded = await decodeRelayBundle(bundle, options.passphrase);
    } catch {
      throw new MeshInviteError('decrypt_failed');
    }
    const peersStr = (decoded.peers ?? []).join(', ');
    const invite = normalize({
      mesh: decoded.mesh ?? '',
      room: decoded.room ?? '',
      secret: decoded.secret ?? '',
      peers: peersStr,
      servers: decoded.servers,
    });
    if (!invite) throw new MeshInviteError('invalid');
    return {
      ...invite,
      request: buildCleanRequest(invite.mesh, port, q.get('fp')!, q.get('token')!),
      legacyPlaintext: false,
    };
  }

  if (legacyFields.some(key => q.getAll(key).length !== 1)) throw new MeshInviteError('invalid');
  const invite = normalize({
    mesh: q.get('mesh')!,
    room: q.get('room')!,
    secret: q.get('secret')!,
    peers: q.get('peers')!,
  });
  if (!invite) throw new MeshInviteError('invalid');
  if (!options.allowLegacyPlaintext) throw new MeshInviteError('legacy_confirmation_required');
  return {
    ...invite,
    request: buildCleanRequest(invite.mesh, port, q.get('fp')!, q.get('token')!),
    legacyPlaintext: true,
  };
}

let joining = false;

export type MeshJoinPhase = 'applying_config' | 'starting_mesh' | 'syncing_routes' | 'discovering_peer' | 'pairing_rpc';

export interface MeshJoinProgress {
  phase: MeshJoinPhase;
  elapsedMs: number;
}

export interface MeshInvitePairOptions extends MeshInviteParseOptions {
  onProgress?: (progress: MeshJoinProgress) => void;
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
  pair: (clean: string) => Promise<PairRemoteHostResult>,
  options: MeshInvitePairOptions = {},
): Promise<PairRemoteHostResult> {
  const failed = (key: Parameters<typeof tr>[0] = 'connection.meshJoinFailed'): PairRemoteHostResult => ({
    ok: false,
    message: tr(key),
  });
  let invitation: ParsedMeshInvite | null;
  try {
    invitation = await parseMeshInvite(raw, options);
  } catch (err) {
    if (err instanceof MeshInviteError) {
      if (err.code === 'passphrase_required') return { ok: false, message: tr('connection.passphraseRequired') };
      if (err.code === 'decrypt_failed') return { ok: false, message: tr('connection.bundleDecryptFailed') };
      if (err.code === 'legacy_confirmation_required') return { ok: false, message: tr('connection.legacyConfirmRequired') };
    }
    return { ok: false, message: tr('connection.meshInvalid') };
  }
  if (!invitation || joining) return failed();
  const { mesh, room, secret, peers, servers, request } = invitation;
  const patch: Record<string, unknown> = {
    easytier_enabled: true, easytier_network_name: room, easytier_network_secret: secret, easytier_peers: peers,
  };
  // An invitation only shares access to the mesh. It cannot grant relay
  // rights, even if a previous room used one of the same server addresses.
  const existing = get().hostConfig;
  if (servers && servers.length > 0) {
    const prevSaved = Array.isArray(existing.easytier_saved_servers)
      ? (existing.easytier_saved_servers as Array<Record<string, unknown>>)
      : [];
    const byUri = new Map<string, Record<string, unknown>>();
    for (const s of prevSaved) {
      if (typeof s.uri === 'string') byUri.set(s.uri, { ...s });
    }
    for (const pin of servers) {
      const prev = byUri.get(pin.uri);
      byUri.set(pin.uri, {
        id: typeof prev?.id === 'string' ? prev.id : `imported-${byUri.size}`,
        name: pin.name || (typeof prev?.name === 'string' ? prev.name : ''),
        uri: pin.uri,
        enabled: true,
        allowRelay: false,
        ...(pin.server_pubkey_hex ? { serverPubkeyHex: pin.server_pubkey_hex } : {}),
      });
    }
    patch.easytier_saved_servers = [...byUri.values()];
  }
  if (existing.easytier_peers !== peers || existing.easytier_network_name !== room
    || existing.easytier_network_secret !== secret) {
    if (existing.easytier_server_relay_rules != null) patch.easytier_server_relay_rules = {};
    if (existing.easytier_enable_relay != null) patch.easytier_enable_relay = false;
    if (existing.easytier_p2p_only != null) patch.easytier_p2p_only = true;
  }
  const keys = Object.keys(patch);
  const matches = () => keys.every(k => {
    if (k === 'easytier_server_relay_rules') {
      return get().hostConfig[k] != null && Object.keys(get().hostConfig[k] as object).length === 0;
    }
    if (k === 'easytier_saved_servers') {
      return JSON.stringify(get().hostConfig[k]) === JSON.stringify(patch[k]);
    }
    return get().hostConfig[k] === patch[k];
  });
  const previous = Object.fromEntries(keys.map(k => [
    k,
    get().hostConfig[k] ?? (k === 'easytier_enabled' ? false : k === 'easytier_saved_servers' ? [] : ''),
  ]));
  if (keys.some(k => k in get().dirtyConfigPatch)) return failed();
  const change = !matches();
  joining = true;
  let paired = false;
  const startedAt = performance.now();
  const report = (phase: MeshJoinPhase) =>
    options.onProgress?.({ phase, elapsedMs: Math.max(0, Math.round(performance.now() - startedAt)) });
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
  } catch { return failed(); } finally {
    try {
      if (!paired && change && matches()) await get().commitScopedConfigPatch(previous);
    } catch {
      return { ok: false, message: tr('connection.checkMesh') };
    } finally {
      joining = false;
    }
  }
}
