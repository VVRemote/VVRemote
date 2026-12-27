import { version as appVersion } from '../../package.json';
import { describe, expect, it, vi } from 'vitest';
import { buildStageRequest, DEFAULT_STREAM_PRESET } from '@/store/workbenchTypes';
import {
  AUTO_RECHECK_DEBOUNCE_MS,
  resetUpdaterDebounceForTest,
  useAppUpdaterStore,
} from '@/features/update/useAppUpdater';

const SAMPLE_PUBKEY = '7f4e9c12a8b03561d4e72890ab12cd34ef560123456789abcdef0123456789ab';

describe('Three-tier route stream profiles and desktop updater store', () => {
  it('matches the physical display on new profiles and keeps an explicit 4K choice', () => {
    const request = (route: string) => buildStageRequest(
      DEFAULT_STREAM_PRESET, '192.168.1.20:47999', SAMPLE_PUBKEY, 1, true, route,
    );
    try {
      vi.stubGlobal('screen', { width: 2560, height: 1440 });
      vi.stubGlobal('devicePixelRatio', 1);
      for (const route of ['lan_direct', 'p2p_hole_punched', 'relay_pending_auth']) {
        expect(request(route)).toMatchObject({ width: 2560, height: 1440 });
      }
      expect(buildStageRequest({ ...DEFAULT_STREAM_PRESET, resolution: '3840x2160' },
        'local', SAMPLE_PUBKEY, 1)).toMatchObject({ width: 3840, height: 2160 });
      vi.stubGlobal('devicePixelRatio', 1.5);
      expect(request('lan_direct')).toMatchObject({ width: 3840, height: 2160 });
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('ignores delayed cancellation and progress notifications after a retry', () => {
    const snapshot = {
      revision: 3, active: true, phase: 'downloading', version: '1.0.3', build: 10027,
      asset_name: 'test.exe', downloaded_bytes: 30, total_bytes: 100, percent: 30,
      message: '', is_error: false,
    };
    const { applyDownloadSnapshot } = useAppUpdaterStore.getState();
    applyDownloadSnapshot(snapshot);
    applyDownloadSnapshot({ ...snapshot, revision: 2, active: false, phase: 'cancelled' });
    expect(useAppUpdaterStore.getState().installing).toBe(true);
    applyDownloadSnapshot({ ...snapshot, revision: 4, active: false, phase: 'cancelled' });
    applyDownloadSnapshot(snapshot);
    expect(useAppUpdaterStore.getState().installing).toBe(false);
  });

  it('inherits LAN bitrate/resolution/FPS on P2P and Relay when set to follow LAN', () => {
    const preset = {
      ...DEFAULT_STREAM_PRESET,
      resolution: '2560x1440' as const,
      fps: 120 as const,
      bitrateKbps: 65000,
      p2pResolution: 'lan' as const,
      p2pFps: -1 as const,
      p2pBitrateKbps: 0,
      relayResolution: 'lan' as const,
      relayFps: -1 as const,
      relayBitrateKbps: 0,
    };

    const p2pReq = buildStageRequest(
      preset,
      '10.144.0.9:47999',
      SAMPLE_PUBKEY,
      1,
      true,
      'p2p_hole_punched',
    );
    expect(p2pReq.width).toBe(2560);
    expect(p2pReq.height).toBe(1440);
    expect(p2pReq.fps_x100).toBe(12000);
    expect(p2pReq.target_max_bitrate_kbps).toBe(65000);

    const relayReq = buildStageRequest(
      preset,
      '10.144.0.9:47999',
      SAMPLE_PUBKEY,
      1,
      true,
      'relay_pending_auth',
    );
    expect(relayReq.target_max_bitrate_kbps).toBe(65000);
  });

  it('applies independent P2P and Relay profiles without altering LAN parameters', () => {
    const preset = {
      ...DEFAULT_STREAM_PRESET,
      resolution: '3840x2160' as const,
      fps: 144 as const,
      bitrateKbps: 90000,
      p2pResolution: '2560x1440' as const,
      p2pFps: 120 as const,
      p2pBitrateKbps: 35000,
      relayResolution: '1920x1080' as const,
      relayFps: 60 as const,
      relayBitrateKbps: 12000,
    };

    const lanReq = buildStageRequest(
      preset,
      '192.168.1.20:47999',
      SAMPLE_PUBKEY,
      1,
      true,
      'lan_direct',
    );
    expect(lanReq.width).toBe(3840);
    expect(lanReq.fps_x100).toBe(14400);
    expect(lanReq.target_max_bitrate_kbps).toBe(90000);

    const p2pReq = buildStageRequest(
      preset,
      '10.144.0.9:47999',
      SAMPLE_PUBKEY,
      1,
      true,
      'p2p_hole_punched',
    );
    expect(p2pReq.width).toBe(2560);
    expect(p2pReq.fps_x100).toBe(12000);
    expect(p2pReq.target_max_bitrate_kbps).toBe(35000);

    const relayReq = buildStageRequest(
      preset,
      '10.144.0.9:47999',
      SAMPLE_PUBKEY,
      1,
      true,
      'relay_pending_auth',
    );
    expect(relayReq.width).toBe(1920);
    expect(relayReq.fps_x100).toBe(6000);
    expect(relayReq.target_max_bitrate_kbps).toBe(12000);
  });

  it('persists updater auto-check toggle, skipped version, and manual check state', async () => {
    const store = useAppUpdaterStore.getState();
    store.setAutoCheck(false);
    expect(useAppUpdaterStore.getState().autoCheck).toBe(false);
    store.setAutoCheck(true);
    expect(useAppUpdaterStore.getState().autoCheck).toBe(true);

    expect(useAppUpdaterStore.getState().previews).toBe(false);
    store.setPreviews(true);
    expect(localStorage.getItem('vv.updater.previews')).toBe('1');
    expect(localStorage.getItem('vv.updater.lastAutoCheckMs')).toBe('0');
    store.setPreviews(false);
    expect(useAppUpdaterStore.getState().report).toBeNull();
    store.ignoreVersion('10030');
    expect(useAppUpdaterStore.getState().ignoredVersion).toBe('10030');

    await useAppUpdaterStore.getState().checkForUpdates(true);
    expect(useAppUpdaterStore.getState().checking).toBe(false);
    expect(useAppUpdaterStore.getState().report?.current_version).toBe(appVersion);
    expect(useAppUpdaterStore.getState().feedback?.isError).toBe(false);

    // Cold-start auto-check is no longer blocked by a 6-hour persistent localStorage timestamp;
    // only a short 2-minute in-memory session debounce throttles repeated focus triggers.
    expect(AUTO_RECHECK_DEBOUNCE_MS).toBe(2 * 60 * 1000);
    localStorage.setItem('vv.updater.lastAutoCheckMs', String(Date.now()));
    resetUpdaterDebounceForTest();
    (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {
      invoke: async () => ({
        current_build: 10020,
        latest_build: 10028,
        preview: false,
        current_version: appVersion,
        latest_version: '1.0.4',
        has_update: true,
        release_notes: 'Urgent security & P2P handover fix',
        published_at: '2026-12-26T00:00:00Z',
        release_url: 'https://github.com/VVRemote/VVRemote/releases/tag/v1.0.4',
        asset_name: 'VVRemote-v1.0.4-windows-x64-setup.exe',
        asset_url: 'https://github.com/VVRemote/VVRemote/releases/download/v1.0.4/VVRemote-v1.0.4-windows-x64-setup.exe',
        asset_size_bytes: 24000000,
        sha256_url: 'https://github.com/VVRemote/VVRemote/releases/download/v1.0.4/SHA256SUMS.txt',
        expected_sha256: 'a'.repeat(64),
        can_in_app_install: true,
      }),
    };
    try {
      await useAppUpdaterStore.getState().checkForUpdates(false);
      expect(useAppUpdaterStore.getState().report?.has_update).toBe(true);
      expect(useAppUpdaterStore.getState().report?.latest_version).toBe('1.0.4');
    } finally {
      delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
      resetUpdaterDebounceForTest();
    }
  });
});
