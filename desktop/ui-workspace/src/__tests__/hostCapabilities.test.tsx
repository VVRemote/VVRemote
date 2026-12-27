import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import { getVibepolloDesktopSettingsCatalog } from '@/features/host/vibepolloSettingsCatalog';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const initial = useWorkbenchStore.getState();
afterEach(() => {
  cleanup();
  useWorkbenchStore.setState(initial);
});

const UNWIRED_KEYS = [
  'virtual_display_mode',
  'virtual_display_layout',
  'dd_use_sunshine_virtual_display_driver',
  'dd_resolution_option',
  'dd_refresh_rate_option',
  'dd_hdr_option',
  'dd_config_revert_on_disconnect',
  'fec_percentage',
  'nvenc_realtime_hags',
  'vt_realtime',
  'frame_limiter_enable',
  'audio_format',
  'vsp_spatial_audio_objects',
  'keyboard_mouse_backend',
  'controller',
  'high_resolution_scrolling',
  'native_pen_touch',
  'vsp_wire_e2e_timestamps',
  'min_log_level',
];

const VERIFIED_RUNTIME_KEYS = new Set([
  'vsp_vdd_disconnect_grace_sec',
  'encoder',
  'av1_mode',
  'hevc_mode',
  'max_bitrate',
  'nvenc_preset',
  'qsv_preset',
  'amd_quality',
  'capture',
  'wgc_direct_encoder_input',
  'stream_audio',
  'vsp_duplex_mic_aec',
  'vsp_quic_port',
  'vsp_zero_tax_dynamic_fec',
  'easytier_enabled',
  'easytier_network_name',
  'easytier_listener_port',
  'easytier_peers',
  'sunshine_name',
]);

describe('Capability-driven HostAdvancedCatalogPanel', () => {
  it('exposes only keys with verified vv-host-daemon runtime consumers in the base catalog', () => {
    const catalog = getVibepolloDesktopSettingsCatalog();
    const allKeys = catalog.flatMap((cat) => cat.groups.flatMap((grp) => grp.fields.map((f) => f.key)));
    expect(allKeys.length).toBe(VERIFIED_RUNTIME_KEYS.size);
    for (const key of allKeys) {
      expect(VERIFIED_RUNTIME_KEYS.has(key)).toBe(true);
    }
    for (const dead of UNWIRED_KEYS) {
      expect(allKeys).not.toContain(dead);
    }
    const maxBitrateField = catalog
      .flatMap((cat) => cat.groups.flatMap((grp) => grp.fields))
      .find((f) => f.key === 'max_bitrate');
    expect(maxBitrateField?.max).toBe(250000);
  });

  it('filters Linux host settings to hide Windows-only VDD, WGC, DDA, and AMF controls', () => {
    useWorkbenchStore.setState({
      hostStatus: {
        ...initialMockBootstrap.host_status,
        os_family: 'linux',
        capabilities: {
          supported_settings: [
            'encoder', 'max_bitrate', 'stream_audio', 'vsp_duplex_mic_aec',
            'vsp_quic_port', 'vsp_zero_tax_dynamic_fec', 'easytier_enabled',
            'easytier_network_name', 'easytier_listener_port', 'easytier_peers', 'sunshine_name',
          ],
          encoders: ['auto', 'vaapi', 'sw'],
          captures: [],
          max_bitrate_kbps: 250000,
        },
      },
    });
    render(<HostAdvancedCatalogPanel />);
    expect(screen.queryByText('vsp_vdd_disconnect_grace_sec')).toBeNull();
    expect(screen.queryByText('wgc_direct_encoder_input')).toBeNull();
    expect(screen.queryByText('amd_quality')).toBeNull();
    expect(screen.getByText('encoder')).toBeVisible();
    expect(screen.getByText('max_bitrate')).toBeVisible();

    const search = screen.getByRole('textbox');
    for (const dead of UNWIRED_KEYS) {
      fireEvent.change(search, { target: { value: dead } });
      expect(screen.queryByText(dead)).toBeNull();
    }
    fireEvent.change(search, { target: { value: 'capture' } });
    expect(screen.queryByText('wgc_direct_encoder_input')).toBeNull();
  });

  it('filters Windows host settings by probed hardware capabilities and enforces 250000 kbps cap', () => {
    useWorkbenchStore.setState({
      hostStatus: {
        ...initialMockBootstrap.host_status,
        os_family: 'windows',
        capabilities: {
          supported_settings: [
            'vsp_vdd_disconnect_grace_sec', 'encoder', 'hevc_mode', 'max_bitrate', 'nvenc_preset',
            'capture', 'wgc_direct_encoder_input', 'stream_audio', 'vsp_duplex_mic_aec',
            'vsp_quic_port', 'vsp_zero_tax_dynamic_fec', 'easytier_enabled',
            'easytier_network_name', 'easytier_listener_port', 'easytier_peers', 'sunshine_name',
          ],
          encoders: ['auto', 'nvenc', 'sw'],
          captures: ['auto', 'ddx', 'wgc'],
          max_bitrate_kbps: 250000,
        },
      },
    });
    render(<HostAdvancedCatalogPanel />);
    expect(screen.getByText('vsp_vdd_disconnect_grace_sec')).toBeVisible();

    const search = screen.getByRole('textbox');
    fireEvent.change(search, { target: { value: 'nvenc_preset' } });
    expect(screen.getByText('nvenc_preset')).toBeVisible();
    fireEvent.change(search, { target: { value: 'amd_quality' } });
    expect(screen.queryByText('amd_quality')).toBeNull();

    fireEvent.change(search, { target: { value: 'max_bitrate' } });
    const bitrateInput = screen.getByRole('spinbutton');
    fireEvent.change(bitrateInput, { target: { value: '250001' } });
    expect(screen.getByRole('alert')).toBeVisible();
  });

  it('filters macOS host settings via fallback when capabilities manifest is omitted', () => {
    useWorkbenchStore.setState({
      hostStatus: { ...initialMockBootstrap.host_status, os_family: 'macos' },
    });
    render(<HostAdvancedCatalogPanel />);
    expect(screen.getByText('max_bitrate')).toBeVisible();
    expect(screen.getByText('hevc_mode')).toBeVisible();
    const search = screen.getByRole('textbox');
    fireEvent.change(search, { target: { value: 'vsp_vdd_disconnect_grace_sec' } });
    expect(screen.queryByText('vsp_vdd_disconnect_grace_sec')).toBeNull();
    fireEvent.change(search, { target: { value: 'nvenc_preset' } });
    expect(screen.queryByText('nvenc_preset')).toBeNull();
  });
});
