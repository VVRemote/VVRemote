import { tr } from '@/i18n';
import { useRef, useState } from 'react';
import { ArrowUp, Download, File, Folder, FolderOpen, FolderPlus, HardDrive, Home } from 'lucide-react';
import { Button, Input, ModalDialog } from '@/components/ui/Primitives';
import { hasTauriInternals, invokeDesktopCommand, type FleetDeviceCard } from '@/lib/tauriBridge';

type Place = { label: string; path: string; total_bytes?: number; free_bytes?: number };
type Entry = { name: string; is_dir: boolean; size: number };
interface Listing {
  ok: boolean;
  error?: string;
  path?: string;
  parent?: string;
  quick_dirs?: Place[];
  drives?: Place[];
  entries?: Entry[];
  default_receive_dir?: string;
}

export function remoteChild(parent: string, name: string) {
  if (!parent || !name || /[\\/\0]/.test(name) || name === '.' || name === '..') return '';
  const sep = parent.includes('\\') ? '\\' : '/';
  return parent.replace(/[\\/]+$/, '') + sep + name;
}

export function formatBytesLabel(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '—';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes >= 1024 ** 4) return `${(bytes / 1024 ** 4).toFixed(1)} TB`;
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${Math.round(bytes / 1024)} KB`;
}

export function validFolderName(name: string) {
  // biome-ignore lint/suspicious/noControlCharactersInRegex: reject control characters in folder names
  return name !== '' && name.trim() === name && name !== '.' && name !== '..' && !name.startsWith('.vsp_part_') && !/[/\\:\u0000-\u001f\u007f-\u009f]/.test(name);
}

function capacityLabel({ total_bytes: total, free_bytes: free }: Place) {
  if (total == null || free == null || total <= 0 || free < 0 || free > total) return '';
  return tr('files.availableSpace', formatBytesLabel(free), formatBytesLabel(total));
}

export function RemoteFilePicker({ device }: { device: FleetDeviceCard }) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [pending, setPending] = useState('');
  const transfer = useRef<{ deviceId: string; transferId: string } | null>(null);
  const [cancelling, setCancelling] = useState(false);
  const [listing, setListing] = useState<Listing>();
  const [message, setMessage] = useState('');
  const [error, setError] = useState('');
  const [folder, setFolder] = useState<string | null>(null);
  const serial = useRef(0);

  async function browse(path: string) {
    const token = ++serial.current;
    setOpen(true);
    setBusy(true);
    setFolder(null);
    setError('');
    try {
      const data = await invokeDesktopCommand<Listing>('list_remote_files', { deviceId: device.device_id, path });
      if (serial.current !== token) return;
      if (!data.ok) throw new Error(data.error || tr('files.readFailed'));
      setListing(data);
    } catch (e) {
      if (token === serial.current) setError(String(e));
    } finally {
      if (token === serial.current) setBusy(false);
    }
  }

  async function createFolder() {
    const path = listing?.path;
    const name = folder?.trim();
    if (busy || pending || !path || !name || !validFolderName(name)) return;
    if (listing.entries?.some((e) => e.name === name)) {
      setError(tr('files.alreadyExists', name));
      return;
    }
    const token = ++serial.current;
    setBusy(true);
    setError('');
    setMessage('');
    try {
      if (!hasTauriInternals()) throw new Error(tr('files.createDesktopRequired'));
      await invokeDesktopCommand<void>('create_remote_folder', { deviceId: device.device_id, path, name });
      if (token !== serial.current) return;
      setMessage(tr('files.created', name));
      await browse(path);
    } catch (e) {
      if (token === serial.current) setError(String(e));
    } finally {
      if (token === serial.current) setBusy(false);
    }
  }

  async function receive(entry: Entry) {
    const path = remoteChild(listing?.path ?? '', entry.name);
    if (!path || transfer.current) return;
    const job = { deviceId: device.device_id, transferId: crypto.getRandomValues(new Uint32Array(4)).join('-') };
    transfer.current = job;
    setError('');
    setMessage('');
    setPending(entry.name);
    try {
      if (!hasTauriInternals()) throw new Error(tr('files.desktopRequired'));
      const res = await invokeDesktopCommand<{ cancelled: true } | { saved: string }>('download_remote_file', {
        ...job,
        path,
        directory: entry.is_dir,
      });
      setMessage('cancelled' in res ? tr('files.cancelled') : tr('files.savedTo', res.saved));
    } catch (e) {
      setError(String(e));
    } finally {
      transfer.current = null;
      setPending('');
      setCancelling(false);
    }
  }

  async function cancelDownload() {
    const job = transfer.current;
    if (!job || cancelling) return;
    setCancelling(true);
    try {
      const accepted = await invokeDesktopCommand<boolean>('cancel_remote_file_transfer', job);
      if (!accepted && transfer.current === job) setCancelling(false);
    } catch (e) {
      if (transfer.current === job) {
        setCancelling(false);
        setError(String(e));
      }
    }
  }

  function close() {
    ++serial.current;
    setOpen(false);
  }
  const atRoot = !listing?.path;
  const done = pending ? tr('files.receivingFile', pending) : message;
  return (
    <>
      <Button variant="secondary" size="sm" disabled={!device.paired} onClick={() => void browse('')}>
        <Download className="h-3.5 w-3.5" />
        {pending ? tr('files.receiving') : tr('files.getFiles')}
      </Button>
      <ModalDialog open={open} title={tr('files.fromDevice', device.display_name)} onClose={close} maxWidthClass="max-w-xl">
        <div className="space-y-3">
          <div className="flex items-center gap-2">
            <Button size="sm" disabled={busy} aria-label={tr('files.quickAccess')} onClick={() => void browse('')}>
              <Home className="size-4" />
            </Button>
            <Button size="sm" aria-label={tr('files.up')} disabled={atRoot || busy} onClick={() => void browse(listing?.parent || '')}>
              <ArrowUp className="size-4" />
            </Button>
            <span className="min-w-0 flex-1 truncate text-sm" title={listing?.path}>
              {listing?.path || tr('files.quickAccess')}
            </span>
            {!atRoot && folder === null && (
              <Button
                size="sm"
                disabled={busy || !!pending}
                onClick={() => {
                  setFolder('');
                  setError('');
                  setMessage('');
                }}
              >
                <FolderPlus className="size-4" />
                {tr('files.newFolder')}
              </Button>
            )}
          </div>
          {folder !== null && (
            <form
              className="flex items-center gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                void createFolder();
              }}
            >
              <Input
                autoFocus
                aria-label={tr('files.folderName')}
                placeholder={tr('files.folderName')}
                disabled={busy}
                value={folder}
                onChange={(e) => {
                  setFolder(e.target.value);
                  setError('');
                }}
              />
              <Button size="sm" type="submit" variant="primary" disabled={busy || !!pending || !validFolderName(folder.trim())}>
                {tr('files.create')}
              </Button>
              <Button
                size="sm"
                disabled={busy}
                onClick={() => {
                  setFolder(null);
                  setError('');
                }}
              >
                {tr('files.cancel')}
              </Button>
            </form>
          )}
          {folder?.trim() && !validFolderName(folder.trim()) && (
            <p className="text-xs text-vd-error" role="alert">
              {tr('files.invalidName')}
            </p>
          )}
          {error && (
            <p role="alert" className="break-all text-xs text-vd-error">
              {error}
            </p>
          )}
          <div role="region" aria-label={listing?.path || tr('files.quickAccess')} tabIndex={0} className="vd-scroll max-h-[50vh] min-h-32 overflow-y-auto rounded-lg border border-vd-border bg-vd-surface">
            {busy ? (
              <p role="status" className="p-4 text-sm text-vd-muted">
                {tr(folder !== null ? 'files.creating' : 'files.loading')}
              </p>
            ) : (
              <>
                {atRoot &&
                  [...(listing?.quick_dirs || []), ...(listing?.drives || [])].map((place, i) => (
                    <button type="button" key={`${place.label}:${place.path}`} className="flex w-full items-center gap-3 px-3 py-2 text-left text-sm hover:bg-vd-high" onClick={() => void browse(place.path)}>
                      {i < (listing?.quick_dirs?.length || 0) ? <FolderOpen className="size-4 text-vd-primary" /> : <HardDrive className="size-4 text-vd-muted" />}
                      <span className="max-w-[40%] truncate">{place.label}</span>
                      <span className="min-w-0 flex-1 truncate text-xs text-vd-muted" title={place.path}>
                        {place.path}
                      </span>
                      <span className="text-xs text-vd-muted">{capacityLabel(place)}</span>
                    </button>
                  ))}
                {listing?.entries?.map((entry) => (
                  <div key={entry.name} className="flex items-center gap-2 px-3 py-1.5 hover:bg-vd-high">
                    {entry.is_dir ? <Folder className="size-4 text-vd-primary" /> : <File className="size-4 text-vd-muted" />}
                    <button
                      type="button"
                      className="min-w-0 flex-1 truncate text-left text-sm"
                      title={entry.name}
                      disabled={!entry.is_dir && !!pending}
                      onClick={() => (entry.is_dir ? void browse(remoteChild(listing.path!, entry.name)) : void receive(entry))}
                    >
                      {entry.name}
                    </button>
                    {!entry.is_dir && <span className="text-xs text-vd-muted">{formatBytesLabel(entry.size)}</span>}
                    <Button size="sm" aria-label={tr('files.receiveItem', entry.name)} disabled={!!pending} onClick={() => void receive(entry)}>
                      <Download className="size-3.5" />
                      {tr('files.receive')}
                    </Button>
                  </div>
                ))}
                {!atRoot && !listing?.entries?.length && <p className="p-4 text-sm text-vd-muted">{tr('files.empty')}</p>}
              </>
            )}
          </div>
          <div className="flex items-center gap-2">
            <p className="min-w-0 flex-1 break-all text-xs text-vd-muted" role="status">
              {done || tr('files.downloadHint')}
            </p>
            {pending && (
              <Button size="sm" disabled={cancelling} onClick={() => void cancelDownload()}>
                {tr('files.cancelDownload')}
              </Button>
            )}
          </div>
        </div>
      </ModalDialog>
    </>
  );
}
