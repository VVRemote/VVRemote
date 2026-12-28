import { Badge, Button } from '@/components/ui/Primitives';
import { ErrorBanner } from '@/components/ui/ErrorBanner';
import { memo } from 'react';
import { tr, useI18n } from '@/i18n';
import { hasTauriInternals, type FleetDeviceCard } from '@/lib/tauriBridge';
import { formatBytesLabel } from './RemoteFilePicker';
import { cancelUpload, useUploadItems, type UploadItem } from './uploadTasks';

function detail(item: UploadItem) {
  if (item.id === 'example') return tr('transfer.exampleStatus');
  switch (item.phase) {
    case 'queued': return tr('transfer.queued', item.sizeLabel);
    case 'cancelled': return tr('transfer.cancelled');
    case 'cancelling': return tr('transfer.cancelling');
    case 'failed': return tr('transfer.failed', item.sizeLabel);
    case 'completed': return tr('transfer.sent', item.sizeLabel,
      item.throughput ? ' (' + item.throughput.toFixed(1) + ' MB/s)' : '');
    case 'sending': return tr('transfer.sending', item.sizeLabel);
  }
}

const UploadRow = memo(function UploadRow({ item }: { item: UploadItem }) {
  useI18n();
  const { id, name, phase, sent, total } = item;
  const pending = phase === 'queued' || phase === 'sending' || phase === 'cancelling';
  const percent = total && sent !== undefined ? Math.floor(sent / total * 100) : undefined;
  const bytes = total && sent !== undefined
    ? tr('transfer.byteProgress', formatBytesLabel(sent), formatBytesLabel(total), percent) : undefined;
  return (
    <div className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex flex-col gap-1.5">
      <div className="flex items-center justify-between gap-2">
        <div role={phase === 'failed' ? 'alert' : 'status'} className="min-w-0">
          <span className="block truncate text-sm font-semibold text-vd-fg">{name}</span>
          {item.error ? <ErrorBanner compact announce={false} error={item.error} className="mt-0.5" /> : (
            <span className="font-mono text-xs text-vd-muted tabular-nums">{detail(item)}</span>
          )}
          {phase === 'failed' && <span className="block text-xs font-medium text-vd-error">{tr('transfer.failure')}</span>}
        </div>
        {phase === 'completed' && (
          <span className="shrink-0 text-xs font-medium text-vd-secondary">{tr('transfer.completed')}</span>
        )}
        {pending && (
          <Button variant="outline" size="xs" disabled={phase === 'cancelling'}
            aria-label={tr('transfer.cancelUpload', name)} onClick={() => void cancelUpload(id)}>
            {tr('files.cancel')}
          </Button>
        )}
      </div>
      {pending && item.cancelFailed && <p role="alert" className="text-xs text-vd-error">{tr('transfer.cancelFailed')}</p>}
      {pending && bytes && <span className="text-xs text-vd-muted tabular-nums">{bytes}</span>}
      {pending && (
        <div role="progressbar" aria-label={tr('transfer.progressFor', name)}
          aria-valuenow={percent} aria-valuetext={bytes}
          className="h-1.5 w-full overflow-hidden rounded-full bg-vd-highest">
          {percent === undefined
            ? <div className="h-full w-full motion-safe:animate-pulse rounded-full bg-vd-primary" />
            : <div className="h-full rounded-full bg-vd-primary" style={{ width: percent + '%' }} />}
        </div>
      )}
    </div>
  );
});

export function UploadList({ device }: { device: FleetDeviceCard }) {
  const items = useUploadItems(device);
  const demo = !hasTauriInternals();
  const rate = items.find(item => item.throughput !== undefined)?.throughput;
  const count = items.length + (demo ? 1 : 0);
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center justify-between">
        <span className="text-xs font-medium text-vd-muted">{tr('transfer.transfers', count)}</span>
        {(rate !== undefined || demo) && (
          <Badge tone="sky" className="font-mono">{rate?.toFixed(1) ?? '112'} MB/s</Badge>
        )}
      </div>
      {!count && (
        <div className="rounded-[6px] border border-vd-border/60 bg-vd-lowest p-4 text-center text-xs text-vd-muted">
          {tr('transfer.emptyList')}
        </div>
      )}
      {items.map(item => <UploadRow key={item.id} item={item} />)}
      {demo && <UploadRow item={{ id: 'example', name: tr('transfer.exampleFile'),
        sizeLabel: '128 MB', phase: 'completed' }} />}
    </div>
  );
}
