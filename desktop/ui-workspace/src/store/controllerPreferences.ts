import type { StateCreator } from 'zustand';
import { invokeDesktopCommand, type WorkbenchBootstrapPayload } from '@/lib/tauriBridge';
import { DEFAULT_STREAM_PRESET, type WorkbenchStore, type StreamPresetState } from './workbenchTypes';

let writes = Promise.resolve();
export function pendingPreferences() { return writes; }

export function restoreProfiles(
  data: WorkbenchBootstrapPayload,
  current: WorkbenchStore,
  downloadDir: string,
) {
  const streamPreset = { ...current.streamPreset, ...data.controller_profiles?.defaults, downloadDir };
  if (streamPreset.experimentRequests < 0) streamPreset.experimentRequests = 0;
  const devicePresets: Record<string, StreamPresetState> = {};
  const saved = data.controller_profiles?.devices ?? current.devicePresets;
  for (const pc of data.fleet) {
    if (!pc.paired || pc.is_self_host || !pc.ed25519_pubkey_hex) continue;
    const key = pc.ed25519_pubkey_hex.toLowerCase();
    devicePresets[key] = { ...streamPreset, ...(saved[key] ?? { experimentRequests: -1 }), downloadDir };
  }
  const selected = current.deviceSubView.mode === 'settings' ? current.settingsTarget : null;
  const target = selected && devicePresets[selected]
    ? data.fleet.find((pc) => pc.paired && !pc.is_self_host && pc.ed25519_pubkey_hex.toLowerCase() === selected)
    : undefined;
  const deviceCapabilities = data.controller_profiles?.capabilities ?? {};
  return {
    streamPreset, devicePresets, deviceCapabilities,
    settingsTarget: target ? selected : null,
    deviceSubView: current.deviceSubView.mode !== 'settings' ? current.deviceSubView
      : target ? { mode: 'settings' as const, deviceId: target.device_id }
      : { mode: 'none' as const, deviceId: null },
  };
}

type ProfileActions = Pick<WorkbenchStore, 'editControllerSettings' | 'updateStreamPreset' | 'resetStreamPresetDefaults'>;
export const createProfileActions: StateCreator<WorkbenchStore, [], [], ProfileActions> = (set, get) => ({
  editControllerSettings: (key) => {
    const host = key?.toLowerCase() ?? null;
    if (!host) {
      get().setActiveSection('settings');
      return;
    }
    const pc = get().fleet.find((entry) =>
      entry.paired && !entry.is_self_host && entry.ed25519_pubkey_hex.toLowerCase() === host);
    if (!pc || !get().devicePresets[host]) return;
    set({ activeSection: 'controller', settingsTarget: host, deviceSubView: { mode: 'settings', deviceId: pc.device_id } });
  },
  updateStreamPreset: (patch) => {
    const { settingsTarget: hostKey, devicePresets, streamPreset } = get();
    if ('downloadDir' in patch) {
      set({ streamPreset: { ...streamPreset, downloadDir: patch.downloadDir || '' } });
      return;
    }
    const current = hostKey ? devicePresets[hostKey] : streamPreset;
    if (!current) return;
    const next = { ...current, ...patch };
    if (hostKey) set({ devicePresets: { ...devicePresets, [hostKey]: next } });
    else set({ streamPreset: next });
    const { downloadDir: _localDirectory, ...settings } = next;
    writes = writes.then(async () => {
      try {
        await invokeDesktopCommand('save_controller_settings', { hostKey, settings });
        set({ settingsError: null });
      } catch (error) {
        set({ settingsError: String(error) });
        const state = get();
        if (hostKey && state.devicePresets[hostKey] === next) {
          set({ devicePresets: { ...state.devicePresets, [hostKey]: current } });
        } else if (!hostKey && state.streamPreset === next) set({ streamPreset: current });
      }
    });
  },
  resetStreamPresetDefaults: () => {
    const { settingsTarget, streamPreset, updateStreamPreset } = get();
    const { downloadDir: _localDirectory, ...template } = settingsTarget ? streamPreset : DEFAULT_STREAM_PRESET;
    updateStreamPreset({ ...template, experimentRequests: settingsTarget ? -1 : 0 });
  },
});
