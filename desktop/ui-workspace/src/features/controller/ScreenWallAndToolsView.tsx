import { renderUiText, tr, type UiText } from '@/i18n';
import { useEffect, useRef, useState } from 'react';
import { CloudUpload, Download, FolderPlus, Power, Send, Upload } from 'lucide-react';
import { Badge, Button, Card, Input, ModalDialog, Textarea } from '@/components/ui/Primitives';
import { CONTROLLER_NATIVE_DROP_EVENT } from '@/features/host/useDesktopFileDropRouter';
import { hasTauriInternals, invokeDesktopCommand, type PickedFileEntry } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { formatBytesLabel, RemoteFilePicker } from './RemoteFilePicker';
interface TransferQueueItem {
  id: string;
  name: string | UiText;
  detail: UiText;
  progressPct: number;
  done: boolean;
  failed?: boolean;
}

export function DeviceTransferView() {
  const {
    fleet, deviceSubView, streamPreset, wolMacs, saveDeviceWolMac, sendWakeOnLan,
    sendRemoteUtf8Text, pickTransferFiles, queueRemoteFileTransfer, pushRemoteClipboard, pullRemoteClipboard,
  } = useWorkbenchStore();
  const device = fleet.find((d) => d.device_id === deviceSubView.deviceId) ?? fleet.find((d) => !d.is_self_host) ?? null;

  const isLiveTauri = hasTauriInternals();
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const folderInputRef = useRef<HTMLInputElement | null>(null);
  const [clipboardSnippet, setClipboardSnippet] = useState(
    isLiveTauri ? '' : 'https://vvremote.local/join?room=studio-mesh-prod',
  );
  const [syncDirectionNote, setSyncDirectionNote] = useState<UiText>(() =>
    isLiveTauri ? { id: 'transfer.clipboardHint' } : { id: 'transfer.exampleLastSync' },
  );
  const [cursorTextModal, setCursorTextModal] = useState(false);
  const [cursorText, setCursorText] = useState('');
  const [wolMac, setWolMac] = useState(() =>
    device ? (wolMacs[device.device_id] ?? (isLiveTauri ? '' : 'AA:BB:CC:11:22:33')) : '',
  );
  const [wolNotice, setWolNotice] = useState<{ text: string; isError: boolean } | null>(null);
  const [throughputBadge, setThroughputBadge] = useState(isLiveTauri ? '' : '112 MB/s');
  const [queue, setQueue] = useState<TransferQueueItem[]>(() =>
    isLiveTauri
      ? []
      : [
          { id: 'q-2', name: { id: 'transfer.exampleFile' }, detail: { id: 'transfer.exampleStatus' }, progressPct: 100, done: true },
        ],
  );

  useEffect(() => {
    if (!device) return;
    setWolMac(wolMacs[device.device_id] ?? (isLiveTauri ? '' : 'AA:BB:CC:11:22:33'));
  }, [device, wolMacs, isLiveTauri]);

  const enqueueRef = useRef<(label: string, sizeLabel: string, sourcePath?: string) => Promise<void>>(async () => {});
  useEffect(() => {
    const onNativeDrop = (ev: Event) => {
      const paths = (ev as CustomEvent<string[]>).detail ?? [];
      for (const p of paths) {
        const leaf = p.split(/[\\/]/).filter(Boolean).pop() ?? p;
        void enqueueRef.current(leaf, tr('transfer.localItem'), p);
      }
    };
    window.addEventListener(CONTROLLER_NATIVE_DROP_EVENT, onNativeDrop);
    return () => window.removeEventListener(CONTROLLER_NATIVE_DROP_EVENT, onNativeDrop);
  }, []);

  if (!device) return null;

  const enqueueTransfer = async (label: string, sizeLabel: string, sourcePath?: string) => {
    const txId = `q-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    setQueue((prev) => [
      { id: txId, name: label, detail: { id: 'transfer.sending', args: [sizeLabel] }, progressPct: 35, done: false },
      ...prev,
    ]);
    const res = await queueRemoteFileTransfer(
      device.endpoint,
      label,
      sizeLabel,
      sourcePath,
      device.ed25519_pubkey_hex,
    );
    if (res.ok && typeof res.throughput_mb_s === 'number') {
      setThroughputBadge(`${res.throughput_mb_s.toFixed(1)} MB/s`);
    }
    setQueue((prev) =>
      prev.map((item) =>
        item.id === txId
          ? {
              ...item,
              progressPct: res.ok ? 100 : 0,
              done: res.ok,
              failed: !res.ok,
              detail: res.ok
                ? { id: 'transfer.sent', args: [res.size_label ?? sizeLabel, res.throughput_mb_s ? ` (${res.throughput_mb_s.toFixed(1)} MB/s)` : ''] }
                : (res.message ? { raw: res.message } : { id: 'transfer.failed', args: [sizeLabel] }),
            }
          : item,
      ),
    );
  };

  enqueueRef.current = enqueueTransfer;

  const handlePickAndSendFiles = async () => {
    if (isLiveTauri) {
      for (const entry of await pickTransferFiles()) await enqueueTransfer(entry.file_name, entry.size_label, entry.path);
      return;
    }
    fileInputRef.current?.click();
  };

  const handlePickAndSendFolder = async () => {
    if (isLiveTauri) {
      const folder = await invokeDesktopCommand<PickedFileEntry | null>('pick_transfer_folder');
      if (folder?.path) await enqueueTransfer(folder.file_name, folder.size_label, folder.path);
      return;
    }
    folderInputRef.current?.click();
  };

  const handlePushClipboard = async () => {
    let localText = '';
    try {
      if (typeof navigator !== 'undefined' && navigator.clipboard?.readText) {
        const sysText = await navigator.clipboard.readText();
        if (sysText.length > 0) localText = sysText;
      }
    } catch {
      setSyncDirectionNote({ id: 'transfer.cannotRead' });
      return;
    }
    if (!localText) {
      setSyncDirectionNote({ id: 'transfer.noText' });
      return;
    }
    const res = await pushRemoteClipboard(device.endpoint, localText, device.ed25519_pubkey_hex)
      .catch(() => ({ ok: false, text: '', message: '' }));
    if (res.ok) {
      setClipboardSnippet(res.text);
      setSyncDirectionNote({ id: 'transfer.clipboardSent', args: [device.display_name] });
    } else {
      setSyncDirectionNote(res.message ? { raw: res.message } : { id: 'transfer.pushFailure' });
    }
  };

  const handlePullClipboard = async () => {
    const res = await pullRemoteClipboard(device.endpoint, device.ed25519_pubkey_hex)
      .catch(() => ({ ok: false, text: '', message: '' }));
    if (res.ok) {
      setClipboardSnippet(res.text);
      try {
        if (!navigator.clipboard?.writeText) throw new Error('Clipboard unavailable');
        await navigator.clipboard.writeText(res.text);
      } catch {
        setSyncDirectionNote({ id: 'transfer.writeFailure' });
        return;
      }
      setSyncDirectionNote({ id: 'transfer.justReceived' });
    } else {
      setSyncDirectionNote(res.message ? { raw: res.message } : { id: 'transfer.pullFailure' });
    }
  };

  const submitCursorText = async () => {
    const payload = cursorText.trim();
    if (!payload) return;
    const ok = await sendRemoteUtf8Text(device.endpoint, payload, device.ed25519_pubkey_hex);
    setClipboardSnippet(payload);
    setSyncDirectionNote(
      ok ? { id: 'transfer.textSent' } : { id: 'transfer.offline' },
    );
    setCursorText('');
    setCursorTextModal(false);
  };

  const closeCursorModal = () => {
    setCursorText('');
    setCursorTextModal(false);
  };

  return (
    <div className="grid grid-cols-1 gap-6 lg:grid-cols-12 items-start">
      <div className="lg:col-span-5 flex flex-col gap-4">
        <Card className="p-4 flex flex-col gap-4">
          <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('transfer.clipboard')}</h2>
          <div className="rounded-[6px] border border-vd-border bg-vd-lowest p-3 flex flex-col gap-2">
            <span className="text-xs text-vd-muted">{renderUiText(syncDirectionNote)}</span>
            <pre className="font-mono text-xs text-vd-fg whitespace-pre-wrap break-all m-0">
              {clipboardSnippet || tr('transfer.empty')}
            </pre>
          </div>
          <div className="grid grid-cols-2 gap-2">
            <Button variant="secondary" size="md" onClick={() => void handlePushClipboard()}>
              <Upload className="h-3.5 w-3.5" />{tr('transfer.sendToHost')}</Button>
            <Button variant="secondary" size="md" onClick={() => void handlePullClipboard()}>
              <Download className="h-3.5 w-3.5" />{tr('transfer.getFromHost')}</Button>
          </div>
          <Button variant="outline" size="md" onClick={() => setCursorTextModal(true)}>
            <Send className="h-3.5 w-3.5 text-vd-primary" />{tr('transfer.typeRemote')}</Button>
        </Card>
        <Card className="p-4 flex flex-col gap-3">
          <div className="flex items-center gap-2">
            <Power className="h-4 w-4 text-vd-primary" />
            <h3 className="font-display text-sm font-semibold text-vd-fg">{tr('transfer.wakeOnLan')}</h3>
          </div>
          <div className="flex items-center gap-2">
            <Input
              aria-label={tr('transfer.targetMac')}
              value={wolMac}
              onChange={(e) => setWolMac(e.target.value)}
              placeholder="AA:BB:CC:11:22:33"
              className="font-mono text-xs tabular-nums"
            />
            <Button
              variant="secondary"
              size="md"
              onClick={async () => {
                const res = await sendWakeOnLan(wolMac);
                if (res.ok) {
                  void saveDeviceWolMac(device.device_id, res.normalized_mac);
                }
                setWolNotice({ text: res.message, isError: !res.ok });
              }}
            >{tr('transfer.wake')}</Button>
          </div>
          {wolNotice && (
            <p className={`text-xs ${wolNotice.isError ? 'text-vd-error' : 'text-vd-secondary'}`}>
              {wolNotice.text}
            </p>
          )}
        </Card>
      </div>

      <Card className="lg:col-span-7 p-4 flex flex-col gap-4">
        <input
          ref={fileInputRef}
          type="file"
          multiple
          className="hidden"
          onChange={(e) => {
            for (const f of Array.from(e.target.files ?? [])) {
              void enqueueTransfer(f.name, formatBytesLabel(f.size));
            }
            e.currentTarget.value = '';
          }}
        />
        <input
          ref={folderInputRef}
          type="file"
          multiple
          {...({ webkitdirectory: '' } as Record<string, string>)}
          className="hidden"
          onChange={(e) => {
            const files = Array.from(e.target.files ?? []);
            if (files.length > 0) {
              const totalBytes = files.reduce((acc, f) => acc + (f.size || 0), 0);
              const rel = (files[0] as File & { webkitRelativePath?: string }).webkitRelativePath;
              const folderName = rel ? rel.split('/')[0] : tr('transfer.items', files[0].name, files.length);
              void enqueueTransfer(folderName, formatBytesLabel(totalBytes));
            }
            e.currentTarget.value = '';
          }}
        />

        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('transfer.heading')}</h2>
            {streamPreset.downloadDir && (
              <p className="text-xs text-vd-muted">{tr('transfer.downloadFolder')}{streamPreset.downloadDir}</p>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <RemoteFilePicker key={device.device_id} device={device} />
            <Button variant="secondary" size="sm" onClick={() => void handlePickAndSendFolder()}>
              <FolderPlus className="h-3.5 w-3.5" />{tr('transfer.sendFolder')}</Button>
            <Button variant="primary" size="sm" onClick={() => void handlePickAndSendFiles()}>
              <Upload className="h-3.5 w-3.5" />{tr('transfer.chooseFiles')}</Button>
          </div>
        </div>

        <div
          onDragOver={(e) => e.preventDefault()}
          onDrop={(e) => {
            e.preventDefault();
            const dropped = Array.from(e.dataTransfer?.files ?? []);
            if (dropped.length === 0) {
              if (!isLiveTauri) void enqueueTransfer(tr('transfer.exampleDrop'), '64 KB');
              return;
            }
            for (const f of dropped) {
              const nativePath = (f as File & { path?: string }).path;
              void enqueueTransfer(f.name, formatBytesLabel(f.size), nativePath);
            }
          }}
          onClick={() => void handlePickAndSendFiles()}
          className="cursor-pointer rounded-[6px] border border-dashed border-vd-outline bg-vd-container p-5 flex flex-col items-center justify-center gap-1 text-center hover:border-vd-primary/50"
        >
          <CloudUpload className="h-6 w-6 text-vd-primary" />
          <p className="text-[0.8125rem] font-medium text-vd-fg">{tr('transfer.dropHere')}</p>
        </div>

        <div className="flex flex-col gap-2">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-vd-muted">{tr('transfer.transfers', queue.length)}</span>
            {throughputBadge && (
              <Badge tone="sky" className="font-mono">
                {throughputBadge}
              </Badge>
            )}
          </div>

          {queue.length === 0 && (
            <div className="rounded-[6px] border border-vd-border/60 bg-vd-lowest p-4 text-center text-xs text-vd-muted">{tr('transfer.emptyList')}</div>
          )}

          {queue.map((item) => (
            <div
              key={item.id}
              className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex flex-col gap-1.5"
            >
              <div className="flex items-center justify-between gap-2">
                <div className="min-w-0">
                  <span className="block truncate text-sm font-semibold text-vd-fg">{typeof item.name === 'string' ? item.name : renderUiText(item.name)}</span>
                  <span className="font-mono text-xs text-vd-muted tabular-nums">{renderUiText(item.detail)}</span>
                </div>
                {item.failed ? (
                  <span className="shrink-0 text-xs font-medium text-vd-error">{tr('transfer.failure')}</span>
                ) : item.done ? (
                  <span className="shrink-0 text-xs font-medium text-vd-secondary">{tr('transfer.completed')}</span>
                ) : null}
              </div>
              {!item.done && !item.failed && (
                <div className="h-1.5 w-full overflow-hidden rounded-full bg-vd-highest">
                  <div
                    className="h-full rounded-full bg-vd-primary transition-[width] duration-200 ease-out"
                    style={{ width: `${item.progressPct}%` }}
                  />
                </div>
              )}
            </div>
          ))}
        </div>
      </Card>

      <ModalDialog
        open={cursorTextModal}
        title={tr('transfer.typeRemote')}
        onClose={closeCursorModal}
        maxWidthClass="max-w-sm"
        footer={
          <>
            <Button variant="outline" size="sm" onClick={closeCursorModal}>{tr('stream.cancel')}</Button>
            <Button
              variant="primary"
              size="sm"
              disabled={!cursorText.trim()}
              onClick={() => void submitCursorText()}
            >{tr('transfer.confirmSend')}</Button>
          </>
        }
      >
        <Textarea
          rows={3}
          value={cursorText}
          onChange={(e) => setCursorText(e.target.value)}
          onKeyDown={(e) => {
            if ((e.ctrlKey || e.metaKey) && e.key === 'Enter' && cursorText.trim()) {
              e.preventDefault();
              void submitCursorText();
            }
          }}
          placeholder={tr('transfer.typeHint')}
        />
      </ModalDialog>
    </div>
  );
}
