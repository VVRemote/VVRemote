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
const fields = (settings: Record<string, unknown>, platform: string) => getVibepolloDesktopSettingsCatalog(settings, platform).flatMap((category) => category.groups.flatMap((group) => group.fields));
const search = (query: string) => fireEvent.change(screen.getByRole('textbox', { name: tr('advanced.search') }), { target: { value: query } });

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  useWorkbenchStore.setState(initial);
});

describe('Host settings from the local service', () => {
  it('filters both category and search, even when the old file still has unsupported values', () => {
    useWorkbenchStore.setState({ hostStatus: windows, hostConfig: config });
    render(<HostAdvancedCatalogPanel />);
    fireEvent.click(screen.getByRole('switch', { name: tr('advanced.showConfigKeys') }));
    expect(screen.getByText('vsp_vdd_disconnect_grace_sec')).toBeVisible();
    expect(screen.queryByText('virtual_display_mode')).toBeNull();
    for (const retired of ['dd_hdr_option', 'amd_quality', 'vt_realtime', 'vsp_spatial_audio_objects', 'keyboard_mouse_backend', 'frame_limiter_enable', 'audio_format', 'min_log_level', 'vsp_wire_e2e_timestamps']) {
      search(retired);
      expect(screen.getByText(tr('advanced.noResults'))).toBeInTheDocument();
    }
    search('encoder');
    const encoder = screen.getByRole('combobox', { name: tr('encoder.hardware') });
    expect(
      within(encoder)
        .getAllByRole('option')
        .map((o) => o.getAttribute('value')),
    ).toEqual(['auto', 'nvenc', 'sw']);
    fireEvent.change(encoder, { target: { value: 'sw' } });
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({ encoder: 'sw' });
  });

  it('only offers automatic and disabled modes, sending the selected string value', () => {
    useWorkbenchStore.setState({ hostStatus: windows, hostConfig: config });
    render(<HostAdvancedCatalogPanel />);
    for (const name of ['hevc_mode', 'av1_mode']) {
      search(name);
      const mode = screen.getByRole('combobox');
      expect(mode).toHaveValue('0');
      expect(
        within(mode)
          .getAllByRole('option')
          .map((o) => o.getAttribute('value')),
      ).toEqual(['0', '1']);
      fireEvent.change(mode, { target: { value: '1' } });
    }
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({ hevc_mode: '1', av1_mode: '1' });
  });

  it('uses the supplied Linux output list and offers a reset for a disconnected output', () => {
    const support = { keys: ['controller', 'output_name', 'encoder', 'max_bitrate'], encoders: ['vaapi', 'sw'], outputs: ['DP-1', 'DP-2'] };
    const details = fields({ vv_host_settings: support, output_name: 'previous' }, 'linux');
    const field = (key: string) => details.find((item) => item.key === key);
    expect(field('output_name')?.options?.map((option) => option.value)).toEqual(['', 'previous', 'DP-1', 'DP-2']);
    expect(field('output_name')?.options?.[1].label).toBe(tr('capture.outputUnavailable', 'previous'));
    expect(field('controller')?.description).toBe(tr('input.gamepadLinuxHint'));
    expect(field('encoder')?.options?.map((option) => option.value)).toEqual(['auto', 'vaapi', 'sw']);
    expect(field('capture')).toBeUndefined();
    expect(field('hevc_mode')).toBeUndefined();
    expect(field('max_bitrate')?.max).toBe(250000);
  });

  it('limits older hosts to existing controls and never invents options for an empty report', () => {
    const mac = fields({ encoder: 'vk', vsp_spatial_audio_objects: true }, 'macos').map((field) => field.key);
    expect(mac).toContain('stream_audio');
    expect(mac).not.toContain('encoder');
    expect(mac).not.toContain('capture');
    expect(mac).not.toContain('vsp_spatial_audio_objects');
    expect(fields({ vv_host_settings: { keys: [] } }, 'windows')).toEqual([]);
  });

  it('leaves unsaved edits in place when IPC rejects a write and validates integer ranges', async () => {
    const invoke = vi.spyOn(bridge, 'invokeDesktopCommand').mockRejectedValue(new Error('detail not for display'));
    useWorkbenchStore.setState({ hostStatus: windows, hostConfig: config });
    render(<HostAdvancedCatalogPanel />);
    search('max_bitrate');
    const rate = screen.getByRole('spinbutton', { name: tr('encoder.maxBitrate') });
    const save = screen.getByRole('button', { name: tr('advanced.save') });
    for (const invalid of ['1500.5', '250001']) {
      fireEvent.change(rate, { target: { value: invalid } });
      expect(rate).toHaveAttribute('aria-invalid', 'true');
      expect(save).toBeDisabled();
    }
    fireEvent.change(rate, { target: { value: '240000' } });
    fireEvent.click(save);
    expect(await screen.findByRole('alert')).toHaveTextContent(tr('advanced.saveFailed'));
    expect(invoke).toHaveBeenCalledWith('host_save_config', { patch: { max_bitrate: 240000 } });
    expect(useWorkbenchStore.getState().hostConfig.max_bitrate).toBe(80000);
    expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({ max_bitrate: 240000 });
    expect(rate).toHaveValue(240000);
    fireEvent.click(screen.getByRole('button', { name: tr('advanced.undo') }));
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
    expect(rate).toHaveValue(80000);
  });

  it.each([true, false])('does not offer to save offline defaults when status IPC is %s', (status) => {
    useWorkbenchStore.setState({ hostStatus: { ...windows, ipc_connected: status }, hostConfig: { ...config, ipc_connected: !status }, dirtyConfigPatch: { max_bitrate: 60000 } });
    render(<HostAdvancedCatalogPanel />);
    search('max_bitrate');
    expect(screen.getByRole('alert')).toHaveTextContent(tr('advanced.offline'));
    expect(screen.getByRole('button', { name: tr('advanced.save') })).toBeDisabled();
    expect(screen.getByRole('spinbutton')).toBeDisabled();
  });
});
