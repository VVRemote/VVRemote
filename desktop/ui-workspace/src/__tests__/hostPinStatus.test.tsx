import { act, cleanup, fireEvent, render, renderHook, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { HostCenterView } from '@/features/host/HostCenterView';
import { useHostPinStatus } from '@/features/host/useHostPinStatus';
import { tr } from '@/i18n';
import * as bridge from '@/lib/tauriBridge';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

const initial = store.getState();
const host = initialMockBootstrap.host_status;
const accepted = { ok: true, attempt_id: 'attempt-a' };
const pin = '123456';

function status(state: bridge.HostPinPairing['state'], attempt_id = 'attempt-a') {
  return { ...host, pin_pairing: { state, attempt_id } };
}

function setup(response: bridge.HostPinSubmitResult = accepted) {
  const submit = vi.fn(async () => response);
  store.setState({ hostStatus: status('waiting'), submitControllerPin: submit });
  const { result } = renderHook(useHostPinStatus);
  act(() => result.current.setControllerPin(pin));
  return { result, submit };
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  store.setState(initial, true);
});

describe('Host PIN feedback', () => {
  it('accepts a matching completion before the submit response, even for the same controller', async () => {
    let complete!: (reply: bridge.HostPinSubmitResult) => void;
    const response = new Promise<bridge.HostPinSubmitResult>((resolve) => {
      complete = resolve;
    });
    const { result } = setup();
    act(() => store.setState({ submitControllerPin: () => response }));
    expect(result.current.pinNotice?.text).toContain('已收到配对请求');
    let request!: Promise<void>;
    act(() => {
      request = result.current.submit();
    });
    act(() => store.setState({ hostStatus: status('paired') }));
    expect(result.current.pinNotice?.text).toContain('正在提交');
    await act(async () => {
      complete(accepted);
      await request;
    });
    expect(result.current.pinNotice?.text).toBe('设备配对成功');
    expect(result.current.controllerPin).toBe('');
  });

  it('ignores unrelated connections and clients but still refreshes the preview', async () => {
    vi.spyOn(bridge, 'hasTauriInternals').mockReturnValue(true);
    const preview = vi.fn(async () => null);
    store.setState({ captureLocalHostPreview: preview });
    const { result } = setup();
    await act(() => result.current.submit());
    act(() =>
      store.setState({
        pairedClients: [{ ed25519_pubkey_hex: 'b'.repeat(64), display_name: 'other', permissions_mask: 1, currently_connected: true, last_seen_unix_sec: 0 }],
        hostStatus: { ...status('verifying'), client_connected: true },
      }),
    );
    expect(preview).toHaveBeenCalledOnce();
    expect(result.current.pinNotice?.pending).toBe(true);
    act(() => store.setState({ hostStatus: status('paired', 'another') }));
    expect(result.current.pinNotice?.isError).toBe(true);
    expect(result.current.submitting).toBe(false);
  });

  it('ignores a delayed poll for the preceding attempt and submits only once', async () => {
    const { result, submit } = setup({ ok: true, attempt_id: 'second' });
    await act(async () => {
      await Promise.all([result.current.submit(), result.current.submit()]);
    });
    expect(submit).toHaveBeenCalledOnce();
    act(() => store.setState({ hostStatus: status('paired') }));
    expect(result.current.pinNotice?.pending).toBe(true);
    act(() => store.setState({ hostStatus: status('paired', 'second') }));
    expect(result.current.pinNotice?.text).toBe('设备配对成功');
  });

  it('allows early manual submission and keeps the input without auto-retrying', async () => {
    const { result, submit } = setup({ ok: false, reason: 'not_waiting' });
    act(() => store.setState({ hostStatus: null }));
    await act(() => result.current.submit());
    expect(result.current.pinNotice?.text).toContain('尚未收到');
    expect(result.current.controllerPin).toBe(pin);
    act(() => store.setState({ hostStatus: status('waiting') }));
    expect(result.current.pinNotice?.text).toContain('已收到配对请求');
    expect(submit).toHaveBeenCalledOnce();
    await act(() => result.current.submit());
    expect(submit).toHaveBeenCalledTimes(2);
  });

  it.each(['failed', 'cancelled', 'expired', 'idle'] as const)('stops waiting on %s', async (state) => {
    const { result } = setup();
    await act(() => result.current.submit());
    act(() => store.setState({ hostStatus: status(state) }));
    expect(result.current.pinNotice?.isError).toBe(true);
    expect(result.current.submitting).toBe(false);
    act(() => store.setState({ hostStatus: status('waiting', 'next') }));
    expect(result.current.pinNotice?.text).toContain('已收到配对请求');
    expect(result.current.controllerPin).toBe('');
  });

  it.each(['busy', 'unavailable'] as const)('handles %s without retaining a pending request', async (reason) => {
    const { result } = setup({ ok: false, reason });
    await act(() => result.current.submit());
    expect(result.current.pinNotice?.isError).toBe(true);
    expect(result.current.submitting).toBe(false);
  });

  it('does not infer success without an attempt id or on service loss', async () => {
    const { result } = setup({ ok: true });
    await act(() => result.current.submit());
    expect(result.current.pinNotice?.text).toContain('未能确认');
    act(() => {
      store.setState({ submitControllerPin: async () => accepted });
      result.current.setControllerPin(pin);
    });
    await act(() => result.current.submit());
    act(() => store.setState({ hostStatus: { ...host, ipc_connected: false } }));
    expect(result.current.pinNotice?.text).toContain('服务不可用');
    expect(result.current.submitting).toBe(false);
  });

  it('bounds the wait for both submission and confirmation, ignoring late replies', async () => {
    vi.useFakeTimers();
    const { result } = setup();
    let done!: (r: bridge.HostPinSubmitResult) => void;
    const response = new Promise<bridge.HostPinSubmitResult>((resolve) => {
      done = resolve;
    });
    act(() => store.setState({ submitControllerPin: () => response }));
    let request!: Promise<void>;
    act(() => {
      request = result.current.submit();
    });
    act(() => vi.advanceTimersByTime(15001));
    expect(result.current.submitting).toBe(false);
    await act(async () => {
      done(accepted);
      await request;
    });
    expect(result.current.pinNotice?.text).toContain('未能确认');
    act(() => {
      store.setState({ hostStatus: host, submitControllerPin: async () => accepted });
      result.current.setControllerPin(pin);
    });
    await act(() => result.current.submit());
    act(() => vi.advanceTimersByTime(15001));
    expect(result.current.submitting).toBe(false);
    expect(result.current.pinNotice?.text).toContain('未能确认');
  });

  it('normalizes a grouped PIN before counting and never truncates extra digits', async () => {
    const submit = vi.fn(async () => accepted);
    store.setState({ hostStatus: status('waiting'), submitControllerPin: submit });
    render(<HostCenterView />);
    const input = screen.getByLabelText('输入 PIN 码');
    expect(input).not.toHaveAttribute('maxlength');
    fireEvent.change(input, { target: { value: '123 4567' } });
    const button = screen.getByRole('button', { name: '确认' });
    expect(button).toBeDisabled();
    fireEvent.change(input, { target: { value: '123 456' } });
    expect(input).toHaveValue(pin);
    await act(async () => {
      fireEvent.click(button);
    });
    expect(submit).toHaveBeenCalledOnce();
    expect(submit).toHaveBeenCalledWith(pin);
    const ipc = vi.spyOn(bridge, 'invokeDesktopCommand');
    expect((await initial.submitControllerPin('1234567')).ok).toBe(false);
    expect(ipc).not.toHaveBeenCalled();
  });

  it('lets Windows resolve a fresh LAN address instead of passing cached diagnostics', async () => {
    const ipc = vi.spyOn(bridge, 'invokeDesktopCommand').mockResolvedValue({ ttl_seconds: 0 });
    store.setState({
      hostStatus: { ...host, os_family: 'windows' },
      hostDiagnostics: { udp_quic_listening: true, quic_bound_port: 47999, lan_ip: '192.0.2.5', mapped_wan_endpoint: '', hw_encoder: '', capture_backend: '', easytier_running: false, download_dir: '', received_files: [] },
    });
    await store.getState().armCpacePairing();
    expect(ipc).toHaveBeenLastCalledWith('host_arm_pairing', expect.objectContaining({ hostHint: host.mapped_wan_endpoint }));
    store.setState({ hostStatus: { ...host, os_family: 'linux' } });
    await store.getState().armCpacePairing();
    expect(ipc).toHaveBeenLastCalledWith('host_arm_pairing', expect.objectContaining({ hostHint: '192.0.2.5:47999' }));
  });

  it('persists PIN errors and aria-invalid past 6000ms, clears on edit or dismiss with focus restored, and still auto-clears pair.paired', async () => {
    vi.useFakeTimers();
    const submit = vi.fn(async () => accepted);
    store.setState({ hostStatus: status('waiting'), submitControllerPin: submit });
    render(<HostCenterView />);
    const input = screen.getByLabelText(tr('host.enterPin'));

    // Validation error persists past 6000ms and keeps aria-invalid="true"
    fireEvent.change(input, { target: { value: '1234567' } });
    const validationAlert = screen.getByRole('alert');
    expect(validationAlert).toHaveTextContent(tr('errors.invalidPin'));
    expect(input).toHaveAttribute('aria-invalid', 'true');
    const dismissButton = screen.getByRole('button', { name: tr('common.dismissNotice') });
    expect(validationAlert).not.toContainElement(dismissButton);

    act(() => vi.advanceTimersByTime(10000));
    expect(screen.getByRole('alert')).toHaveTextContent(tr('errors.invalidPin'));
    expect(input).toHaveAttribute('aria-invalid', 'true');

    // Manual dismiss clears the error, resets aria-invalid, and restores focus to #controller-pin
    dismissButton.focus();
    fireEvent.click(dismissButton);
    expect(screen.queryByRole('alert')).toBeNull();
    expect(input).toHaveAttribute('aria-invalid', 'false');
    expect(document.activeElement).toBe(input);

    // Pairing failure also persists past 6000ms and clears on edit
    fireEvent.change(input, { target: { value: pin } });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: tr('host.confirm') }));
    });
    act(() => store.setState({ hostStatus: status('failed') }));
    expect(screen.getByRole('alert')).toHaveTextContent(tr('pair.pinFailed'));
    expect(input).toHaveAttribute('aria-invalid', 'true');

    act(() => vi.advanceTimersByTime(10000));
    expect(screen.getByRole('alert')).toHaveTextContent(tr('pair.pinFailed'));
    expect(input).toHaveAttribute('aria-invalid', 'true');

    // Editing the input clears the error and aria-invalid
    fireEvent.change(input, { target: { value: '654321' } });
    expect(screen.queryByRole('alert')).toBeNull();
    expect(input).not.toHaveAttribute('aria-invalid', 'true');

    // Non-error pair.paired notice still auto-clears after 6000ms
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: tr('host.confirm') }));
    });
    act(() => store.setState({ hostStatus: status('paired') }));
    expect(screen.getByText(tr('pair.paired'))).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: tr('common.dismissNotice') })).toBeNull();

    act(() => vi.advanceTimersByTime(6000));
    expect(screen.queryByText(tr('pair.paired'))).toBeNull();
  });
});
