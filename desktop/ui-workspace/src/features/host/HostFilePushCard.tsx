import { tr } from '@/i18n';
import { useEffect, useState } from 'react';
import { CloudUpload, FolderPlus, Upload } from 'lucide-react';
import { Button } from '@/components/ui/Primitives';
import { invokeDesktopCommand, type PickedFileEntry } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

export const HOST_DROP_STATUS_EVENT = 'vvremote:host-push-status';

export interface HostPushStatusDetail {
  text: string;
  isError: boolean;
}

export async function dispatchHostFilesToController(paths: string[]): Promise<HostPushStatusDetail> {
  const cleaned = paths.map((p) => p.trim()).filter(Boolean);
  if (cleaned.length === 0) {
    return { text: tr('push.nothing'), isError: true };
  }
  const res = await invokeDesktopCommand<{
    ok: boolean;
    offer_id?: number;
    error?: string;
    message?: string;
  }>('host_push_files_to_controller', { paths: cleaned }).catch((err): {
    ok: boolean;
    offer_id?: number;
    error?: string;
    message?: string;
  } => ({
    ok: false,
    message: String(err),
  }));
  const firstLeaf = cleaned[0].split(/[\\/]/).filter(Boolean).pop() ?? cleaned[0];
  const summary = cleaned.length > 1 ? tr('transfer.items', firstLeaf, cleaned.length) : firstLeaf;
  const detail: HostPushStatusDetail = res.ok
    ? { text: tr('push.sent', summary), isError: false }
    : { text: res.error ?? res.message ?? tr('push.failure'), isError: true };
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent<HostPushStatusDetail>(HOST_DROP_STATUS_EVENT, { detail }));
  }
  return detail;
}

export function HostFilePushCard() {
  const hostStatus = useWorkbenchStore((s) => s.hostStatus);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<HostPushStatusDetail | null>(null);

  useEffect(() => {
    const onStatus = (ev: Event) => {
      const custom = ev as CustomEvent<HostPushStatusDetail>;
      if (custom.detail) setNotice(custom.detail);
    };
    window.addEventListener(HOST_DROP_STATUS_EVENT, onStatus);
    return () => window.removeEventListener(HOST_DROP_STATUS_EVENT, onStatus);
  }, []);

  if (!hostStatus?.client_connected) return null;

  const clientName = hostStatus.active_client_name ?? tr('push.current');

  const handlePickFiles = async () => {
    setBusy(true);
    try {
      const entries = await invokeDesktopCommand<PickedFileEntry[]>('pick_transfer_files');
      if (entries.length > 0) {
        const res = await dispatchHostFilesToController(entries.map((e) => e.path));
        setNotice(res);
      }
    } finally {
      setBusy(false);
    }
  };

  const handlePickFolder = async () => {
    setBusy(true);
    try {
      const folder = await invokeDesktopCommand<PickedFileEntry | null>('pick_transfer_folder');
      if (folder?.path) {
        const res = await dispatchHostFilesToController([folder.path]);
        setNotice(res);
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      onDragOver={(e) => e.preventDefault()}
      onDrop={(e) => {
        e.preventDefault();
        const paths = Array.from(e.dataTransfer?.files ?? [])
          .map((f) => (f as File & { path?: string }).path ?? '')
          .filter(Boolean);
        if (paths.length > 0) void dispatchHostFilesToController(paths);
      }}
      className="rounded-[6px] border border-dashed border-vd-outline bg-vd-lowest px-4 py-3 flex flex-wrap items-center justify-between gap-3"
    >
      <div className="flex items-center gap-2.5 min-w-0">
        <CloudUpload className="h-4 w-4 text-vd-primary shrink-0" />
        <div className="min-w-0">
          <span className="block text-xs font-medium text-vd-fg">{tr('push.sendTo')} {clientName}
          </span>
          <span className={`block truncate text-xs ${notice ? (notice.isError ? 'text-vd-error' : 'text-vd-secondary') : 'text-vd-muted'}`}>
            {notice ? notice.text : tr('push.hint')}
          </span>
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Button variant="secondary" size="xs" disabled={busy} onClick={() => void handlePickFolder()}>
          <FolderPlus className="h-3.5 w-3.5" />{tr('transfer.sendFolder')}</Button>
        <Button variant="primary" size="xs" disabled={busy} onClick={() => void handlePickFiles()}>
          <Upload className="h-3.5 w-3.5" />{tr('push.send')}</Button>
      </div>
    </div>
  );
}
