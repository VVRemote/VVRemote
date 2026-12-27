import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { HostCenterView } from '@/features/host/HostCenterView';
import * as bridge from '@/lib/tauriBridge';
import { initialMockBootstrap as fixture } from '@/lib/tauriMockFixture';
import { useWorkbenchStore as store } from '@/store/useWorkbenchStore';

const initial = store.getState();
const ticket = (id: string) => ({
  invitation_id: id,
  short_pin: '',
  ttl_seconds: 300,
  host_ed25519_pubkey_hex: fixture.host_status.host_ed25519_pubkey_hex,
  enrollment_uri: 'vsp://pair?host=192.0.2.2&test=' + id,
});
const host = (id: string, paired: boolean) => ({
  ...fixture.host_status,
  client_connected: false,
  invitation_pairing: { attempt_id: id, state: paired ? ('paired' as const) : ('waiting' as const) },
});

function setup() {
  vi.spyOn(bridge, 'hasTauriInternals').mockReturnValue(true);
  const ipc = vi.spyOn(bridge, 'invokeDesktopCommand');
  store.setState({
    ready: true,
    hostStatus: host('a', false),
    pairingTicket: ticket('a'),
    pairedClients: fixture.paired_clients,
    captureLocalHostPreview: async () => null,
  });
  render(<HostCenterView />);
  expect(screen.getByText('扫码或复制密钥配对')).toBeTruthy();
  return ipc;
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  store.setState(initial, true);
});

describe('Host invitation completion', () => {
  it('ends the matching invitation when the same tablet pairs again without streaming', async () => {
    const ipc = setup();
    ipc.mockResolvedValue({ host_status: host('a', true), paired_clients: fixture.paired_clients });
    await act(() => store.getState().pollHostRuntimeState());
    expect(store.getState().pairingTicket).toBeNull();
    expect(screen.queryByText('扫码或复制密钥配对')).toBeNull();
    expect(screen.getByText('设备配对成功')).toBeTruthy();
    await act(() => store.getState().pollHostRuntimeState());
    expect(screen.getAllByText('设备配对成功')).toHaveLength(1);
    ipc.mockResolvedValue(ticket('b'));
    await act(() => store.getState().armCpacePairing());
    expect(screen.queryByText('设备配对成功')).toBeNull();
    expect(screen.getByText('扫码或复制密钥配对')).toBeTruthy();
  });

  it('keeps a fresh invitation during a stream, a PIN pairing or a stale success', async () => {
    const ipc = setup();
    ipc.mockResolvedValue({
      host_status: { ...host('old', true), client_connected: true, pin_pairing: { attempt_id: 'other', state: 'paired' } },
      paired_clients: [...fixture.paired_clients, { ...fixture.paired_clients[0], ed25519_pubkey_hex: 'e'.repeat(64) }],
    });
    await act(() => store.getState().pollHostRuntimeState());
    expect(store.getState().pairingTicket).toBeTruthy();
    expect(screen.queryByText('设备配对成功')).toBeNull();
  });

  it('passes the trimmed nickname to the host for QR/key and PIN without adding it to the invitation', async () => {
    const ipc = setup();
    const field = screen.getByLabelText('设备备注');
    fireEvent.change(field, { target: { value: '  书房平板  ' } });
    expect(screen.getByText(/刷新二维码后/)).toBeTruthy();
    ipc.mockResolvedValueOnce(ticket('b'));
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '刷新二维码' }));
    });
    expect(ipc).toHaveBeenCalledWith('host_arm_pairing', expect.objectContaining({ deviceName: '书房平板' }));
    expect(store.getState().pairingTicket?.enrollment_uri).toBe(ticket('b').enrollment_uri);
    expect(screen.queryByText(/刷新二维码后/)).toBeNull();
    ipc.mockResolvedValue({ host_status: host('b', true), paired_clients: fixture.paired_clients });
    await act(() => store.getState().pollHostRuntimeState());
    expect(store.getState().pairingDeviceName).toBe('');
    fireEvent.change(field, { target: { value: '  办公电脑 ' } });
    ipc.mockResolvedValueOnce({ ok: true, attempt_id: 'pin-1' });
    await act(async () => {
      await store.getState().submitControllerPin('123456');
    });
    expect(ipc).toHaveBeenCalledWith('host_submit_controller_pin', expect.objectContaining({ deviceName: '办公电脑' }));
  });

  it('keeps an unsuccessful rename editable, saves by device key, and distinguishes an unknown access time', async () => {
    const ipc = setup();
    const device = fixture.paired_clients[0];
    const saved = { ...device, display_name: '卧室平板' };
    expect(screen.getByText(/最后访问/).getAttribute('datetime')).toBe(new Date(device.last_seen_unix_sec * 1000).toISOString());
    fireEvent.click(screen.getByRole('button', { name: /修改「.*」的设备名称/ }));
    const field = screen.getByLabelText('修改设备名称');
    fireEvent.change(field, { target: { value: '  卧室平板 ' } });
    ipc.mockResolvedValueOnce({ ok: false });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '保存' }));
    });
    expect(screen.getByText(/未能保存名称/)).toBeTruthy();
    expect(store.getState().pairedClients[0]).toEqual(device);
    ipc.mockResolvedValueOnce({ ok: true }).mockResolvedValue({ paired_clients: [saved] });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '保存' }));
    });
    expect(ipc).toHaveBeenCalledWith(
      'host_rename_client',
      expect.objectContaining({
        ed25519PubkeyHex: device.ed25519_pubkey_hex,
        deviceName: saved.display_name,
      }),
    );
    expect(screen.getByText(saved.display_name)).toBeTruthy();
    expect(store.getState().pairedClients[0]).toEqual(saved);
    act(() => store.setState({ pairedClients: [{ ...saved, last_seen_unix_sec: 0 }] }));
    expect(screen.getByText('暂无访问记录')).toBeTruthy();
  });
});
