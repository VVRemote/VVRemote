import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';
import { App } from '@/App';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { DEFAULT_STREAM_PRESET, buildStageRequest } from '@/store/workbenchTypes';
import { pendingPreferences } from '@/store/controllerPreferences';
import { switchExperiment } from '@/features/controller/ControllerExperiments';

describe('independent controller settings', () => {
  beforeEach(() => {
    useWorkbenchStore.setState({
      activeSection: 'controller', fleetViewMode: 'cards',
      deviceSubView: { mode: 'none', deviceId: null }, devicePresets: {},
      streamPreset: { ...DEFAULT_STREAM_PRESET }, settingsTarget: null, settingsError: null,
    });
  });
  it('selects a paired PC without changing defaults and limits numeric input', async () => {
    render(<App />);
    const pc = await screen.findByRole('button', { name: '设备串流设置 RTX-4090 渲染工作站' });
    fireEvent.click(pc);
    await screen.findByText('设备串流设置');
    const store = useWorkbenchStore.getState;
    const key = store().settingsTarget!;
    expect(key).toBeTruthy();
    expect(store().activeSection).toBe('controller');
    expect(store().deviceSubView.mode).toBe('settings');
    expect(screen.queryByText('本机文件接收')).toBeNull();
    expect(screen.getByRole('button', { name: '返回设备' })).toBeVisible();
    expect(store().devicePresets[key].autoSyncClipboard).toBe(true);
    const bitrate = screen.getByLabelText('峰值码率（Mbps）');
    fireEvent.change(bitrate, { target: { value: '999' } });
    fireEvent.blur(bitrate);
    expect(store().devicePresets[key].bitrateKbps).toBe(250000);
    expect(store().streamPreset.bitrateKbps).toBe(DEFAULT_STREAM_PRESET.bitrateKbps);
    fireEvent.change(screen.getByLabelText('帧率上限'), { target: { value: '0' } });
    fireEvent.click(screen.getByRole('switch', { name: '双向同步剪贴板' }));
    expect(store().devicePresets[key].autoSyncClipboard).toBe(false);
    expect(store().streamPreset.autoSyncClipboard).toBe(true);
    fireEvent.change(screen.getByLabelText('设置对象'), { target: { value: '' } });
    await screen.findByText('远程控制其他设备默认设置');
    expect(store().activeSection).toBe('settings');
    expect(store().settingsTarget).toBeNull();
    expect(store().deviceSubView.mode).toBe('none');
    expect(screen.getByText('本机文件接收')).toBeVisible();
    fireEvent.change(screen.getByLabelText('帧率上限'), { target: { value: '60' } });
    expect(store().streamPreset.fps).toBe(60);
    expect(store().devicePresets[key].fps).toBe(0);
    await act(async () => { await pendingPreferences(); });
    await waitFor(() => expect(store().settingsError).toBeNull());
  });

  it('keeps codec negotiation separate from the seven experiments', async () => {
    render(<App />);
    await screen.findByText('RTX-4090 渲染工作站');
    fireEvent.click(screen.getByRole('button', { name: /默认 ·/ }));
    fireEvent.click(await screen.findByText(/高级设置 · 性能实验/));
    expect(screen.getAllByRole('switch', { name: /^请求/ })).toHaveLength(7);
    expect(screen.queryByRole('switch', { name: /协商编码/ })).toBeNull();
    expect(screen.getByText('自动（双端协商）')).toBeVisible();
    fireEvent.click(screen.getByRole('switch', { name: /请求多矩形/ }));
    expect(useWorkbenchStore.getState().streamPreset.experimentRequests).toBe(8);
    fireEvent.click(screen.getByRole('switch', { name: /请求固定中心/ }));
    expect(useWorkbenchStore.getState().streamPreset.experimentRequests).toBe(128);
    expect(switchExperiment(128 | 4, 32, true)).toBe(36);
    expect(switchExperiment(104, 128, true)).toBe(128);
    fireEvent.click(screen.getByRole('button', {name: '全部关闭'}));
    await act(async () => { await pendingPreferences(); });
    expect(useWorkbenchStore.getState().streamPreset.experimentRequests).toBe(0);
    expect(useWorkbenchStore.getState().streamPreset.codec).toBe('auto');
  });

  it('uses finite fallback dimensions when waiting for host display info', () => {
    const req = buildStageRequest({ ...DEFAULT_STREAM_PRESET, fps:0, resolution:'host' }, 'local', '', 1);
    expect(req.width).toBeGreaterThan(0);
    expect(req.height).toBeGreaterThan(0);
    expect(req.fps_x100).toBeGreaterThan(0);
  });

  it('locks privacy curtain on and disabled while privacy screen is enabled, restoring original mode when disabled', async () => {
    render(<App />);
    await screen.findByText('RTX-4090 渲染工作站');
    fireEvent.click(screen.getByRole('button', { name: /默认 ·/ }));
    await screen.findByText('远程控制其他设备默认设置');

    const privacyScreenSw = screen.getByRole('switch', { name: '隐私屏' });
    const curtainSw = screen.getByRole('switch', { name: '隐私幕布' });
    const secondary = screen.getByRole('switch', { name: '作为副屏' });
    expect(secondary).toHaveAttribute('aria-checked', 'false');
    fireEvent.click(secondary);
    expect(secondary).toHaveAttribute('aria-checked', 'true');
    expect(privacyScreenSw).toHaveAttribute('aria-checked', 'false');
    expect(curtainSw).toHaveAttribute('aria-checked', 'false');
    expect(curtainSw).not.toBeDisabled();

    fireEvent.click(privacyScreenSw);
    expect(privacyScreenSw).toHaveAttribute('aria-checked', 'true');
    expect(curtainSw).toHaveAttribute('aria-checked', 'true');
    expect(curtainSw).toBeDisabled();
    expect(secondary).toBeDisabled();
    expect(secondary).toHaveAttribute('aria-checked', 'false');
    expect(useWorkbenchStore.getState().streamPreset.asSecondary).toBe(true);
    expect(useWorkbenchStore.getState().streamPreset.privacyScreen).toBe(true);
    expect(useWorkbenchStore.getState().streamPreset.privacyCurtain).toBe(false);

    fireEvent.click(privacyScreenSw);
    expect(privacyScreenSw).toHaveAttribute('aria-checked', 'false');
    expect(secondary).not.toBeDisabled();
    expect(secondary).toHaveAttribute('aria-checked', 'true');
    expect(curtainSw).toHaveAttribute('aria-checked', 'false');
    expect(curtainSw).not.toBeDisabled();
    await act(async () => { await pendingPreferences(); });
  });

  it('switches 3-way audio output mode and locks to controller while privacy screen is enabled', async () => {
    render(<App />);
    await screen.findByText('RTX-4090 渲染工作站');
    fireEvent.click(screen.getByRole('button', { name: /默认 ·/ }));
    await screen.findByText('远程控制其他设备默认设置');

    const ctrlRadio = screen.getByRole('radio', { name: '控制端播放' });
    const hostRadio = screen.getByRole('radio', { name: '受控端播放' });
    const bothRadio = screen.getByRole('radio', { name: '双端同时播放' });
    const privacyScreenSw = screen.getByRole('switch', { name: '隐私屏' });

    expect(ctrlRadio).toHaveAttribute('aria-checked', 'true');
    fireEvent.click(hostRadio);
    expect(useWorkbenchStore.getState().streamPreset.audioOutputMode).toBe('host');
    expect(hostRadio).toHaveAttribute('aria-checked', 'true');

    fireEvent.click(bothRadio);
    expect(useWorkbenchStore.getState().streamPreset.audioOutputMode).toBe('both');
    expect(bothRadio).toHaveAttribute('aria-checked', 'true');

    fireEvent.click(privacyScreenSw);
    expect(ctrlRadio).toHaveAttribute('aria-checked', 'true');
    expect(hostRadio).toBeDisabled();
    expect(bothRadio).toBeDisabled();
    expect(useWorkbenchStore.getState().streamPreset.audioOutputMode).toBe('both');

    fireEvent.click(privacyScreenSw);
    expect(bothRadio).not.toBeDisabled();
    expect(bothRadio).toHaveAttribute('aria-checked', 'true');
    await act(async () => { await pendingPreferences(); });
  });
});
