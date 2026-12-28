import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '@/App';
import { tr } from '@/i18n';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { DEFAULT_STREAM_PRESET, buildStageRequest } from '@/store/workbenchTypes';
import { pendingPreferences, restoreProfiles } from '@/store/controllerPreferences';
import * as bridge from '@/lib/tauriBridge';
import { switchExperiment } from '@/features/controller/ControllerExperiments';

describe('independent controller settings', () => {
  beforeEach(() => {
    useWorkbenchStore.setState({
      activeSection: 'controller', fleetViewMode: 'cards',
      deviceSubView: { mode: 'none', deviceId: null }, devicePresets: {}, deviceOverrides: {},
      streamPreset: { ...DEFAULT_STREAM_PRESET }, settingsTarget: null, settingsError: null,
    });
  });
  it('selects a paired PC without changing defaults and limits numeric input', async () => {
    render(<App />);
    await act(() => vi.dynamicImportSettled());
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
    const bitrate = screen.getByLabelText('峰值码率（1.5–250 Mbps）');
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
    expect(screen.getByRole('tab', { name: '串流默认' })).toHaveAttribute('aria-selected', 'true');
    fireEvent.change(screen.getByLabelText('帧率上限'), { target: { value: '60' } });
    expect(store().streamPreset.fps).toBe(60);
    expect(store().devicePresets[key].fps).toBe(0);
    await act(async () => { await pendingPreferences(); });
    await waitFor(() => expect(store().settingsError).toBeNull());
  });

  it('restores only selected fields across inactive routes and keeps device scaling', async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: '设备串流设置 RTX-4090 渲染工作站' }));
    const state = useWorkbenchStore.getState;
    const key = state().settingsTarget!;
    fireEvent.click(await screen.findByRole('button', { name: '全部跟随默认设置' }));
    expect(screen.getByRole('dialog')).toHaveTextContent('只单独保存');
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '关闭' }));

    act(() => {
      const devicePresets = state().devicePresets;
      useWorkbenchStore.setState({
        devicePresets: { ...devicePresets, [key]: { ...devicePresets[key], physicalScale: 150, virtualScale: 175 } },
      });
      state().updateStreamPreset({ p2pBitrateKbps: 23000, relayFps: 60, experimentRequests: 0 });
      state().editControllerSettings(null);
      state().updateStreamPreset({ fps: 120, p2pBitrateKbps: 23000, experimentRequests: 8 });
      state().updateStreamPreset({ p2pBitrateKbps: 36000, relayFps: 30 });
      state().editControllerSettings(key);
    });
    expect(state().devicePresets[key]).toMatchObject({ fps: 120, p2pBitrateKbps: 23000, relayFps: 60, experimentRequests: 0 });
    fireEvent.click(screen.getByRole('button', { name: '管理自定义项（3）' }));
    const dialog = within(screen.getByRole('dialog'));
    const submit = dialog.getByRole('button', { name: '跟随默认设置' });
    expect(submit).toBeDisabled();
    fireEvent.click(dialog.getByRole('checkbox', { name: /P2P 直连 · 峰值码率/ }));
    fireEvent.click(dialog.getByRole('checkbox', { name: /性能实验/ }));
    fireEvent.click(submit);
    expect(state().devicePresets[key]).toMatchObject({ p2pBitrateKbps: 36000, relayFps: 60, experimentRequests: -1 });
    expect(state().deviceOverrides[key]).toEqual(['relayFps']);
    fireEvent.click(screen.getByRole('button', { name: '管理自定义项（1）' }));
    fireEvent.click(screen.getByRole('button', { name: '全选' }));
    fireEvent.click(screen.getByRole('button', { name: '跟随默认设置' }));
    expect(screen.getByRole('button', { name: '全部跟随默认设置' })).toBeVisible();
    expect(state().devicePresets[key]).toMatchObject({ relayFps: 30, virtualScale: 175, physicalScale: 150 });
    await act(async () => { await pendingPreferences(); });
  });

  it('uses saved override intent after reload and falls back to differences for older profiles', async () => {
    const bootstrap = await bridge.invokeDesktopCommand<bridge.WorkbenchBootstrapPayload>('get_workbench_bootstrap');
    const key = bootstrap.fleet.find(pc => pc.paired && !pc.is_self_host)!.ed25519_pubkey_hex.toLowerCase();
    const defaults = { ...DEFAULT_STREAM_PRESET, fps: 120 as const };
    const device = { ...defaults, bitrateKbps: 24000, experimentRequests: 0, virtualScale: 175 };
    const data = { ...bootstrap, controller_profiles: { devices: { [key]: device }, defaults } };
    const restored = restoreProfiles(data, useWorkbenchStore.getState(), 'downloads');
    expect(restored.deviceOverrides[key]).toEqual(['bitrateKbps', 'experimentRequests']);
    const newer = restoreProfiles({ ...data, controller_profiles: {
      ...data.controller_profiles, overrides: { [key]: ['fps', 'experimentRequests'] },
    } }, useWorkbenchStore.getState(), 'downloads');
    expect(newer.devicePresets[key]).toMatchObject({
      fps: 120, bitrateKbps: defaults.bitrateKbps, experimentRequests: 0, virtualScale: 175,
    });
    expect(newer.deviceOverrides[key]).toEqual(['fps', 'experimentRequests']);
    const removed = restoreProfiles({ ...data, fleet: [] }, useWorkbenchStore.getState(), 'downloads');
    expect(removed.deviceOverrides).toEqual({});
    expect(removed.devicePresets).toEqual({});
  });

  it('saves only edited fields and replays later edits when an earlier write fails', async () => {
    const state = useWorkbenchStore.getState;
    const key = 'ef'.repeat(32);
    useWorkbenchStore.setState({
      devicePresets: { [key]: { ...DEFAULT_STREAM_PRESET, experimentRequests: -1 } }, deviceOverrides: { [key]: [] },
    });
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockRejectedValueOnce(new Error('disk full'))
      .mockResolvedValue(undefined);
    try {
      state().updateStreamPreset({ fps: 60 });
      useWorkbenchStore.setState({ settingsTarget: key });
      state().updateStreamPreset({ relayFps: 90 });
      expect(state().devicePresets[key].fps).toBe(60);
      await pendingPreferences();
      expect(state().settingsError?.technicalDetail).toContain('disk full');
      expect(state().settingsError?.message).not.toContain('disk full');
      expect(state().streamPreset.fps).toBe(DEFAULT_STREAM_PRESET.fps);
      expect(state().devicePresets[key]).toMatchObject({ fps: DEFAULT_STREAM_PRESET.fps, relayFps: 90 });
      expect(state().deviceOverrides[key]).toEqual(['relayFps']);
      state().resetStreamPresetDefaults(['relayFps']);
      await pendingPreferences();
      expect(invoke.mock.calls.map(([, args]) => args)).toEqual([
        { hostKey: null, settings: { fps: 60 } },
        { hostKey: key, settings: { relayFps: 90 } },
        { hostKey: key, settings: { relayFps: null } },
      ]);
      expect(state().settingsError).toBeNull();
    } finally {
      invoke.mockRestore();
    }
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

  it('only requests 4:4:4 for compatible desktop sessions and keeps a device choice across codec changes', async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: '设备串流设置 RTX-4090 渲染工作站' }));
    const state = useWorkbenchStore.getState;
    const key = state().settingsTarget!;
    const toggle = await screen.findByRole('switch', { name: tr('stream.yuv444') });
    expect(toggle).not.toBeChecked();
    expect(toggle).toHaveAccessibleDescription(tr('stream.yuv444Description'));
    fireEvent.click(toggle);
    expect(state().devicePresets[key].requestYuv444).toBe(true);
    expect(state().streamPreset.requestYuv444).toBe(false);
    expect(state().deviceOverrides[key]).toEqual(['requestYuv444']);
    const codec = screen.getByLabelText(tr('stream.codec'));
    for (const value of ['av1', 'hevc']) {
      fireEvent.change(codec, { target: { value } });
      expect(toggle).toBeDisabled();
      expect(toggle).not.toBeChecked();
      expect(toggle).toHaveAccessibleDescription(tr('stream.yuv444RequiresSdr'));
    }
    fireEvent.change(codec, { target: { value: 'auto' } });
    expect(toggle).toBeChecked();
    const hdr = screen.getByRole('switch', { name: tr('stream.hdr') });
    fireEvent.click(hdr);
    expect(toggle).toBeDisabled();
    expect(toggle).not.toBeChecked();
    fireEvent.change(codec, { target: { value: 'h264' } });
    expect(hdr).toBeDisabled();
    expect(hdr).not.toBeChecked();
    expect(toggle).toBeChecked();
    expect(buildStageRequest(state().devicePresets[key], 'local', key, 1).enable_hdr10).toBe(false);
    expect(state().devicePresets[key].enableHdr10).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: tr('stream.manageOverrides', 3) }));
    const dialog = within(screen.getByRole('dialog'));
    fireEvent.click(dialog.getByRole('checkbox', { name: tr('stream.yuv444') }));
    fireEvent.click(dialog.getByRole('button', { name: tr('stream.applyDefaults') }));
    expect(toggle).not.toBeChecked();
    expect(state().deviceOverrides[key]).not.toContain('requestYuv444');
    act(() => state().updateStreamPreset({ requestYuv444: true }, null));
    expect(toggle).toBeChecked();
    expect(state().devicePresets[key].codec).toBe('h264');
    await act(async () => { await pendingPreferences(); });
    expect(state().settingsError).toBeNull();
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
