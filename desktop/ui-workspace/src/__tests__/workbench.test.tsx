import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '@/App';
import { tr } from '@/i18n';
import {
  DEFAULT_EASYTIER_LISTENER_PORT,
  DEFAULT_VSP_QUIC_PORT,
  MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES,
  VSP_CONNECT_ERR_SECURITY_PIN_REJECTED,
  VSP_CONNECT_ERR_SELF_LOOPBACK,
  VSP_PERM_RESERVED,
  VSP_PERM_ALL_DEFAULT,
  WEAK_NET_MIGRATION_PROBE_BYTES,
} from '@/generated/vspConstants';
import { validateEasyTierUrisLocal } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

async function openView(name: string | RegExp) {
  fireEvent.click(screen.getByRole('button', { name }));
  // Await the lazy view's module before asserting its controls and effects.
  await act(() => vi.dynamicImportSettled());
}

describe('VV Remote theme and multi-DPI workbench', () => {
  beforeEach(() => {
    localStorage.clear();
    useWorkbenchStore.setState({
      activeSection: 'controller',
      fleetViewMode: 'cards',
      deviceSubView: { mode: 'none', deviceId: null },
      dirtyConfigPatch: {},
      theme: 'system',
      uiScale: 'auto',
      sidebarCollapsed: false,
    });
  });

  it('maintains compile-time SSOT parity with Rust vibe-quic-core and C++23 Vibepollo', () => {
    expect(DEFAULT_VSP_QUIC_PORT).toBe(47999);
    expect(DEFAULT_EASYTIER_LISTENER_PORT).toBe(11010);
    expect(WEAK_NET_MIGRATION_PROBE_BYTES).toBe(376);
    expect(
      3 * (WEAK_NET_MIGRATION_PROBE_BYTES + MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES),
    ).toBeGreaterThanOrEqual(1200);
    expect(VSP_PERM_ALL_DEFAULT).toBe(0x1bf);
    expect(VSP_PERM_ALL_DEFAULT & VSP_PERM_RESERVED).toBe(0);
    expect(VSP_CONNECT_ERR_SECURITY_PIN_REJECTED).toBe(-403);
    expect(VSP_CONNECT_ERR_SELF_LOOPBACK).toBe(-409);
  });

  it('excludes self-host from Remote Control, has no duplicate webview close button, and opens App & Transfer subviews', async () => {
    render(<App />);
    await act(() => vi.dynamicImportSettled());
    await waitFor(() => {
      expect(screen.getByText('RTX-4090 渲染工作站')).toBeInTheDocument();
    });
    expect(screen.getByText('VV远程')).toBeInTheDocument();
    expect(document.querySelector('aside img[src="/vv-remote.svg"]')).toBeInTheDocument();
    expect(screen.queryByText(/Studio-PC \(本机\)/)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '关闭窗口' })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: '紧凑视图' }));
    expect(screen.getByText('3 台在线')).toBeInTheDocument();
    expect(screen.getAllByRole('article')).toHaveLength(3);
    expect(screen.getByRole('article', { name: 'Arch Linux 计算节点' })).toBeInTheDocument();
    expect(screen.queryByText(/15 fps 巡检|15 FPS preview/i)).not.toBeInTheDocument();
    expect(document.querySelector('.aspect-video')).toBeNull();
    expect(screen.getByRole('button', { name: '设备串流设置 RTX-4090 渲染工作站' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '文件与剪贴板 RTX-4090 渲染工作站' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '应用列表 RTX-4090 渲染工作站' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '生成快捷方式 RTX-4090 渲染工作站' })).toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: '桌面直连' })).toHaveLength(2);
    expect(screen.getByRole('button', { name: '密钥配对' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '卡片视图' }));

    await openView('应用列表 RTX-4090 渲染工作站');
    await waitFor(() => {
      expect(screen.getByText(/应用列表 · RTX-4090 渲染工作站/)).toBeInTheDocument();
      expect(screen.getByText('Unreal Engine 5.5')).toBeInTheDocument();
    });
    fireEvent.click(screen.getByRole('button', { name: /返回设备/ }));

    await openView('文件与剪贴板 RTX-4090 渲染工作站');
    await waitFor(() => {
      expect(screen.getByText(/文件与剪贴板 · RTX-4090 渲染工作站/)).toBeInTheDocument();
      expect(screen.getByText('文件传输')).toBeInTheDocument();
    });

    // Send-text modal supports Ctrl+Enter quick commit and Escape dismissal
    fireEvent.click(screen.getByRole('button', { name: /发送文本至远程光标/ }));
    expect(screen.getByRole('dialog', { name: '发送文本至远程光标' })).toBeInTheDocument();
    const textarea = screen.getByPlaceholderText(/Ctrl\+Enter 快速发送/);
    fireEvent.change(textarea, { target: { value: '你好 VV远程 4K' } });
    fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true });
    await waitFor(() => {
      expect(screen.queryByRole('dialog', { name: '发送文本至远程光标' })).not.toBeInTheDocument();
      expect(screen.getByText(/已发送文本至远程光标/)).toBeInTheDocument();
    });

    // Wake-on-LAN trigger inside DeviceTransferView
    fireEvent.click(screen.getByRole('button', { name: '发送唤醒包' }));
    await waitFor(() => {
      expect(screen.getByText(/远程唤醒信号/)).toBeInTheDocument();
    });

    fireEvent.click(screen.getByRole('button', { name: /返回设备/ }));

    await openView(/^本机（被控）/);
    await waitFor(() => {
      expect(screen.getByText('允许远程连接本机')).toBeInTheDocument();
    });
  });

  it('supports dark/light theme toggle, DPI UI scaling factor, CPace QR pairing, and Vibepollo search', async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByText('RTX-4090 渲染工作站')).toBeInTheDocument());

    const themeBtn = screen.getByRole('button', { name: '主题' });
    expect(themeBtn).toHaveAttribute('data-theme-choice', 'system');
    expect(localStorage.getItem('vvremote-theme')).toBeNull();
    fireEvent.click(themeBtn);
    expect(screen.getAllByRole('menuitemradio')).toHaveLength(3);
    expect(screen.getByRole('menuitemradio', {name:'跟随系统'})).toHaveAttribute('aria-checked', 'true');
    fireEvent.click(screen.getByRole('menuitemradio', {name:'浅色'}));
    expect(document.documentElement.classList.contains('dark')).toBe(false);
    expect(themeBtn).toHaveAttribute('data-theme-choice', 'light');
    fireEvent.click(themeBtn);
    fireEvent.click(screen.getByRole('menuitemradio', {name:'深色'}));
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    expect(themeBtn).toHaveAttribute('data-theme-choice', 'dark');
    fireEvent.keyDown(themeBtn, { key: 'ArrowDown' });
    fireEvent.keyDown(document.activeElement!, { key: 'Home' });
    expect(screen.getByRole('menuitemradio', {name:'跟随系统'})).toHaveFocus();
    fireEvent.click(screen.getByRole('menuitemradio', {name:'跟随系统'}));
    expect(localStorage.getItem('vvremote-theme')).toBe('system');
    expect(themeBtn).toHaveFocus();

    // Non-LAN unpaired device (`中继 · 需配对`) must hide PIN 配对 and show only 密钥配对
    expect(screen.queryByRole('button', { name: 'PIN 配对' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '密钥配对' })).toBeInTheDocument();

    await openView(/^本机（被控）/);
    await waitFor(() => expect(screen.getByText('设备配对')).toBeInTheDocument());
    fireEvent.click(screen.getByRole('button', { name: '生成二维码' }));
    await waitFor(() => {
      expect(screen.getByRole('button', { name: '刷新二维码' })).toBeInTheDocument();
      expect(screen.getByLabelText('配对二维码')).toBeInTheDocument();
      expect(screen.getByRole('button', { name: '复制配对密钥' })).toBeInTheDocument();
      expect(screen.getByText(/剩余 \d+s/)).toBeInTheDocument();
    });

    // Host accepts 6-digit controller PIN input
    const pinInput = screen.getByLabelText('输入 PIN 码');
    fireEvent.change(pinInput, { target: { value: '482915' } });
    fireEvent.click(screen.getByRole('button', { name: '确认' }));
    await waitFor(() => {
      expect(screen.getByText(/已提交 PIN/)).toBeInTheDocument();
      expect(screen.queryByText(/482 915/)).not.toBeInTheDocument();
    });

    await openView(/^系统设置/);
    await waitFor(() => expect(screen.getByLabelText('界面缩放')).toBeInTheDocument());

    fireEvent.change(screen.getByLabelText('界面缩放'), { target: { value: '1.25' } });
    expect(document.documentElement.style.getPropertyValue('--vd-ui-scale')).toBe('1.25');

    fireEvent.click(screen.getByRole('tab', { name: tr('settings.tabAdvanced') }));
    const searchBox = screen.getByRole('textbox', { name: tr('advanced.search') });
    fireEvent.change(searchBox, { target: { value: 'NVENC' } });
    expect(screen.getByRole('combobox', { name: tr('encoder.nvencPreset') })).toBeInTheDocument();
  });

  it('isolates Mesh modal draft edits on Escape/cancel and validates 8-scheme EasyTier URIs', async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByText('RTX-4090 渲染工作站')).toBeInTheDocument());

    await openView(/^网络与诊断/);
    await waitFor(() => expect(screen.getByText('设备连接延迟')).toBeInTheDocument());
    expect(screen.getByRole('region', { name: '串流性能' })).toHaveTextContent('7.6%');
    expect(screen.getByText('20.3 fps')).toBeInTheDocument();
    expect(screen.getByText('已预留 20% 帧间隔')).toBeInTheDocument();
    expect(screen.queryByText('画面总延迟')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /加入\/新建组网/ }));
    expect(screen.getByRole('dialog', { name: '添加或加入组网' })).toBeInTheDocument();

    expect(screen.getByText('EasyTier 组网服务器')).toBeInTheDocument();
    expect(screen.getByRole('switch', { name: '使用 VV远程官方服务器' })).toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: '添加服务器' }));
    const peerInputs = screen.getAllByLabelText('EasyTier 服务器地址');
    fireEvent.change(peerInputs[0], { target: { value: 'tcp://temp.draft.host:11010' } });
    // Global store must remain clean while editing draft inside modal
    expect(Object.keys(useWorkbenchStore.getState().dirtyConfigPatch)).toHaveLength(0);

    // Escape cancels just the server draft, then dismisses the mesh editor.
    fireEvent.keyDown(window, { key: 'Escape' });
    await screen.findByRole('dialog', { name: '添加或加入组网' });
    expect(screen.queryByText('tcp://temp.draft.host:11010')).not.toBeInTheDocument();
    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => {
      expect(screen.queryByRole('dialog', { name: '添加或加入组网' })).not.toBeInTheDocument();
    });
    expect(Object.keys(useWorkbenchStore.getState().dirtyConfigPatch)).toHaveLength(0);

    const res = validateEasyTierUrisLocal(
      'tcp://public.easytier.top:11010, wss://node.vibe.io, txt://discover.vibe.io, tcp://127.0.0.1:11010, udp://198.19.254.2:11010, udp://[fd56:5350:0100::9]:11010, gopher://bad.host',
    );
    expect(res.valid_uris).toEqual([
      'tcp://public.easytier.top:11010',
      'wss://node.vibe.io:443',
      'txt://discover.vibe.io',
    ]);
    expect(res.stripped_loopback_or_synthetic).toHaveLength(3);
    expect(res.rejected_entries).toEqual(['gopher://bad.host']);
  });

  it('prompts for missing virtual audio card in Host Settings and requires explicit user confirmation before Valve CDN download', async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByText('RTX-4090 渲染工作站')).toBeInTheDocument());

    await openView(/^本机（被控）/);
    await waitFor(() => expect(screen.getByText('虚拟声卡')).toBeInTheDocument());
    expect(screen.getByText('未安装')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /安装虚拟声卡/ }));
    const dlg = screen.getByRole('dialog', { name: '下载并安装虚拟声卡' });
    expect(dlg).toHaveTextContent('cdn.akamai.steamstatic.com');
    expect(dlg).toHaveTextContent('Valve Corporation');

    // Cancelling must NOT trigger installation
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    expect(screen.queryByRole('dialog', { name: '下载并安装虚拟声卡' })).not.toBeInTheDocument();
    expect(useWorkbenchStore.getState().hostAudioDriver?.virtual_sink_installed).toBe(false);

    // Explicit user confirmation triggers Valve CDN download & marks virtual sink ready
    fireEvent.click(screen.getByRole('button', { name: /安装虚拟声卡/ }));
    fireEvent.click(screen.getByRole('button', { name: '确认下载并安装' }));
    await waitFor(() => {
      expect(screen.queryByRole('dialog', { name: '下载并安装虚拟声卡' })).not.toBeInTheDocument();
      expect(screen.getByText('已就绪')).toBeInTheDocument();
      expect(screen.getByText(/已识别 Steam Streaming Speakers/)).toBeInTheDocument();
    });
    expect(useWorkbenchStore.getState().hostAudioDriver?.virtual_sink_installed).toBe(true);
  });
});
