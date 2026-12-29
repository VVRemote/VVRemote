import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { HostDebugExport } from '@/features/host/HostDebugExport';
import { syncLanguageFromBackend, tr } from '@/i18n';
import * as bridge from '@/lib/tauriBridge';

const savedPath = `Downloads/诊断 {0}/${'folder/'.repeat(32)}VVRemote-Diagnostics.zip`;
const idle: bridge.HostDebugCaptureStatus = { phase: 'idle', elapsed_ms: 0, samples: 0, path: null, truncated: false };
const recording: bridge.HostDebugCaptureStatus = { ...idle, phase: 'recording', elapsed_ms: 1000, samples: 1 };
const saved: bridge.HostDebugCaptureStatus = { ...recording, phase: 'saved', path: savedPath };
const action = (name: string) => screen.getByRole('button', { name });

beforeEach(() => {
  vi.spyOn(bridge, 'hasTauriInternals').mockReturnValue(true);
});

afterEach(async () => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  await syncLanguageFromBackend('system', 'zh-CN');
});

describe('Host diagnostics recording', () => {
  it('starts and saves only on demand and reveals the most recent ZIP without passing a path', async () => {
    let finish!: (status: typeof saved) => void;
    const pending = new Promise<typeof saved>(resolve => { finish = resolve; });
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand')
      .mockResolvedValueOnce(idle)
      .mockResolvedValueOnce(recording)
      .mockReturnValueOnce(pending)
      .mockResolvedValueOnce(undefined);
    await act(async () => { render(<HostDebugExport />); });
    expect(invoke.mock.calls).toEqual([['host_debug_capture_status']]);
    expect(action(tr('diagnostics.startCapture'))).toHaveAccessibleDescription(tr('diagnostics.exportHint'));
    await act(async () => { fireEvent.click(action(tr('diagnostics.startCapture'))); });
    expect(invoke).toHaveBeenLastCalledWith('start_host_debug_capture');
    expect(screen.getByRole('status')).toHaveTextContent(tr('diagnostics.captureActive'));
    fireEvent.click(action(tr('diagnostics.stopCapture')));
    expect(invoke).toHaveBeenLastCalledWith('stop_host_debug_capture');
    const saving = screen.getByRole('button', { name: tr('diagnostics.exporting'), busy: true });
    expect(saving).toBeDisabled();
    fireEvent.click(saving);
    expect(invoke).toHaveBeenCalledTimes(3);
    await act(async () => { finish(saved); });
    expect(screen.getByRole('status')).toHaveTextContent(tr('diagnostics.exportSaved'));
    expect(screen.getByText(savedPath)).toBeVisible();
    expect(screen.queryByRole('alert')).toBeNull();
    await act(async () => { fireEvent.click(action(tr('diagnostics.revealBundle'))); });
    expect(invoke).toHaveBeenLastCalledWith('reveal_host_debug_bundle');
  });

  it('discards a late recording status after saving and never restarts the poller', async () => {
    vi.useFakeTimers();
    let resolveStatus!: (status: bridge.HostDebugCaptureStatus) => void;
    const delayed = new Promise<bridge.HostDebugCaptureStatus>(resolve => { resolveStatus = resolve; });
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand')
      .mockResolvedValueOnce(recording)
      .mockReturnValueOnce(delayed)
      .mockResolvedValueOnce(saved);
    await act(async () => { render(<HostDebugExport />); });
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(invoke).toHaveBeenCalledTimes(2);
    await act(async () => { fireEvent.click(action(tr('diagnostics.stopCapture'))); });
    expect(invoke).toHaveBeenLastCalledWith('stop_host_debug_capture');
    expect(screen.getByText(savedPath)).toBeVisible();
    await act(async () => { resolveStatus({ ...recording, samples: 2, elapsed_ms: 2000 }); });
    await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
    expect(invoke).toHaveBeenCalledTimes(3);
    expect(screen.getByText(savedPath)).toBeVisible();
    expect(screen.queryByRole('button', { name: tr('diagnostics.stopCapture') })).toBeNull();
  });

  it('restores a pending save and shows when only recent samples are retained', async () => {
    vi.useFakeTimers();
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand')
      .mockResolvedValueOnce({ ...recording, phase: 'saving' })
      .mockResolvedValueOnce({ ...saved, truncated: true });
    await act(async () => { render(<HostDebugExport />); });
    expect(action(tr('diagnostics.exporting'))).toBeDisabled();
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(screen.getByText(tr('diagnostics.captureTruncated'))).toBeVisible();
    expect(screen.getByText(savedPath)).toBeVisible();
    expect(invoke.mock.calls).toEqual([['host_debug_capture_status'], ['host_debug_capture_status']]);
  });

  it('resumes an active recording on remount and only polls while the panel is visible', async () => {
    vi.useFakeTimers();
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockResolvedValue(recording);
    await act(async () => { render(<HostDebugExport />); });
    expect(action(tr('diagnostics.stopCapture'))).toBeEnabled();
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(invoke.mock.calls).toEqual([['host_debug_capture_status'], ['host_debug_capture_status']]);
    cleanup();
    await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
    expect(invoke).toHaveBeenCalledTimes(2);
    await act(async () => { render(<HostDebugExport />); });
    expect(action(tr('diagnostics.stopCapture'))).toBeEnabled();
    expect(invoke).toHaveBeenCalledTimes(3);
    expect(invoke).toHaveBeenLastCalledWith('host_debug_capture_status');
  });

  it.each(['zh-CN', 'en'] as const)('announces save and reveal errors safely in %s and retries without restarting', async language => {
    await syncLanguageFromBackend(language);
    const privateDetail = 'internal filesystem detail';
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand')
      .mockResolvedValueOnce(recording)
      .mockResolvedValueOnce({ ...recording, phase: 'failed' })
      .mockResolvedValueOnce(saved)
      .mockRejectedValueOnce(new Error(privateDetail));
    const { container } = render(<HostDebugExport />);
    fireEvent.click(await screen.findByRole('button', { name: tr('diagnostics.stopCapture') }));
    expect(await screen.findByRole('alert')).toHaveTextContent(tr('diagnostics.exportFailed'));
    expect(screen.queryByText(savedPath)).toBeNull();
    fireEvent.click(action(tr('diagnostics.retrySave')));
    expect(await screen.findByText(savedPath)).toBeVisible();
    expect(screen.queryByRole('alert')).toBeNull();
    expect(invoke.mock.calls).toEqual([
      ['host_debug_capture_status'], ['stop_host_debug_capture'], ['stop_host_debug_capture'],
    ]);
    fireEvent.click(action(tr('diagnostics.revealBundle')));
    expect(await screen.findByRole('alert')).toHaveTextContent(tr('diagnostics.revealFailed'));
    expect(container).not.toHaveTextContent(privateDetail);
    expect(screen.getByText(savedPath)).toBeVisible();
  });
});
