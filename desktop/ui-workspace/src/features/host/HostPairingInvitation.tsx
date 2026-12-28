import { useEffect, useMemo, useState } from 'react';
import { Check, Copy, RefreshCw } from 'lucide-react';
import { Badge, Button, Input, Switch } from '@/components/ui/Primitives';
import { tr } from '@/i18n';
import { buildEncryptedMeshInvite, type MeshInvite } from '@/lib/meshInvitation';
import { buildPairingQrCells } from '@/lib/qrMatrixSvg';
import type { ArmedPairingTicket } from '@/lib/tauriBridge';

function secondsLeft(deadline: number) {
  return Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
}

export function HostMeshShareControls({
  shareMesh,
  onToggleShareMesh,
  sharePassphrase,
  onChangePassphrase,
}: {
  shareMesh: boolean;
  onToggleShareMesh: (checked: boolean) => void;
  sharePassphrase: string;
  onChangePassphrase: (value: string) => void;
}) {
  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs text-vd-fg">{tr('host.includeRoom')}</span>
        <Switch checked={shareMesh} ariaLabel={tr('host.includeRoom')} onCheckedChange={onToggleShareMesh}
          aria-describedby={shareMesh ? 'share-room-warning' : undefined} />
      </div>
      {shareMesh && (
        <>
          <label className="flex flex-col gap-1 text-xs text-vd-muted">
            <span>{tr('host.sharePassphrase')}</span>
            <Input value={sharePassphrase} maxLength={128} autoComplete="off" spellCheck={false}
              onChange={(e) => onChangePassphrase(e.target.value)}
              placeholder={tr('host.passphrasePlaceholder')} className="font-mono text-xs" />
          </label>
          <p role="alert" id="share-room-warning" className="text-xs text-vd-muted">{tr('host.shareRoomWarning')}</p>
        </>
      )}
    </div>
  );
}

export function HostPairingInvitation({ ticket, mesh, passphrase = '', onRegeneratePassphrase, active }: {
  ticket: ArmedPairingTicket;
  mesh: MeshInvite | null;
  passphrase?: string;
  onRegeneratePassphrase?: () => void;
  active: boolean;
}) {
  const deadline = useMemo(() => ticket.expiresAt ?? Date.now() + ticket.ttl_seconds * 1000, [ticket]);
  const [remainingTtl, setRemainingTtl] = useState(() => secondsLeft(deadline));
  const [keyCopy, setKeyCopy] = useState<'copied' | 'failed' | null>(null);
  const [passCopy, setPassCopy] = useState<'copied' | 'failed' | null>(null);
  const [encryptedUri, setEncryptedUri] = useState('');
  const [encrypting, setEncrypting] = useState(false);

  useEffect(() => {
    const initial = secondsLeft(deadline);
    setRemainingTtl(initial);
    if (!active || !initial) return;
    const timer = window.setInterval(() => {
      const remaining = secondsLeft(deadline);
      setRemainingTtl(remaining);
      if (!remaining) window.clearInterval(timer);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [deadline, active]);

  const trimmedPassphrase = passphrase.trim();
  useEffect(() => {
    if (!mesh || remainingTtl <= 0 || !trimmedPassphrase) {
      setEncryptedUri('');
      setEncrypting(false);
      return;
    }
    let cancelled = false;
    setEncrypting(true);
    void buildEncryptedMeshInvite(ticket.enrollment_uri, mesh, trimmedPassphrase)
      .then((uri) => { if (!cancelled) setEncryptedUri(uri); })
      .catch(() => { if (!cancelled) setEncryptedUri(''); })
      .finally(() => { if (!cancelled) setEncrypting(false); });
    return () => { cancelled = true; };
  }, [ticket.enrollment_uri, mesh, trimmedPassphrase, remainingTtl > 0]);

  const invitation = remainingTtl > 0 ? (mesh ? encryptedUri : ticket.enrollment_uri) : '';
  const qrMatrix = useMemo(() => {
    const matrix = buildPairingQrCells(invitation);
    if (!matrix) return null;
    const path = matrix.cells.map((row, y) =>
      row.map((filled, x) => filled ? 'M' + x + ' ' + y + 'h1v1h-1z' : '').join('')).join('');
    return { size: matrix.size, path };
  }, [invitation]);
  useEffect(() => { setKeyCopy(null); }, [invitation]);
  useEffect(() => {
    if (keyCopy !== 'copied') return;
    const timer = window.setTimeout(() => setKeyCopy(null), 1800);
    return () => window.clearTimeout(timer);
  }, [keyCopy]);
  useEffect(() => {
    if (passCopy !== 'copied') return;
    const timer = window.setTimeout(() => setPassCopy(null), 1800);
    return () => window.clearTimeout(timer);
  }, [passCopy]);

  return (
    <div className="rounded-[6px] border border-vd-border bg-vd-lowest p-3.5 flex flex-wrap items-center gap-4">
      {qrMatrix && (
        <div
          className={`${mesh ? 'w-60' : 'w-40'} aspect-square max-w-full shrink-0 rounded-[6px] border border-vd-border bg-white p-1`}
        >
          <svg
            shapeRendering="crispEdges"
            viewBox={`-4 -4 ${qrMatrix.size + 8} ${qrMatrix.size + 8}`}
            className="h-full w-full"
            role="img" aria-label={tr('host.qrCode')}
          >
            <path d={qrMatrix.path} fill="#111319" />
          </svg>
        </div>
      )}
      <div className="flex flex-col gap-2.5 min-w-0 flex-[1_1_10rem]">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-xs font-medium text-vd-fg">{tr('host.scanOrCopy')}</span>
          <Badge tone={remainingTtl > 0 ? 'emerald' : 'amber'} className="font-mono">
            {remainingTtl > 0 && <span role="timer">{tr('host.remaining', remainingTtl)}</span>}
            <span role="status" className="empty:sr-only">{remainingTtl === 0 && tr('host.expired')}</span>
          </Badge>
        </div>
        {mesh && (
          <div className="rounded-[6px] border border-vd-border bg-vd-container p-2.5 flex flex-col gap-1.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-[0.6875rem] font-medium text-vd-muted">{tr('host.sharePassphrase')}</span>
              <div className="flex items-center gap-1">
                {onRegeneratePassphrase && (
                  <Button variant="outline" size="xs" onClick={onRegeneratePassphrase} aria-label={tr('host.regeneratePassphrase')}>
                    <RefreshCw className="h-3 w-3" />
                  </Button>
                )}
                <Button
                  variant="outline"
                  size="xs"
                  disabled={!trimmedPassphrase}
                  onClick={async () => {
                    try {
                      await navigator.clipboard.writeText(trimmedPassphrase);
                      setPassCopy('copied');
                    } catch {
                      setPassCopy('failed');
                    }
                  }}
                >
                  {passCopy === 'copied' ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
                  {passCopy === 'copied' ? tr('host.copied') : tr('host.copyPassphrase')}
                </Button>
              </div>
            </div>
            <code className="font-mono text-xs font-semibold tracking-wider text-vd-fg select-all">
              {trimmedPassphrase || '—'}
            </code>
          </div>
        )}
        <div>
          {mesh && remainingTtl > 0 && !trimmedPassphrase && (
            <p role="alert" className="mb-2 text-xs text-vd-error">{tr('host.passphraseRequired')}</p>
          )}
          {mesh && remainingTtl > 0 && encrypting && (
            <p role="status" className="mb-2 text-xs text-vd-muted">{tr('host.encryptingInvite')}</p>
          )}
          {remainingTtl > 0 && !encrypting && (!mesh || trimmedPassphrase) && !qrMatrix && (
            <p role="alert" className="mb-2 text-xs text-vd-muted">{tr('host.copyInstead')}</p>
          )}
          <Button
            variant="secondary"
            size="sm"
            disabled={!invitation || encrypting}
            aria-live="polite"
            onClick={async () => {
              if (!secondsLeft(deadline)) {
                setRemainingTtl(0);
                return;
              }
              try {
                await navigator.clipboard.writeText(invitation);
                setKeyCopy('copied');
              } catch {
                setKeyCopy('failed');
              }
            }}
          >
            {keyCopy === 'copied' ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
            {keyCopy === 'copied' ? tr('host.copied') : tr('host.copyKey')}
          </Button>
          {keyCopy === 'failed' && <p role="alert" className="mt-2 text-xs text-vd-error">{tr('host.copyFailed')}</p>}
        </div>
      </div>
    </div>
  );
}
