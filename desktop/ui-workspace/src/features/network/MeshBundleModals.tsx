import { useEffect, useId, useMemo, useState } from 'react';
import { Check, Copy, RefreshCw } from 'lucide-react';
import { Button, Input, ModalDialog } from '@/components/ui/Primitives';
import { tr } from '@/i18n';
import { DEFAULT_EASYTIER_BOOTSTRAP_PEER } from '@/generated/vspConstants';
import { buildPairingQrCells } from '@/lib/qrMatrixSvg';
import {
  decodeRelayBundle,
  encodeRelayBundle,
  generateSharePassphrase,
  isValidServerPubkeyHex,
  type RelayBundlePayload,
} from '@/lib/relayBundle';
import { isOfficial, normalized, type MeshServer } from './MeshServers';

export function mergeBundleServers(current: MeshServer[], payload: RelayBundlePayload): MeshServer[] {
  const byKey = new Map<string, MeshServer>();
  for (const s of current) byKey.set(normalized(s.uri) || s.uri, s);
  for (const entry of payload.servers ?? []) {
    const norm = normalized(entry.uri);
    if (!norm || isOfficial(norm)) continue;
    const pin = entry.server_pubkey_hex && isValidServerPubkeyHex(entry.server_pubkey_hex)
      ? entry.server_pubkey_hex : undefined;
    const existing = byKey.get(norm);
    byKey.set(norm, existing
      ? { ...existing, name: existing.name || entry.name?.trim() || '', enabled: true, ...(pin ? { serverPubkeyHex: pin } : {}) }
      : { id: 'bundle-' + byKey.size, name: entry.name?.trim() || '', uri: norm, enabled: true, allowRelay: false, ...(pin ? { serverPubkeyHex: pin } : {}) });
  }
  for (const peer of payload.peers ?? []) {
    const norm = normalized(peer);
    if (!norm || isOfficial(norm) || byKey.has(norm)) continue;
    byKey.set(norm, { id: 'bundle-' + byKey.size, name: '', uri: norm, enabled: true, allowRelay: false });
  }
  return [...byKey.values()];
}

export function ExportRelayBundleModal({
  open,
  onClose,
  meshName,
  meshSecret,
  servers,
  officialEnabled,
}: {
  open: boolean;
  onClose: () => void;
  meshName: string;
  meshSecret: string;
  servers: MeshServer[];
  officialEnabled: boolean;
}) {
  const [passphrase, setPassphrase] = useState(() => generateSharePassphrase());
  const [bundleUri, setBundleUri] = useState('');
  const [encrypting, setEncrypting] = useState(false);
  const [copiedBundle, setCopiedBundle] = useState(false);
  const [copiedPass, setCopiedPass] = useState(false);

  const payload = useMemo<RelayBundlePayload>(() => {
    const activePeers = [
      ...(officialEnabled ? [DEFAULT_EASYTIER_BOOTSTRAP_PEER] : []),
      ...servers.filter(s => s.enabled).map(s => s.uri.trim()).filter(Boolean),
    ];
    const bundleServers = servers
      .map(s => ({
        ...(s.name.trim() ? { name: s.name.trim() } : {}),
        uri: s.uri.trim(),
        ...(s.serverPubkeyHex ? { server_pubkey_hex: s.serverPubkeyHex } : {}),
      }))
      .filter(s => s.uri.length > 0);
    return {
      v: 1,
      room: meshName.trim(),
      ...(meshSecret.trim() ? { secret: meshSecret.trim() } : {}),
      peers: activePeers,
      ...(bundleServers.length > 0 ? { servers: bundleServers } : {}),
    };
  }, [meshName, meshSecret, servers, officialEnabled]);

  const trimmedPassphrase = passphrase.trim();
  useEffect(() => {
    if (!open || !trimmedPassphrase) {
      setBundleUri('');
      setEncrypting(false);
      return;
    }
    let cancelled = false;
    setEncrypting(true);
    void encodeRelayBundle(payload, trimmedPassphrase)
      .then((uri) => { if (!cancelled) setBundleUri(uri); })
      .catch(() => { if (!cancelled) setBundleUri(''); })
      .finally(() => { if (!cancelled) setEncrypting(false); });
    return () => { cancelled = true; };
  }, [open, payload, trimmedPassphrase]);

  const qrMatrix = useMemo(() => {
    if (!bundleUri) return null;
    const matrix = buildPairingQrCells(bundleUri);
    if (!matrix) return null;
    const path = matrix.cells.map((row, y) =>
      row.map((filled, x) => filled ? `M${x} ${y}h1v1h-1z` : '').join('')).join('');
    return { size: matrix.size, path };
  }, [bundleUri]);

  if (!open) return null;

  return (
    <ModalDialog
      open
      title={tr('join.exportBundleTitle')}
      onClose={onClose}
      footer={<Button variant="outline" size="sm" onClick={onClose}>{tr('stream.cancel')}</Button>}
    >
      <p className="text-xs text-vd-muted">{tr('join.exportBundleHint')}</p>
      <div className="flex flex-col gap-1.5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-xs text-vd-muted">{tr('host.sharePassphrase')}</span>
          <div className="flex items-center gap-1">
            <Button
              variant="outline"
              size="xs"
              aria-label={tr('host.regeneratePassphrase')}
              onClick={() => setPassphrase(generateSharePassphrase())}
            >
              <RefreshCw className="h-3 w-3" />
            </Button>
            <Button
              variant="outline"
              size="xs"
              disabled={!trimmedPassphrase}
              onClick={async () => {
                await navigator.clipboard.writeText(trimmedPassphrase);
                setCopiedPass(true);
                window.setTimeout(() => setCopiedPass(false), 1800);
              }}
            >
              {copiedPass ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
              {copiedPass ? tr('host.copied') : tr('host.copyPassphrase')}
            </Button>
          </div>
        </div>
        <Input
          value={passphrase}
          autoComplete="off"
          spellCheck={false}
          onChange={(e) => setPassphrase(e.target.value)}
          className="font-mono text-xs"
        />
      </div>
      {qrMatrix && (
        <div className="mx-auto w-52 aspect-square rounded-[6px] border border-vd-border bg-white p-1">
          <svg
            shapeRendering="crispEdges"
            viewBox={`-4 -4 ${qrMatrix.size + 8} ${qrMatrix.size + 8}`}
            className="h-full w-full"
            role="img"
            aria-label={tr('host.qrCode')}
          >
            <path d={qrMatrix.path} fill="#111319" />
          </svg>
        </div>
      )}
      {!encrypting && trimmedPassphrase && !qrMatrix && (
        <p role="alert" className="text-xs text-vd-muted">{tr('host.copyInstead')}</p>
      )}
      <Button
        variant="secondary"
        size="sm"
        disabled={!bundleUri || encrypting}
        onClick={async () => {
          await navigator.clipboard.writeText(bundleUri);
          setCopiedBundle(true);
          window.setTimeout(() => setCopiedBundle(false), 1800);
        }}
      >
        {copiedBundle ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
        {copiedBundle ? tr('host.copied') : tr('join.copyBundle')}
      </Button>
    </ModalDialog>
  );
}

export function ImportRelayBundleModal({
  open,
  onClose,
  onImport,
}: {
  open: boolean;
  onClose: () => void;
  onImport: (payload: RelayBundlePayload) => void;
}) {
  const id = useId();
  const [bundleInput, setBundleInput] = useState('');
  const [passphrase, setPassphrase] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  if (!open) return null;

  const handleImport = async () => {
    setError(null);
    if (!bundleInput.trim() || !passphrase.trim()) {
      setError(tr('join.bundleImportFailed'));
      return;
    }
    setBusy(true);
    try {
      const payload = await decodeRelayBundle(bundleInput.trim(), passphrase.trim());
      onImport(payload);
      onClose();
    } catch {
      setError(tr('join.bundleImportFailed'));
    } finally {
      setBusy(false);
    }
  };

  return (
    <ModalDialog
      open
      title={tr('join.importBundleTitle')}
      onClose={onClose}
      footer={
        <>
          <Button variant="outline" size="sm" onClick={onClose}>{tr('stream.cancel')}</Button>
          <Button
            variant="primary"
            size="sm"
            disabled={busy || !bundleInput.trim() || !passphrase.trim()}
            onClick={() => void handleImport()}
          >
            {tr('join.importBundle')}
          </Button>
        </>
      }
    >
      <p className="text-xs text-vd-muted">{tr('join.importBundleHint')}</p>
      <label className="flex flex-col gap-1 text-xs text-vd-muted">
        <span>{tr('join.bundleUri')}</span>
        <Input
          autoComplete="off"
          spellCheck={false}
          value={bundleInput}
          onChange={(e) => { setBundleInput(e.target.value); setError(null); }}
          placeholder="vsp-relay://enc1/..."
          className="font-mono text-xs"
        />
      </label>
      <label className="flex flex-col gap-1 text-xs text-vd-muted">
        <span>{tr('connection.bundlePassphrase')}</span>
        <Input
          type="password"
          autoComplete="off"
          spellCheck={false}
          value={passphrase}
          onChange={(e) => { setPassphrase(e.target.value); setError(null); }}
          placeholder={tr('connection.bundlePassphraseHint')}
          className="font-mono text-xs"
        />
      </label>
      {error && <p id={`${id}-err`} role="alert" className="text-xs text-vd-error">{error}</p>}
    </ModalDialog>
  );
}
