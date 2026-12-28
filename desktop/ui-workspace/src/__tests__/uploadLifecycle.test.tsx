import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DeviceTransferView } from '@/features/controller/ScreenWallAndToolsView';
import { MAX_CONCURRENT_FILE_UPLOADS } from '@/features/controller/transferQueue';
import { tr } from '@/i18n';
import type { DesktopCommandArgs, FileTransferDispatchResult, FleetDeviceCard } from '@/lib/tauriBridge';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

type Upload = DesktopCommandArgs['queue_remote_file_transfer'];
const [a, b] = initialMockBootstrap.fleet;
const folder = { file_name: 'Pictures', path: '/private/drafts/Pictures', size_bytes: 0, size_label: 'Folder' };
const uploadButton = () => screen.getByRole('button', { name: tr('transfer.chooseFiles') });
const folderButton = () => screen.getByRole('button', { name: tr('transfer.sendFolder') });
const cancel = (name: string) => screen.getByRole('button', { name: tr('transfer.cancelUpload', name) });
const progress = (name: string) => screen.getByRole('progressbar', { name: tr('transfer.progressFor', name) });

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}

function desktop(count = 1) {
  const files = Array.from({ length: count }, (_, i) => ({
    file_name: i + '.bin', path: '/private/drafts/' + i + '.bin', size_label: '1 KB', size_bytes: 1024,
  }));
  const dispatched: { args: Upload; finish: (res: Partial<FileTransferDispatchResult>) => void }[] = [];
  let page = 42;
  const holds: DesktopCommandArgs['set_upload_queue_active'][] = [];
  const leases = vi.fn((_active: boolean): Promise<void> | void => {});
  const stop = vi.fn((_args: DesktopCommandArgs['cancel_remote_file_transfer']): boolean | Promise<boolean> => true);
  mockIPC((cmd, payload) => {
    if (cmd === 'pick_transfer_files') return files;
    if (cmd === 'pick_transfer_folder') return folder;
    if (cmd === 'upload_queue_page') return page;
    if (cmd === 'set_upload_queue_active') {
      const hold = payload as DesktopCommandArgs['set_upload_queue_active'];
      holds.push(hold);
      return leases(hold.active);
    }
    if (cmd === 'cancel_remote_file_transfer') return stop(payload as DesktopCommandArgs['cancel_remote_file_transfer']);
    if (cmd === 'queue_remote_file_transfer') {
      const args = payload as Upload;
      const result = deferred<FileTransferDispatchResult>();
      dispatched.push({ args, finish: res => result.resolve({
        ok: true, file_name: args.fileName, transfer_id: args.transferId, ...res,
      }) });
      return result.promise;
    }
  }, { shouldMockEvents: true });
  return { files, dispatched, leases, holds, stop, reload: () => { page++; } };
}

function view(device: FleetDeviceCard) {
  store.getState().openDeviceSubView(device.device_id, 'transfer');
  return render(<DeviceTransferView />);
}

async function report(upload: Upload, sent: number, total: number, device = upload.deviceId) {
  await act(async () => {
    await emit('vvremote://file-progress', {
      device_id: device, transfer_id: upload.transferId, bytes_sent: sent, total_bytes: total,
    });
  });
}

beforeEach(() => {
  store.setState({ fleet: [a, b] });
  localStorage.clear();
  sessionStorage.clear();
});

afterEach(async () => {
  cleanup();
  store.setState(store.getInitialState(), true);
  await vi.dynamicImportSettled();
  clearMocks();
  Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
  Reflect.deleteProperty(window, '__TAURI_EVENT_PLUGIN_INTERNALS__');
});

describe('controller upload lifetime', () => {
  it('retains a folder and real aggregate progress while away, even after the device changes address', async () => {
    const { dispatched, leases } = desktop();
    const first = view(a);
    fireEvent.click(folderButton());
    await waitFor(() => expect(dispatched).toHaveLength(1));
    const { args, finish } = dispatched[0];
    expect(args).toEqual({
      deviceId: a.device_id, transferId: expect.stringMatching(/^upload-/), fileName: folder.file_name,
      sourcePath: folder.path, pinnedEd25519Hex: a.ed25519_pubkey_hex,
    });
    expect(progress(folder.file_name)).not.toHaveAttribute('aria-valuenow');
    await report(args, 0, 0);
    await report(args, 1024, 2048, b.device_id);
    expect(progress(folder.file_name)).not.toHaveAttribute('aria-valuenow');
    first.unmount();
    const other = view(b);
    await report(args, 512, 2048);
    expect(screen.getByText(tr('transfer.emptyList'))).toBeVisible();
    expect(screen.queryByText(folder.file_name)).toBeNull();
    other.unmount();
    const moved = { ...a, device_id: 'moved', endpoint: b.endpoint, ed25519_pubkey_hex: a.ed25519_pubkey_hex.toUpperCase() };
    store.setState({ fleet: [moved, b] });
    const resumed = view(moved);
    expect(progress(folder.file_name)).toHaveAttribute('aria-valuenow', '25');
    expect(progress(folder.file_name)).toHaveAttribute('aria-valuetext', tr('transfer.byteProgress', '512 B', '2 KB', 25));
    await report(args, 8, 2048);
    await report(args, 3072, 2048);
    expect(progress(folder.file_name)).toHaveAttribute('aria-valuenow', '25');
    await report(args, 2048, 2048);
    expect(progress(folder.file_name)).toHaveAttribute('aria-valuenow', '100');
    expect(screen.queryByText(tr('transfer.completed'))).toBeNull();
    resumed.unmount();
    await act(async () => finish({ size_label: '2 KB', throughput_mb_s: 5.5 }));
    await waitFor(() => expect(leases.mock.calls).toEqual([[true], [false]]));
    view(moved);
    expect(screen.getByText(tr('transfer.completed'))).toBeVisible();
    expect(screen.getByText('5.5 MB/s')).toBeVisible();
    expect(dispatched).toHaveLength(1);
    expect(document.body).not.toHaveTextContent('/private/');
    expect(JSON.stringify([localStorage, sessionStorage])).not.toContain('/private/');
  });

  it('shares four slots between pages, cancels queued items locally and only signals the requested active upload', async () => {
    const { dispatched, leases, stop, files } = desktop(MAX_CONCURRENT_FILE_UPLOADS + 1);
    const first = view(a);
    fireEvent.click(uploadButton());
    await waitFor(() => expect(dispatched).toHaveLength(MAX_CONCURRENT_FILE_UPLOADS));
    fireEvent.click(cancel(files.at(-1)!.file_name));
    expect(screen.getByText(tr('transfer.cancelled'))).toBeVisible();
    expect(stop).not.toHaveBeenCalled();
    first.unmount();
    const second = view(b);
    fireEvent.click(folderButton());
    expect(await screen.findByText(tr('transfer.queued', folder.size_label))).toBeVisible();
    expect(dispatched).toHaveLength(MAX_CONCURRENT_FILE_UPLOADS);
    second.unmount();
    const again = view(a);
    const current = dispatched[1];
    fireEvent.click(cancel(current.args.fileName));
    await waitFor(() => expect(stop).toHaveBeenCalledWith({ deviceId: a.device_id, transferId: current.args.transferId }));
    expect(cancel(current.args.fileName)).toBeDisabled();
    expect(dispatched).toHaveLength(MAX_CONCURRENT_FILE_UPLOADS);
    await act(async () => current.finish({ ok: false, cancelled: true }));
    await waitFor(() => expect(dispatched).toHaveLength(MAX_CONCURRENT_FILE_UPLOADS + 1));
    expect(dispatched.at(-1)?.args).toMatchObject({ deviceId: b.device_id, fileName: folder.file_name });
    expect(screen.getAllByText(tr('transfer.cancelled'))).toHaveLength(2);
    expect(screen.queryByRole('alert')).toBeNull();
    again.unmount();
    await act(async () => dispatched.forEach(task => task.finish({})));
    await waitFor(() => expect(leases.mock.calls).toEqual([[true], [false]]));
    expect(stop).toHaveBeenCalledOnce();
    expect(dispatched.map(({args}) => args.fileName)).not.toContain(files.at(-1)!.file_name);
  });

  it('does not mark cancelled after refusal or overwrite a commit with a late cancellation reply', async () => {
    const { dispatched, stop, leases } = desktop();
    const late = deferred<boolean>();
    stop.mockReturnValueOnce(false).mockReturnValueOnce(late.promise);
    view(a);
    fireEvent.click(uploadButton());
    await waitFor(() => expect(dispatched).toHaveLength(1));
    const { args, finish } = dispatched[0];
    fireEvent.click(cancel(args.fileName));
    expect(await screen.findByRole('alert')).toHaveTextContent(tr('transfer.cancelFailed'));
    expect(cancel(args.fileName)).toBeEnabled();
    fireEvent.click(cancel(args.fileName));
    await waitFor(() => expect(stop).toHaveBeenCalledTimes(2));
    await act(async () => finish({}));
    await act(async () => late.resolve(false));
    expect(screen.getByText(tr('transfer.completed'))).toBeVisible();
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByText(tr('transfer.cancelled'))).toBeNull();
    expect(leases.mock.calls).toEqual([[true], [false]]);
  });

  it('drops history and pending work on unpair, including a replacement at the same address', async () => {
    const { dispatched, stop, leases } = desktop(6);
    view(a);
    fireEvent.click(uploadButton());
    await waitFor(() => expect(dispatched).toHaveLength(MAX_CONCURRENT_FILE_UPLOADS));
    act(() => store.setState({ fleet: [{ ...a, ed25519_pubkey_hex: b.ed25519_pubkey_hex }] }));
    expect(screen.getByText(tr('transfer.emptyList'))).toBeVisible();
    await waitFor(() => expect(stop).toHaveBeenCalledTimes(MAX_CONCURRENT_FILE_UPLOADS));
    await act(async () => dispatched.forEach(task => task.finish({ ok: false, cancelled: true })));
    act(() => store.setState({ fleet: [a, b] }));
    expect(screen.getByText(tr('transfer.emptyList'))).toBeVisible();
    expect(dispatched).toHaveLength(MAX_CONCURRENT_FILE_UPLOADS);
    expect(leases.mock.calls).toEqual([[true], [false]]);
  });

  it('releases on document exit without waiting for old uploads or disturbing the next page', async () => {
    const { dispatched, stop, holds, reload } = desktop();
    view(a);
    fireEvent.click(uploadButton());
    await waitFor(() => expect(dispatched).toHaveLength(1));
    act(() => { window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: true })); });
    expect(stop).not.toHaveBeenCalled();
    expect(holds).toEqual([{ active: true, page: 42 }]);

    act(() => { window.dispatchEvent(new PageTransitionEvent('pagehide')); });
    expect(stop).toHaveBeenCalledOnce();
    expect(holds).toEqual([{ active: true, page: 42 }, { active: false, page: 42 }]);
    reload();
    fireEvent.click(folderButton());
    await waitFor(() => expect(dispatched).toHaveLength(2));
    await act(async () => dispatched[0].finish({ ok: false, cancelled: true }));
    expect(holds).toHaveLength(3);
    expect(holds[2]).toEqual({ active: true, page: 43 });
    expect(progress(folder.file_name)).toBeVisible();
    await act(async () => dispatched[1].finish({}));
    await waitFor(() => expect(holds[3]).toEqual({ active: false, page: 43 }));
  });

  it('holds the window until the queue is empty and serializes a new batch after an outstanding release', async () => {
    const { dispatched, leases, stop } = desktop();
    const acquired = deferred<void>();
    const released = deferred<void>();
    leases.mockReturnValueOnce(acquired.promise).mockReturnValueOnce(released.promise);
    view(a);
    fireEvent.click(uploadButton());
    await waitFor(() => expect(leases).toHaveBeenCalledWith(true));
    expect(dispatched).toHaveLength(0);
    await act(async () => acquired.resolve());
    await waitFor(() => expect(dispatched).toHaveLength(1));
    await act(async () => dispatched[0].finish({ ok: false, error: {
      code: 'transfer.sourceUnreadable', params: [dispatched[0].args.sourcePath], technical_detail: '/private/drafts',
    } }));
    expect(screen.getByRole('alert')).not.toHaveTextContent('/private/');
    expect(leases.mock.calls).toEqual([[true], [false]]);
    fireEvent.click(folderButton());
    await screen.findByText(folder.file_name);
    expect(dispatched).toHaveLength(1);
    await act(async () => released.resolve());
    await waitFor(() => expect(dispatched).toHaveLength(2));
    expect(leases.mock.calls).toEqual([[true], [false], [true]]);
    act(() => { window.dispatchEvent(new PageTransitionEvent('pagehide')); });
    expect(screen.getByText(tr('transfer.emptyList'))).toBeVisible();
    await waitFor(() => expect(stop).toHaveBeenCalledOnce());
    await act(async () => dispatched[1].finish({ ok: false, cancelled: true }));
    expect(leases.mock.calls).toEqual([[true], [false], [true], [false]]);
  });
});
