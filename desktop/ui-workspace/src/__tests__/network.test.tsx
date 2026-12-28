import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ControllerNetworkCard } from '@/features/network/ControllerNetworkCard';
import { normalizeProxyAddress, defaultNetworkPreferences } from '@/lib/networkPreferences';
import * as bridge from '@/lib/tauriBridge';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

afterEach(async () => {
  vi.restoreAllMocks();
  cleanup();
  useWorkbenchStore.setState({ controllerNetwork: null });
  await bridge.invokeDesktopCommand('save_controller_network', { preferences: defaultNetworkPreferences });
});

describe('Controller network routes', () => {
  it('accepts canonical IP endpoints and rejects credentials, URLs, missing ports and invalid hosts', () => {
    expect(normalizeProxyAddress(' 127.0.0.1:7890 ')).toBe('127.0.0.1:7890');
    expect(normalizeProxyAddress('[::1]:1080')).toBe('[::1]:1080');
    for (const bad of ['http://127.0.0.1:8888', 'a:b@127.0.0.1:8080', '0.0.0.0:0',
      '343.1.2.3:80', '1.2.3.4:99999', '127.0.0.1', '[zz:1]:42', '127.0.0.1:80/path']) {
      expect(() => normalizeProxyAddress(bad)).toThrow();
    }
  });

  it('saves UDP and web preferences independently, including LAN bypass', async () => {
    render(<ControllerNetworkCard />);
    await screen.findByText(/串流 跟随系统路由/);
    fireEvent.click(screen.getByText('网络设置'));
    const warm = screen.getByLabelText('P2P 连接预热');
    fireEvent.click(warm);
    fireEvent.change(screen.getByLabelText('串流连接'), { target: { value: 'socks5' } });
    expect(warm).toBeDisabled();
    fireEvent.click(screen.getByText('保存'));
    expect(await screen.findByRole('alert')).toHaveTextContent('代理 IP 地址');
    fireEvent.change(screen.getByLabelText('串流代理地址'), { target: { value: '127.0.0.1:7890' } });
    expect(screen.getByText('代理与网卡')).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('应用代理'), { target: { value: 'http' } });
    fireEvent.change(screen.getByLabelText('应用代理地址'), { target: { value: '[::1]:8123' } });
    fireEvent.click(screen.getByText('测试设置'));
    expect(await screen.findByRole('status')).toHaveTextContent('预览模式');
    fireEvent.click(screen.getByText('保存'));
    await screen.findByText('已保存');
    expect(screen.getByText(/串流 SOCKS5 转发/)).toHaveTextContent('应用代理 HTTP 代理');
    expect(screen.getByText(/右击托盘图标.*重启应用/)).toBeInTheDocument();
    fireEvent.click(screen.getByText('网络设置'));
    expect(screen.getByLabelText('串流代理地址')).toHaveValue('127.0.0.1:7890');
    expect(screen.getByLabelText('应用代理地址')).toHaveValue('[::1]:8123');
    expect(screen.getByLabelText('跳过局域网')).toHaveAttribute('aria-checked', 'true');
  });

  it('binds a physical adapter, excludes the virtual adapter and enables background warming only on request', async () => {
    render(<ControllerNetworkCard />);
    await screen.findByText(/串流 跟随系统路由/);
    fireEvent.click(screen.getByText('网络设置'));
    fireEvent.change(screen.getByLabelText('串流连接'), { target: { value: 'direct' } });
    expect(screen.getByLabelText('直连网卡')).toHaveValue('1');
    expect(screen.queryByRole('option', { name: 'EasyTier' })).toBeNull();
    fireEvent.click(screen.getByLabelText('P2P 连接预热'));
    fireEvent.click(screen.getByText('保存'));
    await screen.findByText('已保存');
    expect(screen.getByText(/Wi-Fi 直连/)).toHaveTextContent('P2P 预热已开启');
  });

  it('hides third-party overlay adapters by default and lets opted-in users bind Tailscale while keeping EasyTier blocked', async () => {
    render(<ControllerNetworkCard />);
    await screen.findByText(/串流 跟随系统路由/);
    fireEvent.click(screen.getByText('网络设置'));
    fireEvent.change(screen.getByLabelText('串流连接'), { target: { value: 'direct' } });
    expect(screen.queryByRole('option', { name: 'Tailscale' })).toBeNull();
    expect(screen.queryByRole('option', { name: 'EasyTier' })).toBeNull();
    fireEvent.click(screen.getByLabelText('允许第三方组网网卡'));
    expect(screen.getByRole('option', { name: 'Tailscale' })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: 'EasyTier' })).toBeNull();
    fireEvent.change(screen.getByLabelText('直连网卡'), { target: { value: '3' } });
    fireEvent.click(screen.getByText('保存'));
    await screen.findByText('已保存');
    expect(screen.getByText(/Tailscale 直连/)).toBeInTheDocument();
  });

  it('publishes cached devices before discovery and discards a delayed previous refresh', async () => {
    vi.spyOn(bridge, 'hasTauriInternals').mockReturnValue(true);
    let complete: (v: bridge.FleetDeviceCard[]) => void = () => {};
    const late = new Promise<bridge.FleetDeviceCard[]>((resolve) => { complete = resolve; });
    let count = 0;
    const peer = { ...initialMockBootstrap.fleet[0], is_self_host: false, display_name: 'Cached' };
    const call = vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (cmd) => {
      if (cmd === 'get_workbench_bootstrap') return { ...initialMockBootstrap, fleet: [peer], p2p_prewarm: false };
      if (cmd === 'refresh_controller_fleet') return ++count === 1 ? late : [{ ...peer, display_name: 'Current' }];
      throw new Error('Unexpected call ' + cmd);
    });
    await useWorkbenchStore.getState().bootstrap();
    expect(useWorkbenchStore.getState().fleet[0].display_name).toBe('Cached');
    await useWorkbenchStore.getState().refreshControllerNetwork(false);
    complete([{ ...peer, display_name: 'Stale' }]);
    await waitFor(() => expect(useWorkbenchStore.getState().fleet[0].display_name).toBe('Current'));
    expect(call.mock.calls.map(([name]) => name)).not.toContain('prewarm_controller_peers');
  });

  it('can render a paired device while the local service is starting and retains the fresh catalog', async () => {
    useWorkbenchStore.setState({ ready: false, controllerReady: false, fleet: [], natDiagnostics: null });
    vi.spyOn(bridge, 'hasTauriInternals').mockReturnValue(true);
    let reply: (value: bridge.WorkbenchBootstrapPayload) => void = () => {};
    const slowHost = new Promise<bridge.WorkbenchBootstrapPayload>((resolve) => { reply = resolve; });
    const device = { ...initialMockBootstrap.fleet[0], is_self_host: false, paired: true, device_id: 'lab' };
    vi.spyOn(bridge, 'invokeDesktopCommand').mockImplementation(async (command) => {
      if (command === 'get_workbench_bootstrap') return slowHost;
      if (command === 'cached_controller_fleet') return { fleet: [device], p2p_prewarm: true };
      if (command === 'refresh_controller_fleet') return [device];
      if (command === 'prewarm_controller_peers') return {
        rtt_ms: { lab: 6 },
        catalogs: { lab: { name: 'Refreshed', apps: [], running_app_id: 5 } },
        nat: null,
      };
      throw new Error(command);
    });
    const startup = useWorkbenchStore.getState().bootstrap();
    await waitFor(() => expect(useWorkbenchStore.getState().fleet[0]?.rtt_ms).toBe(6));
    expect(useWorkbenchStore.getState().controllerReady).toBe(true);
    expect(useWorkbenchStore.getState().ready).toBe(false);
    reply({ ...initialMockBootstrap, fleet: [] });
    await startup;
    expect(useWorkbenchStore.getState().ready).toBe(true);
    expect(useWorkbenchStore.getState().fleet[0].display_name).toBe('Refreshed');
    expect(useWorkbenchStore.getState().runningAppIds).toEqual({ lab: 5 });
  });
  it('renders an actionable UdpBlocked fallback control in ControllerNetworkCard and activates TCP/WSS Force-Relay', async () => {
    const commit = vi.fn(async (_patch: Record<string, unknown>) => {});
    const prev = useWorkbenchStore.getState();
    const tcpRelay = 'tcp://relay.example:11010';
    useWorkbenchStore.setState({
      natDiagnostics: {
        nat_tier_code: 6,
        nat_tier_label: 'Tier 6',
        detected_port_stride: 0,
        punch_strategy: 'TCP/WSS relay',
        upnp_pcp_status: 'none',
        ipv6_global_available: false,
        fallback_recommended: true,
        recommended_transport_mode: 'tcp_ws_only',
      },
      hostConfig: {
        easytier_peers: tcpRelay,
        easytier_server_relay_rules: { [tcpRelay]: true },
      },
      commitScopedConfigPatch: commit,
    });
    render(<ControllerNetworkCard />);
    expect(await screen.findByText(/可能阻断了 UDP/)).toBeInTheDocument();
    const fallbackBtn = screen.getByRole('button', { name: '一键启用 TCP / WSS 强制中转' });
    fireEvent.click(fallbackBtn);
    await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
    expect(commit.mock.calls[0][0]).toMatchObject({
      easytier_transport_policy: 'force_relay',
      easytier_relay_transport_mode: 'tcp_ws_only',
      easytier_need_p2p: false,
      easytier_sym_hole_punching: false,
      easytier_p2p_only: false,
      easytier_enable_relay: true,
    });
    cleanup();
    useWorkbenchStore.setState(prev, true);
  });
});
