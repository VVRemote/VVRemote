import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';
import { DEFAULT_EASYTIER_BOOTSTRAP_PEER as seed } from '@/generated/vspConstants';
import { NetworkDiagnosticsView } from '@/features/network/NetworkDiagnosticsView';
import { type HostDiagnosticsSnapshot, validateEasyTierUrisLocal } from '@/lib/tauriBridge';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const before = useWorkbenchStore.getState();
afterEach(() => {
  cleanup();
  useWorkbenchStore.setState(before, true);
});

it('keeps bootstrap latency separate until an actual remote route arrives', async () => {
  const diag: HostDiagnosticsSnapshot = {
    lan_ip: '',
    mapped_wan_endpoint: '',
    capture_backend: '',
    hw_encoder: '',
    quic_bound_port: 47999,
    udp_quic_listening: true,
    download_dir: '',
    received_files: [],
    easytier_running: true,
    easytier_connected: true,
    easytier_bootstrap_rtt_us: 167700,
    easytier_route_sync_pending: true,
    easytier_peers: [],
  };
  useWorkbenchStore.setState({
    hostStatus: { ...initialMockBootstrap.host_status, easytier_enabled: true },
    hostConfig: { easytier_peers: 'wss://test.invalid:4443' },
    uriReport: validateEasyTierUrisLocal('wss://test.invalid:4443'),
    hostDiagnostics: diag,
  });
  render(<NetworkDiagnosticsView />);
  await screen.findByText(/P2P 预热/);
  expect(screen.getAllByText(/正在同步设备路由/).length).toBeGreaterThan(0);
  expect(screen.getByText(/服务器往返 167.7 ms/)).toBeInTheDocument();
  expect(screen.queryByText(/已发现 1 个远端节点/)).not.toBeInTheDocument();
  act(() => useWorkbenchStore.setState({ hostDiagnostics: { ...diag, easytier_route_sync_stalled: true } }));
  expect(screen.getAllByText(/未收到设备路由/).length).toBeGreaterThan(0);
  expect(screen.queryByText(/正在同步设备路由/)).not.toBeInTheDocument();
  act(() =>
    useWorkbenchStore.setState({
      hostDiagnostics: {
        ...diag,
        easytier_route_sync_pending: false,
        easytier_peers: [{ peer_id: 7, hostname: 'unit', virtual_ipv4: '10.144.1.9', link_kind: 'MeteredRelay' }],
      },
    }),
  );
  expect(screen.getByText('已发现 1 个远端节点')).toBeInTheDocument();
  expect(screen.queryByText(/未收到设备路由/)).not.toBeInTheDocument();
  expect(screen.queryByText(/正在同步设备路由/)).not.toBeInTheDocument();
  act(() =>
    useWorkbenchStore.setState({
      hostDiagnostics: {
        ...diag,
        easytier_route_sync_pending: false,
        easytier_peers: [
          { peer_id: 7, hostname: 'tablet', virtual_ipv4: '10.144.1.9', link_kind: 'PunchedP2p' },
          { peer_id: 8, hostname: 'backup-node', virtual_ipv4: '10.144.1.10', link_kind: 'MeteredRelay' },
        ],
      },
    }),
  );
  const toggle = screen.getByText('已发现 2 个远端节点');
  expect(screen.queryByText('backup-node')).not.toBeInTheDocument();
  fireEvent.click(toggle);
  expect(screen.getByText('backup-node').parentElement).toHaveTextContent('10.144.1.10');
  expect(screen.getByText('tablet').parentElement).toHaveTextContent('10.144.1.9');
  act(() => useWorkbenchStore.setState({ hostDiagnostics: diag }));
  expect(screen.queryByText('backup-node')).not.toBeInTheDocument();
});

it('renders each server RTT beside its own address and never assigns the fastest sample to a different node', async () => {
  const custom = 'tcp://other.example:11010';
  const peers = seed + ', ' + custom;
  const diag: HostDiagnosticsSnapshot = {
    lan_ip: '',
    mapped_wan_endpoint: '',
    capture_backend: '',
    hw_encoder: '',
    quic_bound_port: 47999,
    udp_quic_listening: true,
    download_dir: '',
    received_files: [],
    easytier_running: true,
    easytier_connected: true,
    easytier_bootstrap_rtt_us: 8100,
    easytier_server_rtt_us: { [seed]: 12400, [custom]: 37800 },
  };
  useWorkbenchStore.setState({
    hostStatus: { ...initialMockBootstrap.host_status, easytier_enabled: true },
    hostConfig: { easytier_peers: peers },
    uriReport: validateEasyTierUrisLocal(peers),
    hostDiagnostics: diag,
  });
  render(<NetworkDiagnosticsView />);
  await screen.findByText(/P2P 预热/);
  expect(screen.getByText(seed).parentElement).toHaveTextContent('12.4 ms');
  expect(screen.getByText(custom).parentElement).toHaveTextContent('37.8 ms');
  act(() => useWorkbenchStore.setState({ hostDiagnostics: { ...diag, easytier_server_rtt_us: { [seed]: 0 } } }));
  expect(screen.getByText(seed).parentElement).toHaveTextContent('—');
  expect(screen.getByText(custom).parentElement).toHaveTextContent('—');
  act(() =>
    useWorkbenchStore.setState({
      hostConfig: { easytier_peers: seed, easytier_saved_servers: [{ uri: custom, enabled: false }] },
      uriReport: validateEasyTierUrisLocal(seed),
      hostDiagnostics: diag,
    }),
  );
  expect(screen.queryByText(custom)).not.toBeInTheDocument();
  expect(screen.queryByText(/37.8 ms/)).not.toBeInTheDocument();
  expect(screen.queryByText(/服务器往返 8.1 ms/)).not.toBeInTheDocument();
});
