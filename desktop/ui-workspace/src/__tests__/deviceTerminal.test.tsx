import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';

const invokeMock = vi.fn();
const listenCallbacks = new Map<string, (ev: { payload: unknown }) => void>();
const unlistenMock = vi.fn();
const termWriteMock = vi.fn();
const termWritelnMock = vi.fn();
const termClearMock = vi.fn();
const termDisposeMock = vi.fn();
const termFocusMock = vi.fn();
let onDataHandler: ((data: string) => void) | null = null;
const fitMock = vi.fn();

vi.mock('@xterm/xterm', () => ({
  Terminal: class MockTerminal {
    cols = 100;
    rows = 30;
    options: Record<string, unknown> = {};
    loadAddon() {}
    open() {}
    write = termWriteMock;
    writeln = termWritelnMock;
    clear = termClearMock;
    dispose = termDisposeMock;
    focus = termFocusMock;
    onData(cb: (data: string) => void) {
      onDataHandler = cb;
      return { dispose: vi.fn() };
    }
  },
}));

vi.mock('@xterm/addon-fit', () => ({
  FitAddon: class MockFitAddon {
    fit = fitMock;
  },
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (event: string, cb: (ev: { payload: unknown }) => void) => {
    listenCallbacks.set(event, cb);
    return () => {
      listenCallbacks.delete(event);
      unlistenMock(event);
    };
  }),
}));

vi.mock('@/lib/tauriBridge', async () => {
  const actual = await vi.importActual<typeof import('@/lib/tauriBridge')>('@/lib/tauriBridge');
  return {
    ...actual,
    hasTauriInternals: () => true,
    invokeDesktopCommand: (...args: unknown[]) => invokeMock(...args),
  };
});

import { tr } from '@/i18n';
import {
  DeviceTerminalView,
  TERMINAL_DATA_EVENT,
  TERMINAL_EXIT_EVENT,
} from '@/features/controller/DeviceTerminalView';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

describe('DeviceTerminalView', () => {
  beforeEach(() => {
    invokeMock.mockReset();
    listenCallbacks.clear();
    unlistenMock.mockReset();
    termWriteMock.mockReset();
    termWritelnMock.mockReset();
    termClearMock.mockReset();
    termDisposeMock.mockReset();
    fitMock.mockReset();
    onDataHandler = null;

    useWorkbenchStore.setState({
      deviceSubView: { mode: 'terminal', deviceId: 'dev-linux-1' },
      fleet: [
        {
          device_id: 'dev-linux-1',
          display_name: 'Headless Linux Host',
          os_family: 'linux',
          endpoint: '192.168.1.42:47999',
          ed25519_pubkey_hex: 'a'.repeat(64),
          route_badge: 'lan_direct',
          rtt_ms: 2,
          gpu_encoder: 'VAAPI AV1',
          max_resolution: '1920x1080',
          max_fps: 60,
          hdr10_capable: false,
          paired: true,
          is_self_host: false,
          connectable: true,
          online: true,
          apps: [],
        },
      ],
    });
  });

  it('opens a remote terminal, streams data/input, handles exit, and closes on unmount', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'open_remote_terminal') {
        return { ok: true, session_id: 'term-42' };
      }
      return undefined;
    });

    const { unmount } = render(<DeviceTerminalView />);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        'open_remote_terminal',
        expect.objectContaining({ device_id: 'dev-linux-1', cols: 100, rows: 30 }),
      );
    });

    expect(screen.getByText('Headless Linux Host')).toBeInTheDocument();
    expect(screen.getByText('100×30')).toBeInTheDocument();

    // Simulate user keystroke (Ctrl+C = \u0003)
    act(() => {
      onDataHandler?.('\u0003');
    });
    expect(invokeMock).toHaveBeenCalledWith(
      'write_remote_terminal',
      expect.objectContaining({ session_id: 'term-42', data: '\u0003' }),
    );

    // Simulate incoming host PTY data event
    const dataCb = listenCallbacks.get(TERMINAL_DATA_EVENT);
    expect(dataCb).toBeDefined();
    act(() => {
      dataCb?.({
        payload: { session_id: 'term-42', device_id: 'dev-linux-1', data: [104, 105] },
      });
    });
    expect(termWriteMock).toHaveBeenCalledWith(new Uint8Array([104, 105]));

    // Clear button clears terminal
    fireEvent.click(screen.getByRole('button', { name: tr('terminal.clear') }));
    expect(termClearMock).toHaveBeenCalledTimes(1);

    // Simulate exit event
    const exitCb = listenCallbacks.get(TERMINAL_EXIT_EVENT);
    act(() => {
      exitCb?.({
        payload: { session_id: 'term-42', device_id: 'dev-linux-1', exit_code: 0 },
      });
    });
    await waitFor(() => {
      expect(screen.getByRole('button', { name: tr('terminal.reconnect') })).toBeInTheDocument();
    });

    unmount();
    expect(termDisposeMock).toHaveBeenCalledTimes(1);
  });

  it('closes active remote terminal session on unmount', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'open_remote_terminal') {
        return { ok: true, session_id: 'term-99' };
      }
      return undefined;
    });

    const { unmount } = render(<DeviceTerminalView />);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('open_remote_terminal', expect.any(Object));
    });

    unmount();
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        'close_remote_terminal',
        expect.objectContaining({ session_id: 'term-99' }),
      );
    });
  });
});
