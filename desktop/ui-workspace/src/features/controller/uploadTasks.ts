import { create } from 'zustand';
import { hasTauriInternals, invokeDesktopCommand, type FleetDeviceCard, type FileTransferDispatchResult } from '@/lib/tauriBridge';
import { fromCommandError, type DisplayError } from '@/lib/uiErrors';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { BoundedTaskQueue } from './transferQueue';

interface UploadProgress {
  device_id: string;
  transfer_id: string;
  bytes_sent: number;
  total_bytes: number;
}

export interface UploadItem {
  id: string;
  name: string;
  sizeLabel: string;
  phase: 'queued' | 'sending' | 'cancelling' | 'cancelled' | 'completed' | 'failed';
  sent?: number;
  total?: number;
  throughput?: number;
  cancelFailed?: boolean;
  error?: DisplayError;
}

interface Job {
  id: string;
  key: string;
  deviceId: string;
  sourcePath: string;
  name: string;
  dispatched: boolean;
  cancelling: boolean;
}

// The view can be unmounted between any two progress reports. Only the
// active job holds a source path. History contains display data only.
const useHistory = create<Record<string, UploadItem[]>>(() => ({}));
const scheduler = new BoundedTaskQueue();
const jobs = new Map<string, Job>();
const empty: UploadItem[] = [];
let stopWatching: (() => void) | undefined;

function paired(key: string) {
  return useWorkbenchStore.getState().fleet.find(d =>
    d.paired && !d.is_self_host && d.ed25519_pubkey_hex.toLowerCase() === key);
}

export function useUploadItems(device: FleetDeviceCard) {
  const key = device.ed25519_pubkey_hex.toLowerCase();
  return useHistory(history => device.paired ? history[key] ?? empty : empty);
}

function patch(job: Job, changes: Partial<UploadItem>) {
  const items = useHistory.getState()[job.key];
  if (items && jobs.get(job.id) === job) {
    useHistory.setState({ [job.key]: items.map(item => item.id === job.id ? { ...item, ...changes } : item) });
  }
}

function reportProgress(data: UploadProgress) {
  const job = jobs.get(data.transfer_id);
  if (!job?.dispatched || data.device_id !== job.deviceId) return;
  const { bytes_sent: sent, total_bytes: total } = data;
  const item = useHistory.getState()[job.key]?.find(row => row.id === job.id);
  if (!item || !Number.isSafeInteger(sent) || !Number.isSafeInteger(total)
      || total <= 0 || sent < (item.sent ?? 0) || sent > total || (item.total && total !== item.total)) return;
  patch(job, { sent, total });
}

// One native hold covers all four slots and everything waiting behind them.
// Serialize release with the next batch so an old false cannot undo a new true.
interface QueueHold {
  page: number;
  invoke: typeof import('@tauri-apps/api/core').invoke;
}
let hold: QueueHold | undefined;
let closing = Promise.resolve();
let listening: Promise<() => void> | undefined;
function acquireQueue() {
  if (listening) return listening;
  const current = closing.then(async () => {
    const [{ invoke }, page] = await Promise.all([
      import('@tauri-apps/api/core'), invokeDesktopCommand<number>('upload_queue_page'),
    ]);
    if (listening !== current) return () => {};
    hold = { page, invoke };
    await invokeDesktopCommand('set_upload_queue_active', { active: true, page });
    if (listening !== current) return () => {};
    try {
      const { listen } = await import('@tauri-apps/api/event');
      return await listen<UploadProgress>('vvremote://file-progress', event => reportProgress(event.payload),
        { target: { kind: 'WebviewWindow', label: 'lobby' } });
    } catch {
      // If the event channel is unavailable, keep the bar indeterminate.
      return () => {};
    }
  });
  listening = current;
  return current;
}

function finish(job: Job) {
  if (!jobs.delete(job.id)) return;
  job.sourcePath = '';
  if (!jobs.size && listening) {
    const current = hold;
    closing = listening.then(async stop => {
      try { await stop(); }
      finally {
        if (!jobs.size && current && current === hold) {
          hold = undefined;
          await invokeDesktopCommand('set_upload_queue_active', { active: false, page: current.page });
        }
      }
    }).catch(() => {});
    listening = undefined;
  }
}

function resultPatch(job: Job, result: FileTransferDispatchResult): Partial<UploadItem> {
  if (result.cancelled) return { phase: 'cancelled' };
  if (result.ok) return {
    phase: 'completed',
    ...(result.size_label && { sizeLabel: result.size_label }),
    throughput: result.throughput_mb_s,
  };
  // A local file error can contain the full path as its first argument.
  const error = result.error;
  const display = fromCommandError({
    message: result.message && !/[\\/]/.test(result.message) ? result.message : undefined,
    error: error && {
      code: error.code,
      params: ['transfer.sourceUnreadable', 'transfer.notRegularFile'].includes(error.code)
        ? [job.name] : error.params,
    },
  }, 'transfer.failed');
  return { phase: 'failed', error: display };
}

async function send(id: string) {
  const job = jobs.get(id);
  if (!job) return;
  try {
    if (hasTauriInternals()) await acquireQueue();
    if (!jobs.has(id)) return;
    const host = paired(job.key);
    if (!host) return;
    job.deviceId = host.device_id;
    job.dispatched = true;
    patch(job, { phase: 'sending' });
    const result = useWorkbenchStore.getState().queueRemoteFileTransfer(
      job.deviceId, job.name, job.sourcePath, job.key, id,
    );
    job.sourcePath = '';
    patch(job, resultPatch(job, await result));
  } catch {
    patch(job, { phase: 'failed' });
  } finally {
    finish(job);
  }
}

export async function cancelUpload(id: string) {
  const job = jobs.get(id);
  if (!job || job.cancelling) return;
  if (!job.dispatched) {
    patch(job, { phase: 'cancelled' });
    finish(job);
    return;
  }
  job.cancelling = true;
  patch(job, { phase: 'cancelling', cancelFailed: false });
  const accepted = await invokeDesktopCommand<boolean>('cancel_remote_file_transfer', {
    deviceId: job.deviceId, transferId: id,
  }).catch(() => false);
  // Acknowledgement only means the cancellation was requested. The original
  // command owns the result, including a commit racing the cancellation.
  if (!accepted && jobs.get(id) === job) {
    job.cancelling = false;
    patch(job, { phase: 'sending', cancelFailed: true });
  }
}

function purge(all: boolean) {
  const remaining = { ...useHistory.getState() };
  for (const key of Object.keys(remaining)) {
    if (!all && paired(key)) continue;
    delete remaining[key];
    for (const job of jobs.values()) {
      if (job.key === key) void cancelUpload(job.id);
    }
  }
  useHistory.setState(remaining, true);
  if (!Object.keys(remaining).length) {
    stopWatching?.();
    stopWatching = undefined;
    window.removeEventListener('pagehide', onExit);
  }
}

function onExit(event: PageTransitionEvent) {
  if (event.persisted) return;
  // No promises (including finally and dynamic imports) are guaranteed to
  // run after pagehide. Post directly, then forget this document's jobs.
  const previous = hold;
  hold = undefined;
  if (previous) {
    for (const job of jobs.values()) {
      if (job.dispatched && !job.cancelling) {
        void previous.invoke('cancel_remote_file_transfer', {
          deviceId: job.deviceId, transferId: job.id,
        }).catch(() => {});
      }
    }
    void previous.invoke('set_upload_queue_active', { active: false, page: previous.page }).catch(() => {});
  }
  void listening?.then(stop => stop()).catch(() => {});
  listening = undefined;
  closing = Promise.resolve();
  for (const job of jobs.values()) job.sourcePath = '';
  jobs.clear();
  purge(true);
}

export function enqueueUpload(device: FleetDeviceCard, name: string, sizeLabel: string, sourcePath = '') {
  const key = device.ed25519_pubkey_hex.toLowerCase();
  if (!device.paired || device.is_self_host || !/^[0-9a-f]{64}$/.test(key) || !paired(key)) return;
  if (!stopWatching) {
    stopWatching = useWorkbenchStore.subscribe((current, previous) => {
      if (current.fleet !== previous.fleet) purge(false);
    });
    window.addEventListener('pagehide', onExit);
  }
  const id = 'upload-' + crypto.getRandomValues(new Uint32Array(4)).join('-');
  const leaf = name.split(/[\\/]/).filter(Boolean).pop() || '—';
  const item: UploadItem = { id, name: leaf, sizeLabel, phase: 'queued' };
  jobs.set(id, { id, key, deviceId: device.device_id, sourcePath, name: leaf, dispatched: false, cancelling: false });
  useHistory.setState(history => ({ [key]: [item, ...(history[key] ?? [])] }));
  void scheduler.enqueue(() => send(id));
}
