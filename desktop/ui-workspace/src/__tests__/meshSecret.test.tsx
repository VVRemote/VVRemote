import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { JoinMeshNetworkModal } from '@/features/network/JoinMeshNetworkModal';
import { validateEasyTierUrisLocal } from '@/lib/tauriBridge';
import { DEFAULT_EASYTIER_BOOTSTRAP_PEER as seed } from '@/generated/vspConstants';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const before = useWorkbenchStore.getState();
const props = { initialMeshName: 'room', initialPeers: 'wss://test.invalid:4443', onClose: vi.fn() };
afterEach(() => {
  cleanup();
  useWorkbenchStore.setState(before, true);
});

it('shows the saved secret on demand and discards an unsaved draft on close', () => {
  useWorkbenchStore.setState({ hostConfig: { easytier_network_secret: 'sample+phrase' } });
  const { rerender } = render(<JoinMeshNetworkModal open {...props} />);
  const field = screen.getByLabelText('组网密码（选填）');
  expect(field).toHaveAttribute('type', 'password');
  expect(field).toHaveValue('sample+phrase');
  fireEvent.click(screen.getByRole('button', { name: '显示组网密码' }));
  expect(field).toHaveAttribute('type', 'text');
  fireEvent.change(field, { target: { value: 'typed' } });
  act(() => useWorkbenchStore.setState({ hostConfig: { easytier_network_secret: 'sample+phrase' } }));
  expect(field).toHaveValue('typed');
  fireEvent.click(screen.getByRole('button', { name: '隐藏组网密码' }));
  expect(field).toHaveAttribute('type', 'password');
  fireEvent.click(screen.getByRole('button', { name: '显示组网密码' }));
  rerender(<JoinMeshNetworkModal open={false} {...props} />);
  rerender(<JoinMeshNetworkModal open {...props} />);
  expect(screen.getByLabelText('组网密码（选填）')).toHaveAttribute('type', 'password');
  expect(screen.getByLabelText('组网密码（选填）')).toHaveValue('sample+phrase');
});

it('does not include an untouched secret in the config patch after revealing it', async () => {
  const commit = vi.fn(async (_patch: Record<string, unknown>) => {});
  useWorkbenchStore.setState({
    hostConfig: { easytier_network_secret: 'sample+phrase' },
    validateBootstrapUris: async (raw) => validateEasyTierUrisLocal(raw),
    commitScopedConfigPatch: commit,
  });
  render(<JoinMeshNetworkModal open {...props} />);
  fireEvent.click(screen.getByRole('button', { name: '显示组网密码' }));
  fireEvent.click(screen.getByRole('button', { name: '加入组网' }));
  await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
  expect(commit.mock.calls[0][0]).not.toHaveProperty('easytier_network_secret');
});

it('starts with the official direct-only server and prevents stale relay grants', async () => {
  const commit = vi.fn(async (_patch: Record<string, unknown>) => {});
  useWorkbenchStore.setState({
    hostConfig: { easytier_need_p2p: false, easytier_server_relay_rules: { [seed]: true } },
    validateBootstrapUris: async (raw) => validateEasyTierUrisLocal(raw),
    commitScopedConfigPatch: commit,
  });
  render(<JoinMeshNetworkModal open {...props} initialPeers="" />);
  expect(screen.queryByLabelText('EasyTier 服务器地址')).not.toBeInTheDocument();
  expect(screen.queryByRole('button', {name: '移除服务器'})).not.toBeInTheDocument();
  expect(screen.getByText(seed)).toBeInTheDocument();
  expect(screen.getByText('默认（不支持中转）')).toBeInTheDocument();
  expect(screen.getByRole('img', {name:'官方服务器'})).toBeInTheDocument();
  expect(screen.getByRole('switch', {name: '使用 VV远程官方服务器'})).toBeChecked();
  expect(screen.queryByLabelText('允许中转')).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: '加入组网' }));
  await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
  expect(commit.mock.calls[0][0]).toMatchObject({
    easytier_peers: seed, easytier_need_p2p: true, easytier_p2p_only: true,
    easytier_enable_relay: false, easytier_server_relay_rules: { [seed]: false },
  });
});

it('keeps the built-in node switched off and does not silently rejoin on reopen', async () => {
  const commit = vi.fn(async (_patch: Record<string, unknown>) => {});
  useWorkbenchStore.setState({hostConfig: {easytier_peers: seed}, commitScopedConfigPatch: commit});
  const {rerender} = render(<JoinMeshNetworkModal open {...props} initialPeers={seed} />);
  const switchLabel = '使用 VV远程官方服务器';
  fireEvent.click(screen.getByRole('switch', {name: switchLabel}));
  expect(screen.getByRole('switch', {name: switchLabel})).not.toBeChecked();
  expect(screen.queryByLabelText('允许中转')).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', {name: '保存并关闭组网'}));
  await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
  const patch = commit.mock.calls[0][0];
  expect(patch).toMatchObject({easytier_enabled: false, easytier_peers: '', easytier_enable_relay: false});
  expect(patch).not.toHaveProperty('easytier_network_secret');
  rerender(<JoinMeshNetworkModal open={false} {...props} initialPeers="" />);
  act(() => useWorkbenchStore.setState({hostConfig: patch}));
  rerender(<JoinMeshNetworkModal open {...props} initialPeers="" />);
  expect(screen.getByRole('switch', {name: switchLabel})).not.toBeChecked();
});

it('rejects an official alias in a custom row and preserves independent relay rules', async () => {
  const custom = 'udp://other.example:11010';
  const commit = vi.fn(async (_patch: Record<string, unknown>) => {});
  useWorkbenchStore.setState({
    hostConfig: {easytier_peers: seed},
    validateBootstrapUris: async (raw) => validateEasyTierUrisLocal(raw),
    commitScopedConfigPatch: commit,
  });
  render(<JoinMeshNetworkModal open {...props} initialPeers={seed} />);
  fireEvent.click(screen.getByRole('button', { name: '添加服务器' }));
  const input = screen.getByLabelText('EasyTier 服务器地址');
  fireEvent.change(input, {target:{value: seed.replace('udp://','tcp://').toUpperCase()}});
  expect(screen.queryByLabelText('允许中转')).not.toBeInTheDocument();
  expect(screen.getByRole('button', { name: '保存' })).toBeDisabled();
  fireEvent.change(input, {target:{value: custom}});
  expect(screen.getByLabelText('允许中转')).not.toBeChecked();
  fireEvent.click(screen.getByLabelText('允许中转'));
  fireEvent.click(screen.getByRole('button', {name:'保存'}));
  expect(screen.queryByLabelText('允许中转')).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: '加入组网' }));
  await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
  expect(commit.mock.calls[0][0]).toMatchObject({
    easytier_peers: seed + ', ' + custom,
    easytier_server_relay_rules: { [seed]: false, [custom]: true },
  });
});

it('keeps a disabled server in the catalog and excludes its relay grant and invite address', async () => {
  const custom = 'udp://edge.example:11010';
  const commit = vi.fn(async (_patch: Record<string,unknown>)=>{});
  useWorkbenchStore.setState({
    hostConfig: {easytier_peers: seed+', '+custom, easytier_server_relay_rules: {[custom]:true}},
    validateBootstrapUris: async raw=>validateEasyTierUrisLocal(raw),
    commitScopedConfigPatch: commit,
  });
  const form = render(<JoinMeshNetworkModal open {...props} initialPeers={seed+', '+custom}/>);
  fireEvent.click(screen.getByRole('button',{name:'编辑 '+custom}));
  fireEvent.change(screen.getByLabelText('服务器名称（选填）'),{target:{value:'备用节点'}});
  fireEvent.click(screen.getByRole('button',{name:'保存'}));
  fireEvent.click(screen.getByRole('switch',{name:'启用 备用节点'}));
  fireEvent.click(screen.getByRole('button',{name:'加入组网'}));
  await waitFor(()=>expect(commit).toHaveBeenCalledTimes(1));
  const patch = commit.mock.calls[0][0];
  expect(patch).toMatchObject({easytier_enabled:true, easytier_peers:seed, easytier_p2p_only:true,
    easytier_enable_relay:false, easytier_server_relay_rules:{[seed]:false},
    easytier_saved_servers:[{uri:custom,enabled:false,name:'备用节点',allowRelay:true}]});
  expect(patch.easytier_server_relay_rules).not.toHaveProperty(custom);
  form.unmount();
  useWorkbenchStore.setState({hostConfig:patch});
  render(<JoinMeshNetworkModal open {...props} initialPeers={seed}/>);
  expect(screen.getByRole('switch',{name:'启用 备用节点'})).not.toBeChecked();
  fireEvent.click(screen.getByRole('switch',{name:'启用 备用节点'}));
  fireEvent.click(screen.getByRole('button',{name:'加入组网'}));
  await waitFor(()=>expect(commit).toHaveBeenCalledTimes(2));
  expect(commit.mock.calls[1][0]).toMatchObject({easytier_peers:seed+', '+custom, easytier_server_relay_rules:{[custom]:true}});
});

it('uses individual, live server latencies and does not restart the mesh when only renaming a node', async () => {
  const a = 'udp://a.example:11010';
  const b = 'tcp://b.example:11010';
  const peers = a + ', ' + b;
  const commit = vi.fn(async (_: Record<string,unknown>) => {});
  useWorkbenchStore.setState({
    hostConfig:{easytier_peers: peers, easytier_enabled: false},
    hostDiagnostics: {udp_quic_listening:true, quic_bound_port:47999, lan_ip:'', mapped_wan_endpoint:'',
      hw_encoder:'', capture_backend:'', download_dir:'', received_files:[],
      easytier_running:true, easytier_server_rtt_us:{[a]:6310,[b]:20790}},
    commitScopedConfigPatch:commit,
  });
  render(<JoinMeshNetworkModal open {...props} initialPeers={peers}/>);
  expect(screen.getByText('已连接 · 6.3 ms')).toBeInTheDocument();
  expect(screen.getByText('已连接 · 20.8 ms')).toBeInTheDocument();
  fireEvent.click(screen.getByRole('button',{name:'编辑 '+a}));
  fireEvent.change(screen.getByLabelText('服务器名称（选填）'),{target:{value:'server A'}});
  fireEvent.click(screen.getByRole('button',{name:'保存'}));
  fireEvent.click(screen.getByRole('button',{name:'加入组网'}));
  await waitFor(()=>expect(commit).toHaveBeenCalledTimes(1));
  expect(Object.keys(commit.mock.calls[0][0])).toEqual(['easytier_saved_servers']);
});

it.each([false, true])('edits a disabled server’s saved relay setting from %s without activating it', async initial => {
  const uri = 'udp://backup.example:11010';
  const saved = {id:'backup', name:'备用', uri, enabled:false, allowRelay:initial};
  const config = {easytier_peers:seed, easytier_saved_servers:[saved], easytier_server_relay_rules:{[seed]:false}};
  const commit = vi.fn(async (_patch: Record<string,unknown>)=>{});
  useWorkbenchStore.setState({
    hostConfig:config, commitScopedConfigPatch:commit,
    validateBootstrapUris:async raw=>validateEasyTierUrisLocal(raw),
  });
  const form = render(<JoinMeshNetworkModal open {...props} initialPeers={seed}/>);
  fireEvent.click(screen.getByRole('button',{name:'编辑 备用'}));
  const relay = screen.getByRole('switch',{name:'允许中转'});
  expect(relay).toBeEnabled();
  expect(relay).toHaveAttribute('aria-checked', String(initial));
  fireEvent.click(relay);
  fireEvent.click(screen.getByRole('button',{name:'保存'}));
  expect(screen.getByRole('switch',{name:'启用 备用'})).not.toBeChecked();
  fireEvent.click(screen.getByRole('button',{name:'加入组网'}));
  await waitFor(()=>expect(commit).toHaveBeenCalledTimes(1));
  const patch = commit.mock.calls[0][0];
  expect(patch).toEqual({easytier_saved_servers:[{...saved,allowRelay:!initial}]});
  form.unmount();
  useWorkbenchStore.setState({hostConfig:{...config,...patch}});
  render(<JoinMeshNetworkModal open {...props} initialPeers={seed}/>);
  fireEvent.click(screen.getByRole('switch',{name:'启用 备用'}));
  fireEvent.click(screen.getByRole('button',{name:'加入组网'}));
  await waitFor(()=>expect(commit).toHaveBeenCalledTimes(2));
  expect(commit.mock.calls[1][0]).toMatchObject({
    easytier_peers:seed+', '+uri, easytier_enable_relay:!initial, easytier_p2p_only:initial,
    easytier_server_relay_rules:{[seed]:false,[uri]:!initial},
  });
});

it('matches default-port wss latency, mixed-case 1.0.2 relay rules, and wss/user@ official aliases', async () => {
  const wss = 'wss://Relay.Example.com:443';
  const normWss = 'wss://relay.example.com:443';
  const commit = vi.fn(async (_patch: Record<string,unknown>)=>{});
  useWorkbenchStore.setState({
    hostConfig:{
      easytier_peers: seed + ', ' + wss,
      easytier_server_relay_rules:{ [wss]: true },
    },
    hostDiagnostics:{
      udp_quic_listening:true, quic_bound_port:47999, lan_ip:'', mapped_wan_endpoint:'',
      hw_encoder:'', capture_backend:'', download_dir:'', received_files:[],
      easytier_running:true, easytier_server_rtt_us:{ 'wss://relay.example.com': 12400 },
    },
    validateBootstrapUris: async raw => validateEasyTierUrisLocal(raw),
    commitScopedConfigPatch: commit,
  });
  render(<JoinMeshNetworkModal open {...props} initialPeers={seed + ', ' + wss}/>);
  expect(screen.getByText('已连接 · 12.4 ms')).toBeInTheDocument();
  fireEvent.click(screen.getByRole('button',{name:'编辑 '+wss}));
  expect(screen.getByRole('switch',{name:'允许中转'})).toHaveAttribute('aria-checked', 'true');
  fireEvent.click(screen.getByRole('button',{name:'取消'}));
  fireEvent.click(screen.getByRole('button',{name:'添加服务器'}));
  const input = screen.getByLabelText('EasyTier 服务器地址');
  const seedHost = seed.replace(/^\w+:\/\//, '');
  for (const alias of [`wss://${seedHost}`, `udp://user@${seedHost}`]) {
    fireEvent.change(input, {target:{value: alias}});
    expect(screen.queryByLabelText('允许中转')).not.toBeInTheDocument();
    expect(screen.getByRole('button',{name:'保存'})).toBeDisabled();
  }
  fireEvent.click(screen.getByRole('button',{name:'取消'}));
  fireEvent.click(screen.getByRole('button',{name:'加入组网'}));
  await waitFor(()=>expect(commit).toHaveBeenCalledTimes(1));
  expect(commit.mock.calls[0][0]).toMatchObject({
    easytier_server_relay_rules: { [seed]: false, [normWss]: true },
  });
});

it('validates 64-lowercase-hex server_pubkey_hex and imports encrypted bundles with allowRelay=false', async () => {
  const validKey = '0123456789abcdef'.repeat(4);
  const custom = 'wss://pinned.example:4443';
  const commit = vi.fn(async (_patch: Record<string, unknown>) => {});
  useWorkbenchStore.setState({
    hostConfig: { easytier_peers: seed },
    validateBootstrapUris: async raw => validateEasyTierUrisLocal(raw),
    commitScopedConfigPatch: commit,
  });
  render(<JoinMeshNetworkModal open {...props} initialPeers={seed} />);
  fireEvent.click(screen.getByRole('button', { name: '添加服务器' }));
  fireEvent.change(screen.getByLabelText('EasyTier 服务器地址'), { target: { value: custom } });
  const keyInput = screen.getByLabelText('服务器 Ed25519 公钥（选填）');
  fireEvent.change(keyInput, { target: { value: 'NOT-VALID-HEX' } });
  expect(screen.getByRole('button', { name: '保存' })).toBeDisabled();
  fireEvent.change(keyInput, { target: { value: validKey } });
  expect(screen.getByRole('button', { name: '保存' })).toBeEnabled();
  fireEvent.click(screen.getByRole('button', { name: '保存' }));
  expect(screen.getByRole('img', { name: '已固定 Ed25519 公钥' })).toBeInTheDocument();

  // Import canonical encrypted bundle and verify allowRelay stays false
  const rustVector =
    'vsp-relay://enc1/AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHKGBjJIP53e4-M6gfCtMT8TUD-1apjqLi3h1NxFsWKPa5mncDFltYqEJ-tSljqrP5iuPpmRC53soDZfMgp9emTkmGG8Tp_O7UX4aF_c0CzvVQZ6Lwl7AQ6Wzzn2nyna-BFYsR-J1ci_ZafGyNVhbbjCcIb2D-u7pOVJ9rMvgwfWNUmOx8XTzLdGLSVoDo5FYeUZYd7NscK6jjy5P5CNt8i_aAnj7stG6NZNVDGDhMYWM_RjDMf8jYFmPIk3dnQWgAMoA8H6137ulKo9OKLiFCtBnaBMZhUK4cpRw1VL_7P6aD13tK-fT13DD288KcrgiCVDrSa8A11pAmx1y3n9JM5whVQ_X2s5uU4fgfp6PW_-8vxS8FpI2nTNgbAMXobVV0gLYB-UDWM5CTShqGJnVj9Vt5y13_VySq5U_';
  fireEvent.click(screen.getByRole('button', { name: '导入配置包' }));
  fireEvent.change(screen.getByLabelText('加密配置包'), { target: { value: rustVector } });
  fireEvent.change(screen.getByLabelText('分享口令'), { target: { value: 'K7M9-P2Q4-R8T6' } });
  const importButtons = screen.getAllByRole('button', { name: '导入配置包' });
  fireEvent.click(importButtons[importButtons.length - 1]);
  await waitFor(() => expect(screen.getByText('Self-Hosted Relay')).toBeInTheDocument());

  fireEvent.click(screen.getByRole('button', { name: '加入组网' }));
  await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
  const patch = commit.mock.calls[0][0];
  expect(patch.easytier_enable_relay).toBe(false);
  expect(patch.easytier_p2p_only).toBe(true);
  expect(patch.easytier_network_name).toBe('studio room');
  expect(patch.easytier_network_secret).toBe('A+B &#=s3cr3t');
  const saved = patch.easytier_saved_servers as Array<Record<string, unknown>>;
  expect(saved.find(s => s.uri === 'wss://relay.example:4443')).toMatchObject({
    name: 'Self-Hosted Relay',
    uri: 'wss://relay.example:4443',
    enabled: true,
    allowRelay: false,
    serverPubkeyHex: validKey,
  });
});

it('validates TCP/WSS relay availability before saving tcp_ws_only and saves Force-Relay', async () => {
  const udpRelay = 'udp://udp-only.example:11010';
  const wssRelay = 'wss://relay.example:443';
  const commit = vi.fn(async (_patch: Record<string, unknown>) => {});
  useWorkbenchStore.setState({
    hostConfig: {
      easytier_peers: udpRelay,
      easytier_server_relay_rules: { [udpRelay]: true },
    },
    validateBootstrapUris: async raw => validateEasyTierUrisLocal(raw),
    commitScopedConfigPatch: commit,
  });
  const form = render(<JoinMeshNetworkModal open {...props} initialPeers={udpRelay} />);
  fireEvent.click(screen.getByRole('switch', { name: '仅使用 TCP / WSS' }));
  expect(screen.getByRole('alert')).toHaveTextContent('tcp://、ws:// 或 wss://');
  expect(screen.getByRole('button', { name: '加入组网' })).toBeDisabled();
  form.unmount();

  useWorkbenchStore.setState({
    hostConfig: {
      easytier_peers: wssRelay,
      easytier_server_relay_rules: { [wssRelay]: true },
    },
    validateBootstrapUris: async raw => validateEasyTierUrisLocal(raw),
    commitScopedConfigPatch: commit,
  });
  render(<JoinMeshNetworkModal open {...props} initialPeers={wssRelay} />);
  fireEvent.change(screen.getByLabelText('传输策略'), { target: { value: 'force_relay' } });
  fireEvent.click(screen.getByRole('switch', { name: '仅使用 TCP / WSS' }));
  expect(screen.getByRole('button', { name: '加入组网' })).toBeEnabled();
  fireEvent.click(screen.getByRole('button', { name: '加入组网' }));
  await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
  expect(commit.mock.calls[0][0]).toMatchObject({
    easytier_transport_policy: 'force_relay',
    easytier_relay_transport_mode: 'tcp_ws_only',
    easytier_need_p2p: false,
    easytier_sym_hole_punching: false,
    easytier_p2p_only: false,
  });
});
