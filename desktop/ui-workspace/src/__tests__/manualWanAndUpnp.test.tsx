import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import { JoinMeshNetworkModal } from '@/features/network/JoinMeshNetworkModal';
import { NetworkDiagnosticsView } from '@/features/network/NetworkDiagnosticsView';
import { tr } from '@/i18n';
import { validateEasyTierUrisLocal } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const before = useWorkbenchStore.getState();

afterEach(() => {
  cleanup();
  useWorkbenchStore.setState(before, true);
});

it('exposes easytier_enable_upnp in JoinMeshNetworkModal advanced section and commits false', async () => {
  const commit = vi.fn(async (_patch: Record<string, unknown>) => {});
  const onClose = vi.fn();
  useWorkbenchStore.setState({
    hostConfig: {
      easytier_enable_upnp: true,
      easytier_saved_servers: [
        { id: 'srv-1', name: 'Office', uri: 'wss://test.invalid:4443', enabled: true, allowRelay: false },
      ],
    },
    validateBootstrapUris: async (raw) => validateEasyTierUrisLocal(raw),
    commitScopedConfigPatch: commit,
  });

  render(
    <JoinMeshNetworkModal
      open
      initialMeshName="room"
      initialPeers="wss://test.invalid:4443"
      onClose={onClose}
    />,
  );

  fireEvent.click(screen.getByRole('button', { name: tr('join.advanced') }));
  const upnpSwitch = screen.getByRole('switch', { name: tr('join.upnp') });
  expect(upnpSwitch).toBeChecked();

  fireEvent.click(upnpSwitch);
  expect(upnpSwitch).not.toBeChecked();

  fireEvent.click(screen.getByRole('button', { name: tr('join.join') }));
  await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
  expect(commit.mock.calls[0][0]).toMatchObject({
    easytier_enable_upnp: false,
    easytier_network_name: 'room',
  });
});

it('validates manual WAN DDNS host and external port (0 or 1024..65535) in HostAdvancedCatalogPanel', () => {
  useWorkbenchStore.setState({
    hostConfig: {
      vv_host_settings: { keys: ['vsp_quic_port', 'vsp_external_wan_host', 'vsp_external_wan_port'] },
      vsp_quic_port: 47999,
      vsp_external_wan_host: '',
      vsp_external_wan_port: 0,
    },
    dirtyConfigPatch: {},
  });

  render(<HostAdvancedCatalogPanel />);
  fireEvent.click(screen.getByRole('button', { name: tr('security.section') }));

  const hostInput = screen.getByLabelText(tr('security.wanHost'));
  const portInput = screen.getByLabelText(tr('security.wanPort'));
  expect(hostInput).toHaveValue('');
  expect(portInput).toHaveValue(0);

  fireEvent.change(hostInput, { target: { value: 'home.example.com' } });
  expect(useWorkbenchStore.getState().dirtyConfigPatch.vsp_external_wan_host).toBe('home.example.com');

  fireEvent.change(portInput, { target: { value: '80' } });
  expect(portInput).toHaveAttribute('aria-invalid', 'true');

  fireEvent.change(portInput, { target: { value: '0' } });
  expect(portInput).toHaveAttribute('aria-invalid', 'false');
  expect(useWorkbenchStore.getState().dirtyConfigPatch.vsp_external_wan_port).toBe(0);

  fireEvent.change(portInput, { target: { value: '50000' } });
  expect(portInput).toHaveAttribute('aria-invalid', 'false');
  expect(useWorkbenchStore.getState().dirtyConfigPatch.vsp_external_wan_port).toBe(50000);
});

it('displays resolved mapped_wan_endpoint in NetworkDiagnosticsView listening port card', () => {
  useWorkbenchStore.setState({
    hostConfig: { vsp_quic_port: 47999 },
    hostStatus: {
      ...before.hostStatus!,
      quic_running: true,
      quic_bound_port: 47999,
      gateway_port_mapper_active: false,
      mapped_wan_endpoint: '203.0.113.10:50000',
    },
    hostDiagnostics: {
      udp_quic_listening: true,
      quic_bound_port: 47999,
      lan_ip: '192.168.1.20',
      mapped_wan_endpoint: '203.0.113.10:50000',
      capture_backend: 'dxgi',
      hw_encoder: 'NVENC',
      easytier_running: false,
      easytier_connected: false,
      easytier_local_ipv4: '',
      easytier_error: '',
      easytier_peers: [],
      download_dir: '',
      received_files: [],
    },
  });

  render(<NetworkDiagnosticsView />);
  expect(screen.getByText(tr('diagnostics.wanMapped', '203.0.113.10:50000'))).toBeInTheDocument();
});
