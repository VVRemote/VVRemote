import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { App } from '@/App';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { formatBytesLabel, remoteChild } from '@/features/controller/RemoteFilePicker';
import { applyThemeToDom } from '@/store/workbenchTypes';
import { pendingPreferences } from '@/store/controllerPreferences';

describe('controller parity', () => {
  it('keeps native form controls and the saved workbench theme in agreement', () => {
    for (const theme of ['light', 'dark'] as const) {
      applyThemeToDom(theme);
      expect(document.documentElement.style.colorScheme).toBe(theme);
      expect(document.documentElement.classList.contains('dark')).toBe(theme === 'dark');
      expect(localStorage.getItem('vvremote-theme')).toBe(theme);
    }
  });
  it('joins paths using the remote OS and rejects unsafe child names', () => {
    expect(remoteChild('D:\\', '录屏')).toBe('D:\\录屏');
    expect(remoteChild('/home/desk/', 'Downloads')).toBe('/home/desk/Downloads');
    expect(remoteChild('/', 'home')).toBe('/home');
    expect(remoteChild('/home', '..')).toBe('');
    expect(remoteChild('/home', 'a/b')).toBe('');
    expect(formatBytesLabel(0)).toBe('0 B');
  });
  it('opens remote quick locations without starting a video session', async () => {
    useWorkbenchStore.setState({ activeSection: 'controller', fleetViewMode: 'cards', deviceSubView: { mode: 'none', deviceId: null } });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: '文件与剪贴板 RTX-4090 渲染工作站' }));
    fireEvent.click(await screen.findByRole('button', { name: '获取文件' }));
    fireEvent.click(await screen.findByRole('button', { name: /^下载 / }));
    expect(await screen.findByText('此文件夹为空')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '上一级' }));
    expect(await screen.findByRole('button', { name: /^文档 / })).toBeInTheDocument();
  });
  it.each([
    ['linux', '保持 Linux 桌面不变'],
    ['macos', '共享 Mac 主显示器'],
  ])('does not offer Windows display modes on %s or silently disable an existing privacy request', async (os, caption) => {
    useWorkbenchStore.setState({ activeSection: 'controller', deviceSubView: { mode: 'none', deviceId: null }, settingsTarget: null });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: '设备串流设置 RTX-4090 渲染工作站' }));
    const { fleet, settingsTarget: key, devicePresets } = useWorkbenchStore.getState();
    if (!key) throw new Error('No selected device');
    act(() =>
      useWorkbenchStore.setState({
        fleet: fleet.map((d) => ({ ...d, os_family: os })),
        devicePresets: { ...devicePresets, [key]: { ...devicePresets[key], privacyScreen: true, privacyCurtain: false } },
      }),
    );
    expect(await screen.findByText(caption)).toBeVisible();
    if (os === 'macos') {
      expect(screen.getByRole('switch', { name: 'HDR 高动态范围' })).toBeDisabled();
      expect(screen.getByRole('switch', { name: '手柄输入' })).toBeDisabled();
    }
    expect(screen.getByRole('switch', { name: '隐私屏' })).toBeEnabled();
    expect(screen.getByRole('switch', { name: '作为副屏' })).toBeDisabled();
    fireEvent.click(screen.getByRole('switch', { name: '隐私屏' }));
    await act(async () => {
      await pendingPreferences();
    });
    expect(screen.getByRole('switch', { name: '隐私屏' })).toBeDisabled();
    expect(screen.getByRole('switch', { name: '隐私幕布' })).toBeDisabled();
  });
});
