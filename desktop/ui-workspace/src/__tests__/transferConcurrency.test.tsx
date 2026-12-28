import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { tr } from '@/i18n';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { DeviceTransferView } from '@/features/controller/ScreenWallAndToolsView';
import { BoundedTaskQueue, MAX_CONCURRENT_FILE_UPLOADS } from '@/features/controller/transferQueue';
import { CONTROLLER_NATIVE_DROP_EVENT } from '@/features/host/useDesktopFileDropRouter';
import * as dropRouter from '@/features/host/useDesktopFileDropRouter';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import type { FileTransferDispatchResult, FleetDeviceCard, PickedFileEntry } from '@/lib/tauriBridge';

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => { resolve = r; });
  return { promise, resolve };
}

const TEST_DEVICE: FleetDeviceCard = {
  device_id: 'paired-studio-1',
  display_name: 'Studio-PC',
  os_family: 'linux',
  endpoint: '192.168.1.50:47999',
  ed25519_pubkey_hex: 'a'.repeat(64),
  route_badge: 'lan_direct',
  rtt_ms: 2,
  gpu_encoder: 'NVENC',
  max_resolution: '3840x2160',
  max_fps: 120,
  hdr10_capable: false,
  paired: true,
  is_self_host: false,
  connectable: true,
  apps: [],
};

describe('multi-file upload bounded concurrency', () => {
  const originalStore = useWorkbenchStore.getState();

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    clearMocks();
    Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
    Reflect.deleteProperty(window, '__TAURI_EVENT_PLUGIN_INTERNALS__');
    useWorkbenchStore.setState({
      fleet: originalStore.fleet,
      deviceSubView: originalStore.deviceSubView,
      pickTransferFiles: originalStore.pickTransferFiles,
      queueRemoteFileTransfer: originalStore.queueRemoteFileTransfer,
    });
  });

  it('caps BoundedTaskQueue execution to the configured concurrency limit in FIFO order', async () => {
    const queue = new BoundedTaskQueue(3);
    let inFlight = 0;
    let maxInFlight = 0;
    const started: number[] = [];
    const gates: Array<Deferred<number>> = [];

    const promises = Array.from({ length: 10 }, (_, idx) =>
      queue.enqueue(async () => {
        started.push(idx);
        inFlight += 1;
        maxInFlight = Math.max(maxInFlight, inFlight);
        const gate = deferred<number>();
        gates.push(gate);
        const out = await gate.promise;
        inFlight -= 1;
        return out;
      }),
    );

    await Promise.resolve();
    expect(started).toEqual([0, 1, 2]);
    expect(maxInFlight).toBe(3);

    while (gates.length > 0 || started.length < 10) {
      const nextGate = gates.shift();
      if (nextGate) nextGate.resolve(1);
      await new Promise((r) => setTimeout(r, 0));
    }

    const results = await Promise.all(promises);
    expect(results).toHaveLength(10);
    expect(maxInFlight).toBe(3);
    expect(started).toEqual([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
  });

  function setupTransferMocks(picked: PickedFileEntry[] = []) {
    let inFlight = 0;
    let maxInFlight = 0;
    const pending: Array<{ fileName: string; gate: Deferred<FileTransferDispatchResult> }> = [];

    const queueRemoteFileTransfer = vi.fn(
      (_endpoint: string, fileName: string) => {
        inFlight += 1;
        maxInFlight = Math.max(maxInFlight, inFlight);
        const gate = deferred<FileTransferDispatchResult>();
        pending.push({ fileName, gate });
        return gate.promise.finally(() => {
          inFlight -= 1;
        });
      },
    );

    useWorkbenchStore.setState({
      fleet: [TEST_DEVICE],
      deviceSubView: { mode: 'transfer', deviceId: TEST_DEVICE.device_id },
      pickTransferFiles: vi.fn(async () => picked),
      queueRemoteFileTransfer,
    });

    return {
      queueRemoteFileTransfer,
      pending,
      getInFlight: () => inFlight,
      getMaxInFlight: () => maxInFlight,
    };
  }

  it('bounds handlePickAndSendFiles to MAX_CONCURRENT_FILE_UPLOADS while enqueueing all items', async () => {
    mockIPC(() => {}, { shouldMockEvents: true });
    const picked: PickedFileEntry[] = Array.from({ length: 12 }, (_, i) => ({
      path: `/tmp/picked_${i}.bin`,
      file_name: `picked_${i}.bin`,
      size_bytes: 65536,
      size_label: '64 KB',
    }));
    const tracker = setupTransferMocks(picked);

    render(<DeviceTransferView />);
    fireEvent.click(screen.getByRole('button', { name: tr('transfer.chooseFiles') }));

    await waitFor(() => {
      expect(tracker.queueRemoteFileTransfer).toHaveBeenCalledTimes(MAX_CONCURRENT_FILE_UPLOADS);
    });
    expect(tracker.getMaxInFlight()).toBe(MAX_CONCURRENT_FILE_UPLOADS);
    expect(screen.getByText('picked_11.bin')).toBeInTheDocument();

    let completed = 0;
    while (completed < 12) {
      await waitFor(() => expect(tracker.pending.length).toBeGreaterThan(0));
      const item = tracker.pending.shift()!;
      const failed = item.fileName === 'picked_3.bin';
      await act(async () => {
        item.gate.resolve(
          failed
            ? { ok: false, file_name: item.fileName, message: 'disk full' }
            : { ok: true, file_name: item.fileName, size_label: '64 KB', throughput_mb_s: 84.5 },
        );
      });
      completed += 1;
    }

    expect(tracker.queueRemoteFileTransfer).toHaveBeenCalledTimes(12);
    expect(tracker.getMaxInFlight()).toBe(MAX_CONCURRENT_FILE_UPLOADS);
    expect(await screen.findByText('84.5 MB/s')).toBeInTheDocument();
    expect(screen.getByText('disk full')).toBeInTheDocument();
  });

  it('bounds onNativeDrop batches to MAX_CONCURRENT_FILE_UPLOADS instead of unbounded fan-out', async () => {
    mockIPC(() => {}, { shouldMockEvents: true });
    const tracker = setupTransferMocks();
    const dropPaths = Array.from({ length: 20 }, (_, i) => `/tmp/native_drop_${i}.dat`);
    const takeSpy = vi.spyOn(dropRouter, 'takeNativeDrop')
      .mockReturnValueOnce([])
      .mockReturnValueOnce(dropPaths);

    render(<DeviceTransferView />);
    act(() => {
      window.dispatchEvent(new Event(CONTROLLER_NATIVE_DROP_EVENT));
    });

    await waitFor(() => {
      expect(tracker.queueRemoteFileTransfer).toHaveBeenCalledTimes(MAX_CONCURRENT_FILE_UPLOADS);
    });
    expect(takeSpy).toHaveBeenCalled();
    expect(tracker.getMaxInFlight()).toBe(MAX_CONCURRENT_FILE_UPLOADS);
    expect(screen.getByText('native_drop_19.dat')).toBeInTheDocument();

    for (let i = 0; i < 20; i += 1) {
      await waitFor(() => expect(tracker.pending.length).toBeGreaterThan(0));
      const item = tracker.pending.shift()!;
      await act(async () => {
        item.gate.resolve({ ok: true, file_name: item.fileName, size_label: '64 KB', throughput_mb_s: 52.0 });
      });
    }

    expect(tracker.queueRemoteFileTransfer).toHaveBeenCalledTimes(20);
    expect(tracker.getMaxInFlight()).toBe(MAX_CONCURRENT_FILE_UPLOADS);
  });

  it('bounds HTML onDrop batches to MAX_CONCURRENT_FILE_UPLOADS', async () => {
    const tracker = setupTransferMocks();
    render(<DeviceTransferView />);

    const dropButton = screen.getByRole('button', { name: tr('transfer.dropHere') });
    const files = Array.from({ length: 16 }, (_, i) =>
      new File(['hello'], `html_drop_${i}.txt`, { type: 'text/plain' }),
    );
    fireEvent.drop(dropButton, { dataTransfer: { files } });

    await waitFor(() => {
      expect(tracker.queueRemoteFileTransfer).toHaveBeenCalledTimes(MAX_CONCURRENT_FILE_UPLOADS);
    });
    expect(tracker.getMaxInFlight()).toBe(MAX_CONCURRENT_FILE_UPLOADS);
    expect(screen.getByText('html_drop_15.txt')).toBeInTheDocument();

    for (let i = 0; i < 16; i += 1) {
      await waitFor(() => expect(tracker.pending.length).toBeGreaterThan(0));
      const item = tracker.pending.shift()!;
      await act(async () => {
        item.gate.resolve({ ok: true, file_name: item.fileName, size_label: '5 B', throughput_mb_s: 40.0 });
      });
    }

    expect(tracker.queueRemoteFileTransfer).toHaveBeenCalledTimes(16);
    expect(tracker.getMaxInFlight()).toBe(MAX_CONCURRENT_FILE_UPLOADS);
  });
});
