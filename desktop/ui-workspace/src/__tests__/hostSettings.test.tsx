import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import { getVibepolloDesktopSettingsCatalog } from '@/features/host/vibepolloSettingsCatalog';
import { tr } from '@/i18n';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import * as bridge from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const initial = useWorkbenchStore.getState();
const windows = { ...initialMockBootstrap.host_status, os_family: 'windows' };
const config = { ...initialMockBootstrap.host_config };
const fields = (settings: Record<string, unknown>, platform: string) =>
  getVibepolloDesktopSettingsCatalog(settings, platform)
    .flatMap(category => category.groups.flatMap(group => group.fields));
const search = (query: string) => fireEvent.change(screen.getByRole('textbox', {name: tr('advanced.search')}),
  {target: {value: query}});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  useWorkbenchStore.setState(initial);
});

describe('Host settings from the local service', () => {
  it('filters both category and search, even when the old file still has unsupported values', () => {
    useWorkbenchStore.setState({hostStatus: windows, hostConfig: config});
    render(<HostAdvancedCatalogPanel/>);
    fireEvent.click(screen.getByRole('switch', { name: tr('advanced.showConfigKeys') }));
    expect(screen.getByText('vsp_vdd_disconnect_grace_sec')).toBeVisible();
    expect(screen.queryByText('virtual_display_mode')).toBeNull();
    for (const retired of ['dd_hdr_option', 'amd_quality', 'vt_realtime', 'vsp_spatial_audio_objects',
      'keyboard_mouse_backend', 'frame_limiter_enable', 'audio_format', 'min_log_level', 'vsp_wire_e2e_timestamps']) {
      search(retired);
      expect(screen.getByText(tr('advanced.noResults'))).toBeInTheDocument();
    }
    search('encoder');
    const encoder = screen.getByRole('combobox', {name: tr('encoder.hardware')});
    expect(within(encoder).getAllByRole('option').map(o => o.getAttribute('value')))
      .toEqual(['auto', 'nvenc', 'qsv', 'amd', 'sw']);
    expect(within(encoder).getByRole('option', { name: 'NVIDIA NVENC' })).toBeEnabled();
    expect(within(encoder).getByRole('option', { name: tr('encoder.optionUnavailable', 'Intel QuickSync (QSV)') })).toBeDisabled();
    expect(within(encoder).getByRole('option', { name: tr('encoder.optionUnavailable', 'AMD AMF') })).toBeDisabled();
    expect(within(encoder).getByRole('option', { name: tr('encoder.software') })).toBeEnabled();
    fireEvent.change(encoder, {target: {value: 'sw'}});
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({encoder: 'sw'});
  });

  it('only offers automatic and disabled modes, sending the selected string value', () => {
    useWorkbenchStore.setState({hostStatus: windows, hostConfig: config});
    render(<HostAdvancedCatalogPanel/>);
    for (const name of ['hevc_mode', 'av1_mode']) {
      search(name);
      const mode = screen.getByRole('combobox');
      expect(mode).toHaveValue('0');
      expect(within(mode).getAllByRole('option').map(o => o.getAttribute('value'))).toEqual(['0', '1']);
      fireEvent.change(mode, {target: {value: '1'}});
    }
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({hevc_mode: '1', av1_mode: '1'});
  });

  it('uses the supplied Linux output list and offers a reset for a disconnected output', () => {
    const support = {keys: ['controller', 'output_name', 'encoder', 'max_bitrate'], encoders: ['vaapi', 'sw'],
      outputs: ['DP-1', 'DP-2']};
    const details = fields({vv_host_settings: support, output_name: 'previous'}, 'linux');
    const field = (key: string) => details.find(item => item.key === key);
    expect(field('output_name')?.options?.map(option => option.value)).toEqual(['', 'previous', 'DP-1', 'DP-2']);
    expect(field('output_name')?.options?.[1].label).toBe(tr('capture.outputUnavailable', 'previous'));
    expect(field('controller')?.description).toBe(tr('input.gamepadLinuxHint'));
    expect(field('encoder')?.options?.map(option => option.value)).toEqual(['auto', 'vaapi', 'sw']);
    expect(field('capture')).toBeUndefined();
    expect(field('hevc_mode')).toBeUndefined();
    expect(field('max_bitrate')?.max).toBe(250000);
  });

  const iris = { id: 'a', name: 'Iris', encoders: ['qsv'], codec_mask: 3 };
  const discrete = { id: 'b', name: 'GeForce', encoders: ['nvenc'], codec_mask: 7 };
  const cards = {
    keys: ['encoder', 'render_gpu'], encoders: ['nvenc', 'sw'],
    gpus: [iris, discrete, { ...discrete, id: 'c' }],
  };
  const gpuControl = () => screen.getByRole('combobox', { name: tr('encoder.renderGpu') });
  const encoderControl = () => screen.getByRole('combobox', { name: tr('encoder.hardware') });
  const showVideo = (hostConfig: Record<string, unknown>) => {
    useWorkbenchStore.setState({ hostStatus: windows, hostConfig, dirtyConfigPatch: {},
      pollHostRuntimeState: vi.fn(), refreshControllerNetwork: vi.fn() });
    render(<HostAdvancedCatalogPanel />);
  };

  it('distinguishes identical GPU names by ID and keeps a compatible encoder on save', async () => {
    const hostConfig = { encoder: 'nvenc', render_gpu: 'auto', vv_host_settings: cards };
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockResolvedValue({ ...hostConfig, render_gpu: 'c' });
    showVideo(hostConfig);
    search('GeForce');
    const gpu = gpuControl();
    expect(gpu).toHaveValue('auto');
    expect(gpu).toHaveAccessibleDescription(tr('encoder.renderGpuHint'));
    const options = within(gpu).getAllByRole('option');
    expect(options.map(o => o.getAttribute('value'))).toEqual(['auto', 'a', 'b', 'c']);
    expect(options[1]).toHaveTextContent('Iris · H.264 / HEVC');
    expect(options[1]).not.toHaveTextContent('AV1');
    expect(options[2]).toHaveTextContent('GeForce · 1 · H.264 / HEVC / AV1');
    expect(options[3]).toHaveTextContent('GeForce · 2 · H.264 / HEVC / AV1');
    fireEvent.change(gpu, { target: { value: 'c' } });
    fireEvent.click(screen.getByRole('button', { name: tr('advanced.save') }));
    await waitFor(() => expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({}));
    expect(invoke).toHaveBeenCalledWith('host_save_config', { patch: { render_gpu: 'c' } });
    expect(gpuControl()).toHaveValue('c');
    expect(useWorkbenchStore.getState().hostConfig.encoder).toBe('nvenc');
  });

  it('updates encoder choices immediately and saves or undoes an incompatible pair together', async () => {
    const hostConfig = { encoder: 'nvenc', render_gpu: 'auto', vv_host_settings: cards };
    const patch = { render_gpu: 'a', encoder: 'auto' };
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockResolvedValue({ ...hostConfig, ...patch });
    showVideo(hostConfig);
    const pickIris = () => fireEvent.change(gpuControl(), { target: { value: 'a' } });
    pickIris();
    expect(encoderControl()).toHaveValue('auto');
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual(patch);
    const encoder = within(encoderControl());
    expect(encoder.getByRole('option', { name: 'Intel QuickSync (QSV)' })).toBeEnabled();
    expect(encoder.getByRole('option', { name: tr('encoder.optionUnavailable', 'NVIDIA NVENC') })).toBeDisabled();
    expect(encoder.getByRole('option', { name: tr('encoder.optionUnavailable', tr('encoder.software')) })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: tr('advanced.undo') }));
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({});
    expect(gpuControl()).toHaveValue('auto');
    expect(encoderControl()).toHaveValue('nvenc');
    expect(within(encoderControl()).getByRole('option', { name: tr('encoder.software') })).toBeEnabled();
    pickIris();
    fireEvent.click(screen.getByRole('button', { name: tr('advanced.save') }));
    await waitFor(() => expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({}));
    expect(invoke).toHaveBeenCalledWith('host_save_config', { patch });
  });

  it('uses the PCI slot to distinguish matching cards independently of enumeration order', () => {
    const gpus = [{ ...discrete, id: 'gpu-2', slot: 'PCI 05:00.0' }, { ...discrete, slot: 'PCI 01:00.0' }];
    showVideo({ render_gpu: 'auto', encoder: 'sw', vv_host_settings: { ...cards, gpus } });
    const gpu = gpuControl();
    expect(within(gpu).getByRole('option', { name: /GeForce · PCI 05:00.0/ })).toBeEnabled();
    expect(within(gpu).getByRole('option', { name: /GeForce · PCI 01:00.0/ })).toBeEnabled();
    fireEvent.change(gpu, { target: { value: 'gpu-2' } });
    expect(gpu).toHaveValue('gpu-2');
    expect(gpu.title).toContain('PCI 05:00.0');
    expect(encoderControl()).toHaveValue('auto');
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({ render_gpu: 'gpu-2', encoder: 'auto' });
  });

  it('disables GPUs without a working hardware encoder or supported codec', () => {
    const gpus = [iris, { ...discrete, id: 'd', name: 'No codecs', codec_mask: 0 },
      { ...discrete, id: 'e', name: 'No encoder', encoders: [] }];
    showVideo({ encoder: 'auto', render_gpu: 'auto', vv_host_settings: { ...cards, gpus } });
    const gpu = within(gpuControl());
    expect(gpu.getByRole('option', { name: /Iris/ })).toBeEnabled();
    for (const name of ['No codecs', 'No encoder']) {
      expect(gpu.getByRole('option', { name: tr('encoder.optionUnavailable', name) })).toBeDisabled();
    }
  });

  it('hides unsupported GPU settings and preserves an unplugged card until the user picks automatic', () => {
    const gpus = [iris, iris, null, { ...iris, id: 'auto', name: 'hidden' }];
    expect(fields({ vv_host_settings: { keys: ['capture'], gpus } }, 'windows').map(f => f.key))
      .not.toContain('render_gpu');
    showVideo({ render_gpu: 'missing', vv_host_settings: { keys: ['render_gpu'], gpus } });
    const gpu = gpuControl();
    expect(gpu).toHaveValue('missing');
    expect(within(gpu).getAllByRole('option')).toHaveLength(3);
    expect(within(gpu).getByRole('option', { name: tr('encoder.renderGpuUnavailable') })).toBeDisabled();
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({});
    fireEvent.change(gpu, { target: { value: 'auto' } });
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({ render_gpu: 'auto' });
  });

  it.each(['sw', 'nvenc'])('resets an unplugged GPU to automatic when choosing %s', vendor => {
    showVideo({ render_gpu: 'missing', encoder: 'auto', vv_host_settings: cards });
    expect(gpuControl()).toHaveValue('missing');
    expect(within(encoderControl()).getByRole('option', { name: tr('encoder.software') })).toBeEnabled();
    fireEvent.change(encoderControl(), { target: { value: vendor } });
    expect(gpuControl()).toHaveValue('auto');
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({ render_gpu: 'auto', encoder: vendor });
  });

  it('respects the per-card codec mask without overwriting saved codec switches', () => {
    const full = { ...cards, keys: [...cards.keys, 'hevc_mode', 'av1_mode'] };
    showVideo({ render_gpu: 'auto', encoder: 'sw', hevc_mode: '1', av1_mode: '0', vv_host_settings: full });
    const hevc = screen.getByRole('combobox', { name: tr('encoder.hevc') });
    const av1 = screen.getByRole('combobox', { name: tr('encoder.av1') });
    fireEvent.change(gpuControl(), { target: { value: 'a' } });
    expect(encoderControl()).toHaveValue('auto');
    expect(hevc).toBeEnabled();
    expect(hevc).toHaveValue('1');
    expect(av1).toBeDisabled();
    expect(av1).toHaveAccessibleDescription(tr('encoder.formatUnavailable'));
    fireEvent.change(encoderControl(), { target: { value: 'nvenc' } });
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({ render_gpu: 'a', encoder: 'auto' });
    fireEvent.change(gpuControl(), { target: { value: 'b' } });
    expect(av1).toBeEnabled();
    expect(av1).toHaveValue('0');
    expect(hevc).toHaveValue('1');
    fireEvent.change(gpuControl(), { target: { value: 'auto' } });
    expect(within(encoderControl()).getByRole('option', { name: tr('encoder.software') })).toBeEnabled();
  });

  it('limits older hosts to existing controls and never invents options for an empty report', () => {
    const mac = fields({encoder: 'vk', vsp_spatial_audio_objects: true}, 'macos').map(field => field.key);
    expect(mac).toContain('stream_audio');
    expect(mac).not.toContain('encoder');
    expect(mac).not.toContain('capture');
    expect(mac).not.toContain('vsp_spatial_audio_objects');
    expect(fields({vv_host_settings: {keys: []}}, 'windows')).toEqual([]);
  });

  it('leaves unsaved edits in place when IPC rejects a write and validates integer ranges', async () => {
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockRejectedValue(new Error('detail not for display'));
    useWorkbenchStore.setState({hostStatus: windows, hostConfig: config});
    render(<HostAdvancedCatalogPanel/>);
    search('max_bitrate');
    const rate = screen.getByRole('spinbutton', {name: tr('encoder.maxBitrate')});
    const save = screen.getByRole('button', {name: tr('advanced.save')});
    for (const invalid of ['1500.5', '250001']) {
      fireEvent.change(rate, {target: {value: invalid}});
      expect(rate).toHaveAttribute('aria-invalid', 'true');
      expect(save).toBeDisabled();
    }
    fireEvent.change(rate, {target: {value: '240000'}});
    fireEvent.click(save);
    expect(await screen.findByRole('alert')).toHaveTextContent(tr('advanced.saveFailed'));
    expect(invoke).toHaveBeenCalledWith('host_save_config', {patch: {max_bitrate: 240000}});
    expect(useWorkbenchStore.getState().hostConfig.max_bitrate).toBe(80000);
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({max_bitrate: 240000});
    expect(rate).toHaveValue(240000);
    fireEvent.click(screen.getByRole('button', {name: tr('advanced.undo')}));
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
    expect(rate).toHaveValue(80000);
  });

  it.each([true, false])('does not offer to save offline defaults when status IPC is %s', (status) => {
    useWorkbenchStore.setState({hostStatus: {...windows, ipc_connected: status}, hostConfig: {...config, ipc_connected: !status},
      dirtyConfigPatch: {max_bitrate: 60000}});
    render(<HostAdvancedCatalogPanel/>);
    search('max_bitrate');
    expect(screen.getByRole('alert')).toHaveTextContent(tr('advanced.offline'));
    expect(screen.getByRole('button', {name: tr('advanced.save')})).toBeDisabled();
    expect(screen.getByRole('spinbutton')).toBeDisabled();
  });
});
