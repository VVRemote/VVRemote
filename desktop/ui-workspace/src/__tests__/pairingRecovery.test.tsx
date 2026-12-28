import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ControllerWorkbenchView } from '@/features/controller/ControllerWorkbenchView';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { stageResult } from '@/store/controllerStoreSlice';
import type { FleetDeviceCard, StageSupervisorStatus } from '@/lib/tauriBridge';

const device: FleetDeviceCard = {
  device_id: 'pc',
  display_name: 'Studio',
  os_family: 'windows',
  endpoint: '192.168.1.89:47999',
  ed25519_pubkey_hex: 'cd'.repeat(32),
  route_badge: 'lan_direct',
  rtt_ms: 2,
  gpu_encoder: 'AV1',
  max_resolution: '1920x1080',
  max_fps: 120,
  hdr10_capable: true,
  paired: true,
  connectable: true,
  is_self_host: false,
  apps: [{ app_id: 1, title: 'Desktop', category: 'desktop', supports_hdr10: true }],
};
const rejection: StageSupervisorStatus = {
  phase: 'security_pin_rejected',
  active_worker_pid: null,
  last_exit_code: -403,
  security_alert_banner: 'changed',
  pairing_target: device,
  webview_destroyed_for_zero_ram: false,
};

describe('pair again after a host rejects an existing identity', () => {
  it('returns to the unpaired card and lets the user cancel without starting a PIN exchange', () => {
    const pairRemoteDevice = vi.fn();
    const dismissSecurityBanner = vi.fn(async () => {
      useWorkbenchStore.setState({ stageStatus: null });
    });
    useWorkbenchStore.setState({ ...stageResult(rejection, [device]), pairRemoteDevice, dismissSecurityBanner });
    render(<ControllerWorkbenchView />);
    const dialog = within(screen.getByRole('dialog', { name: '重新配对' }));
    expect(dialog.getByText(/Studio.*公钥/)).toBeVisible();
    expect(dialog.getByRole('button', { name: 'PIN 配对' })).toBeVisible();
    fireEvent.click(dialog.getByRole('button', { name: '取消' }));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByText('进入桌面')).toBeNull();
    expect(screen.getByRole('button', { name: 'PIN 配对' })).toBeVisible();
    expect(useWorkbenchStore.getState().fleet[0]).toMatchObject({ paired: false, connectable: false, apps: [] });
    expect(pairRemoteDevice).not.toHaveBeenCalled();
  });

  it('never starts LAN PIN pairing for mesh connections', () => {
    const mesh: FleetDeviceCard = { ...device, route_badge: 'p2p_hole_punched' };
    const status = { ...rejection, pairing_target: mesh };
    useWorkbenchStore.setState(stageResult(status, [mesh]));
    render(<ControllerWorkbenchView />);
    const dialog = within(screen.getByRole('dialog', { name: '重新配对' }));
    expect(dialog.queryByRole('button', { name: 'PIN 配对' })).toBeNull();
    expect(dialog.getByRole('button', { name: '配对密钥' })).toBeVisible();
  });

  it('keys rejection by identity, keeps a replacement at the same IP, and ignores link failures', () => {
    const replacement = { ...device, ed25519_pubkey_hex: 'ab'.repeat(32) };
    const fleet = [device, replacement];
    const cold = stageResult(rejection, fleet);
    expect(cold.fleet?.[1]).toBe(replacement);
    expect(cold.deviceSubView?.mode).toBe('none');
    const disconnected: StageSupervisorStatus = { ...rejection, phase: 'failed', last_exit_code: -101 };
    expect(stageResult(disconnected, fleet)).toEqual({ stageStatus: disconnected, lastFailedLaunch: null });
    expect(stageResult({ ...rejection, pairing_target: null }, fleet)).not.toHaveProperty('fleet');
  });
});
