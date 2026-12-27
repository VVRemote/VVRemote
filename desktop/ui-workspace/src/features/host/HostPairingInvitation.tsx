import { useEffect, useMemo, useState } from 'react';
import { Check, Copy } from 'lucide-react';
import { Badge, Button } from '@/components/ui/Primitives';
import { tr } from '@/i18n';
import { type MeshInvite, withMesh, withOverlayHost } from '@/lib/meshInvitation';
import { buildPairingQrCells } from '@/lib/qrMatrixSvg';
import type { ArmedPairingTicket } from '@/lib/tauriBridge';

function secondsLeft(deadline: number) {
  return Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
}

export function HostPairingInvitation({ ticket, mesh, overlayHost = null, active }: {
  ticket: ArmedPairingTicket;
  mesh: MeshInvite | null;
  overlayHost?: string | null;
  active: boolean;
}) {
  const deadline = useMemo(() => ticket.expiresAt ?? Date.now() + ticket.ttl_seconds * 1000, [ticket]);
  const [remainingTtl, setRemainingTtl] = useState(() => secondsLeft(deadline));
  const [keyCopy, setKeyCopy] = useState<'copied' | 'failed' | null>(null);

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

  const baseInvitation = overlayHost && !mesh
    ? withOverlayHost(ticket.enrollment_uri, overlayHost)
    : withMesh(ticket.enrollment_uri, mesh);
  const invitation = remainingTtl > 0 ? baseInvitation : '';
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
        <div>
          {remainingTtl > 0 && !qrMatrix && <p role="alert" className="mb-2 text-xs text-vd-muted">{tr('host.copyInstead')}</p>}
          <Button
            variant="secondary"
            size="sm"
            disabled={!invitation}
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
