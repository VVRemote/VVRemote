import { useId, useState } from 'react';
import { BadgeCheck, ChevronDown, Download, KeyRound, Pencil, Plus, Trash2, Upload } from 'lucide-react';
import { Button, Input, ModalDialog, Switch } from '@/components/ui/Primitives';
import { tr } from '@/i18n';
import { DEFAULT_EASYTIER_BOOTSTRAP_PEER as seed } from '@/generated/vspConstants';
import { isValidServerPubkeyHex } from '@/lib/relayBundle';
import { type EasyTierMeshPeerInfo, type HostDiagnosticsSnapshot, validateEasyTierUrisLocal } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

export type MeshServer = {
  id: string;
  name: string;
  uri: string;
  enabled: boolean;
  allowRelay: boolean;
  serverPubkeyHex?: string;
};

export function normalized(raw: string) {
  const r = validateEasyTierUrisLocal(raw.trim().replace(/\/$/, ''));
  if (r.valid_uris.length !== 1 || r.rejected_entries.length || r.stripped_loopback_or_synthetic.length) return '';
  return r.valid_uris[0].replace(/^(\w+:\/\/)([^/]+)/, (_, scheme, host: string) =>
    scheme + host.toLowerCase().replace(/\.(?=:\d+$)/, ''));
}

export function isOfficial(raw: string) {
  const seedHost = seed.replace(/^\w+:\/\//, '').replace(/:\d+$/, '').toLowerCase();
  const trimmed = raw.trim().replace(/\/+$/, '');
  const m = /^([a-zA-Z0-9+.-]+):\/\/(?:[^/@?#]*@)?([^/:?#]+)(?::\d+)?(?:[/?#].*)?$/.exec(
    trimmed.includes('://') ? trimmed : `udp://${trimmed}`,
  );
  if (m && m[2].toLowerCase().replace(/\.$/, '') === seedHost) return true;
  const uri = normalized(raw);
  return uri === seed || uri === seed.replace('udp://', 'tcp://');
}

function hasRelayRule(rules: Record<string, boolean>, key: string, uri?: string) {
  if (uri && rules[uri] === true) return true;
  if (rules[key] === true) return true;
  return Object.entries(rules).some(([k, v]) => v === true && (normalized(k) || k.toLowerCase()) === key);
}

export function loadServers(config: Record<string, unknown>, raw: string): MeshServer[] {
  const active = new Map<string, string>();
  for (const uri of raw.split(/[,\n;]+/).map(v => v.trim()).filter(Boolean)) {
    if (!isOfficial(uri)) active.set(normalized(uri) || uri, uri);
  }
  const rules = (config.easytier_server_relay_rules ?? {}) as Record<string, boolean>;
  const saved = Array.isArray(config.easytier_saved_servers) ? config.easytier_saved_servers : [];
  const result = new Map<string, MeshServer>();
  for (const s of saved) {
    if (!s || typeof s.uri !== 'string' || isOfficial(s.uri)) continue;
    const key = normalized(s.uri) || s.uri;
    const uri = active.get(key);
    const pubkey = typeof s.serverPubkeyHex === 'string' && isValidServerPubkeyHex(s.serverPubkeyHex)
      ? s.serverPubkeyHex : undefined;
    result.set(key, {
      id: typeof s.id === 'string' && s.id !== 'official' ? s.id : 'saved-' + result.size, name: typeof s.name === 'string' ? s.name : '',
      uri: uri ?? s.uri, enabled: !!uri,
      allowRelay: uri ? hasRelayRule(rules, key, uri) : s.allowRelay === true,
      ...(pubkey ? { serverPubkeyHex: pubkey } : {}),
    });
  }
  for (const [key, uri] of active) {
    if (!result.has(key)) result.set(key, {
      id: 'server-' + result.size, name: '', uri, enabled: true,
      allowRelay: hasRelayRule(rules, key, uri),
    });
  }
  return [...result.values()];
}

function OfficialBadge() {
  return <BadgeCheck role="img" aria-label={tr('join.officialBadge')}
    className="h-4 w-4 shrink-0 text-vd-primary" />;
}

function key(uri: string) {
  return isOfficial(uri) ? seed : normalized(uri);
}

function stripDefaultWebPort(k: string) {
  return k.replace(/^(ws|http):\/\/([^/]+):80$/, '$1://$2')
    .replace(/^(wss|https):\/\/([^/]+):443$/, '$1://$2');
}

function serverRtt(diag: HostDiagnosticsSnapshot | null, uri: string, single: boolean) {
  if (!diag?.easytier_running || diag.easytier_connected === false) return undefined;
  const samples = diag.easytier_server_rtt_us ?? {};
  const k = key(uri);
  const us = samples[k] ?? samples[stripDefaultWebPort(k)] ?? (single && diag.easytier_connected && Object.keys(samples).length === 0
    ? diag.easytier_bootstrap_rtt_us : undefined);
  if (us == null || !Number.isFinite(us) || us <= 0) return undefined;
  return us < 50 ? '<0.1' : (us / 1000).toFixed(1);
}

function Status({uri,enabled}: {uri: string; enabled: boolean}) {
  const diag = useWorkbenchStore(s => s.hostDiagnostics);
  const peers = useWorkbenchStore(s => String(s.hostConfig.easytier_peers ?? ''));
  const active = validateEasyTierUrisLocal(peers).valid_uris;
  const rtt = enabled && serverRtt(diag,uri,active.length === 1 && key(active[0]) === key(uri));
  const text = !enabled ? tr('join.off') : !diag?.easytier_running ? tr('join.inactive') :
    rtt ? tr('join.latency', rtt) : '—';
  return (
    <span
      className={
        rtt
          ? 'inline-flex items-center rounded-full border border-vd-secondary/30 bg-vd-secondary/10 px-2 py-0.5 text-[11px] font-medium tabular-nums text-vd-secondary'
          : 'inline-flex items-center rounded-full border border-vd-border bg-vd-high px-2 py-0.5 text-[11px] font-medium text-vd-muted'
      }
    >
      {text}
    </span>
  );
}

// EasyTier peers include controllers and infrastructure. A peer name is
// self-reported and must never be used to match or authorize a paired host.
export function MeshPeerSummary({peers}: {peers: EasyTierMeshPeerInfo[]}) {
  const [open, setOpen] = useState(false);
  return <div className="min-w-0 text-xs">
    <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}
      className="inline-flex items-center gap-1 font-medium text-vd-secondary">
      {tr('diagnostics.remoteNodes', peers.length)}
      <ChevronDown aria-hidden className={open ? 'h-3.5 w-3.5 rotate-180' : 'h-3.5 w-3.5'} />
    </button>
    {open && <ul tabIndex={0} aria-label={tr('diagnostics.remoteNodes', peers.length)}
      className="vd-scroll mt-1 max-h-44 space-y-1 overflow-auto">
      {peers.map(peer => <li key={peer.peer_id} className="flex flex-wrap items-center gap-x-2">
        {peer.hostname && <bdi className="max-w-56 truncate text-vd-fg">{peer.hostname}</bdi>}
        <span className="font-mono text-vd-muted">{peer.virtual_ipv4}</span>
      </li>)}
    </ul>}
  </div>;
}

export function MeshServerSummary({peers}: {peers: string}) {
  const diag = useWorkbenchStore(s => s.hostDiagnostics);
  const servers = [...new Set(validateEasyTierUrisLocal(peers).valid_uris.map(key).filter(Boolean))];
  return <div className="flex flex-col gap-1 text-xs text-vd-muted">
    {servers.map(uri => {
      const rtt = serverRtt(diag, uri, servers.length === 1);
      return <div key={uri} className="flex flex-wrap items-center gap-x-1.5">
        {uri === seed && <OfficialBadge />}
        <span className="break-all font-mono">{uri}</span>
        <span className="shrink-0 tabular-nums">{rtt ? tr('diagnostics.serverRtt', rtt) : '—'}</span>
      </div>;
    })}
  </div>;
}

type Props = {
  servers: MeshServer[];
  official: boolean;
  toggleOfficial: (on: boolean) => void;
  change: (servers: MeshServer[]) => void;
  edit: (row: MeshServer) => void;
  onExportBundle?: () => void;
  onImportBundle?: () => void;
};
export function MeshServers({servers, official, toggleOfficial, change, edit, onExportBundle, onImportBundle}: Props) {
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-xs text-vd-muted">{tr('join.servers')}</span>
        <div className="flex items-center gap-1.5">
          {onImportBundle && (
            <Button variant="outline" size="xs" onClick={onImportBundle}>
              <Download className="h-3.5 w-3.5"/>{tr('join.importBundle')}
            </Button>
          )}
          {onExportBundle && (
            <Button variant="outline" size="xs" onClick={onExportBundle}>
              <Upload className="h-3.5 w-3.5"/>{tr('join.exportBundle')}
            </Button>
          )}
          <Button variant="outline" size="xs" onClick={() => edit({
            id: 'new-' + Date.now(), name: '', uri: '', enabled: true, allowRelay: false,
          })}><Plus className="h-3.5 w-3.5"/>{tr('join.add')}</Button>
        </div>
      </div>
      {[{id:'official',uri:seed,enabled:official,name:tr('join.officialDirect'),allowRelay:false} as MeshServer, ...servers].map(row => {
        const builtIn = row.id === 'official';
        return <div key={row.id} className="flex items-center gap-3 rounded-[6px] border border-vd-border bg-vd-container p-2.5">
          <div className="min-w-0 flex-1 text-xs">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
              {builtIn && <OfficialBadge />}
              {!builtIn && row.serverPubkeyHex && (
                <KeyRound role="img" aria-label={tr('join.keyPinned')}
                  className="h-3.5 w-3.5 shrink-0 text-vd-secondary" />
              )}
              <span className="break-all font-medium text-vd-fg">{row.name || row.uri}</span>
              <Status uri={row.uri} enabled={row.enabled}/>
            </div>
            {row.name && <div className="mt-1 break-all font-mono text-vd-muted">{row.uri}</div>}
          </div>
          {!builtIn && <Button variant="outline" size="xs" aria-label={tr('join.editNamed',row.name || row.uri)}
            onClick={() => edit({...row})}><Pencil className="h-3.5 w-3.5"/>{tr('join.edit')}</Button>}
          <Switch ariaLabel={builtIn ? tr('join.officialToggle') : tr('join.toggleNamed', row.name || row.uri)}
            checked={row.enabled} onCheckedChange={on => builtIn ? toggleOfficial(on) :
              change(servers.map(s => s.id === row.id ? {...s,enabled:on} : s))}/>
        </div>;
      })}
    </div>
  );
}

export function MeshServerEditor({initial, servers, done}: {
  initial: MeshServer; servers: MeshServer[]; done: (next?: MeshServer[]) => void;
}) {
  const [row, set] = useState(initial);
  const errorId = useId();
  const pubkeyErrorId = useId();
  const [touched, setTouched] = useState(false);
  const editing = servers.some(s => s.id === initial.id);
  const uri = normalized(row.uri);
  const error = isOfficial(row.uri) ? tr('join.officialDuplicate') :
    !uri ? tr('join.invalid') : servers.some(s => s.id !== row.id && normalized(s.uri) === uri) ? tr('join.duplicate') : '';
  const showError = !!error && (touched || !!row.uri.trim());
  const pubkeyTrimmed = (row.serverPubkeyHex ?? '').trim();
  const pubkeyError = pubkeyTrimmed !== '' && !isValidServerPubkeyHex(pubkeyTrimmed)
    ? tr('join.serverPubkeyInvalid') : '';
  const accept = () => {
    if (error || pubkeyError) return;
    const { serverPubkeyHex: _, ...base } = row;
    const updated: MeshServer = {
      ...base,
      uri,
      name: row.name.trim(),
      ...(pubkeyTrimmed ? { serverPubkeyHex: pubkeyTrimmed } : {}),
    };
    done(editing ? servers.map(v => v.id === row.id ? updated : v) : [...servers,updated]);
  };
  return <ModalDialog open title={tr(editing ? 'join.editServer' : 'join.add')} onClose={() => done()}
    footer={<>
      {editing && <Button variant="outlineDanger" size="sm" className="mr-auto" onClick={() =>
        done(servers.filter(s => s.id !== initial.id))}><Trash2 className="h-3.5 w-3.5"/>{tr('join.remove')}</Button>}
      <Button variant="outline" size="sm" onClick={() => done()}>{tr('stream.cancel')}</Button>
      <Button variant="primary" size="sm" disabled={!!error || !!pubkeyError} onClick={accept}>{tr('network.save')}</Button>
    </>}>
    <label className="flex flex-col gap-1 text-xs text-vd-muted">{tr('join.nickname')}
      <Input value={row.name} maxLength={64} onChange={e => set({...row,name:e.target.value})}/></label>
    <label className="flex flex-col gap-1 text-xs text-vd-muted">{tr('mesh.servers')}
      <Input required aria-invalid={showError} aria-describedby={showError ? errorId : undefined}
        onBlur={() => setTouched(true)}
        autoComplete="off" spellCheck={false} value={row.uri} placeholder="udp://node.example.com:11010"
        onChange={e => set({...row,uri:e.target.value,allowRelay:normalized(e.target.value)===normalized(initial.uri) && row.allowRelay})}/></label>
    {showError && <span id={errorId} role="alert" className="text-xs text-vd-error">{error}</span>}
    <label className="flex flex-col gap-1 text-xs text-vd-muted">{tr('join.serverPubkey')}
      <Input aria-invalid={!!pubkeyError} aria-describedby={pubkeyError ? pubkeyErrorId : undefined}
        autoComplete="off" spellCheck={false} maxLength={64}
        value={row.serverPubkeyHex ?? ''} placeholder={tr('join.serverPubkeyHint')}
        className="font-mono text-xs"
        onChange={e => set({...row, serverPubkeyHex: e.target.value})}/></label>
    {pubkeyError && <span id={pubkeyErrorId} role="alert" className="text-xs text-vd-error">{pubkeyError}</span>}
    {!error && <div className="flex items-center justify-between gap-3 text-xs">
      <span id={`${errorId}-relay-label`}>{tr('join.relay')}</span>
      <span id={`${errorId}-relay-hint`} className="sr-only">{tr('join.allowRelay')}</span>
      <Switch
        aria-labelledby={`${errorId}-relay-label`}
        aria-describedby={`${errorId}-relay-hint`}
        checked={row.allowRelay}
        onCheckedChange={allowRelay=>set({...row,allowRelay})}
      />
    </div>}
  </ModalDialog>;
}
