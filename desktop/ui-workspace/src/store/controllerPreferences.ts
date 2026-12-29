import type { StateCreator } from 'zustand';
import { tr } from '@/i18n';
import { invokeDesktopCommand, type WorkbenchBootstrapPayload } from '@/lib/tauriBridge';
import { toDisplayError } from '@/lib/uiErrors';
import { DEFAULT_STREAM_PRESET, type DeviceSetting, type WorkbenchStore, type StreamPresetState } from './workbenchTypes';

let writes = Promise.resolve();
export function pendingPreferences() { return writes; }
export function queuePreference<T>(save: () => Promise<T>) {
  const operation = writes.then(save);
  // Each caller observes its own result. A rejection must not block later writes or bootstrap.
  writes = operation.then(() => undefined, () => undefined);
  return operation;
}

type Profiles = Pick<WorkbenchStore, 'streamPreset' | 'devicePresets' | 'deviceOverrides'>;
type Changes = Partial<Pick<StreamPresetState, DeviceSetting>>;
type Edit = { hostKey: string | null; changes: Changes; follow: DeviceSetting[] };
const profileFields = Object.keys(DEFAULT_STREAM_PRESET).filter((field): field is DeviceSetting =>
  field !== 'downloadDir' && field !== 'virtualScale' && field !== 'physicalScale');

function effective(defaults: StreamPresetState, saved: Partial<StreamPresetState>, pinned: DeviceSetting[]) {
  const result = {
    ...defaults, experimentRequests: -1,
    virtualScale: saved.virtualScale ?? 0, physicalScale: saved.physicalScale ?? 0,
  };
  for (const field of pinned) {
    if (saved[field] !== undefined) Object.assign(result, { [field]: saved[field] });
  }
  return result;
}

function applyEdit(state: Profiles, { hostKey, changes, follow }: Edit): Profiles {
  const { streamPreset, devicePresets, deviceOverrides } = state;
  if (!hostKey) {
    const defaults = { ...streamPreset, ...changes };
    const devices = Object.fromEntries(Object.entries(devicePresets).map(([key, device]) =>
      [key, effective(defaults, device, deviceOverrides[key] ?? [])]));
    return { streamPreset: defaults, devicePresets: devices, deviceOverrides };
  }
  const pinned = new Set(deviceOverrides[hostKey]);
  for (const field of profileFields) if (changes[field] !== undefined) pinned.add(field);
  for (const field of follow) pinned.delete(field);
  const fields = [...pinned];
  const device = effective(streamPreset, { ...devicePresets[hostKey], ...changes }, fields);
  return {
    streamPreset, devicePresets: { ...devicePresets, [hostKey]: device },
    deviceOverrides: { ...deviceOverrides, [hostKey]: fields },
  };
}

export function restoreProfiles(
  data: WorkbenchBootstrapPayload,
  current: WorkbenchStore,
  downloadDir: string,
) {
  const streamPreset = { ...current.streamPreset, ...data.controller_profiles?.defaults, downloadDir };
  if (streamPreset.experimentRequests < 0) streamPreset.experimentRequests = 0;
  const devicePresets: Record<string, StreamPresetState> = {};
  const deviceOverrides: Record<string, DeviceSetting[]> = {};
  const saved = data.controller_profiles?.devices ?? current.devicePresets;
  const overrides = data.controller_profiles ? data.controller_profiles.overrides : current.deviceOverrides;
  for (const pc of data.fleet) {
    if (!pc.paired || pc.is_self_host || !pc.ed25519_pubkey_hex) continue;
    const key = pc.ed25519_pubkey_hex.toLowerCase();
    const device = saved[key] ?? {};
    const fields = saved[key] && overrides?.[key];
    deviceOverrides[key] = profileFields.filter((field) => fields
      ? fields.includes(field)
      : device[field] !== undefined && device[field] !== (field === 'experimentRequests' ? -1 : streamPreset[field]));
    devicePresets[key] = effective(streamPreset, device, deviceOverrides[key]);
  }
  const selected = current.deviceSubView.mode === 'settings' ? current.settingsTarget : null;
  const target = selected && devicePresets[selected]
    ? data.fleet.find((pc) => pc.paired && !pc.is_self_host && pc.ed25519_pubkey_hex.toLowerCase() === selected)
    : undefined;
  const deviceCapabilities = data.controller_profiles?.capabilities ?? {};
  return {
    streamPreset, devicePresets, deviceOverrides, deviceCapabilities,
    settingsTarget: target ? selected : null,
    deviceSubView: current.deviceSubView.mode !== 'settings' ? current.deviceSubView
      : target ? { mode: 'settings' as const, deviceId: target.device_id }
      : { mode: 'none' as const, deviceId: null },
  };
}

type ProfileActions = Pick<WorkbenchStore,
  'editControllerSettings' | 'updateStreamPreset' | 'resetStreamPresetDefaults' | 'saveDownloadDirectory'>;
export const createProfileActions: StateCreator<WorkbenchStore, [], [], ProfileActions> = (set, get) => {
  const pending: Edit[] = [];
  let confirmed: Profiles;

  function save(edit: Edit) {
    const { hostKey, changes, follow } = edit;
    const { streamPreset, devicePresets, deviceOverrides } = get();
    if (hostKey && !devicePresets[hostKey]) return;
    const before = { streamPreset, devicePresets, deviceOverrides };
    if (!pending.length) confirmed = before;
    pending.push(edit);
    set({ ...applyEdit(before, edit), settingsError: null });
    const settings = { ...changes, ...Object.fromEntries(follow.map(field => [field, null])) };
    queuePreference(async () => {
      try {
        await invokeDesktopCommand('save_controller_settings', { hostKey, settings });
        confirmed = applyEdit(confirmed, edit);
      } catch (error) {
        // Reapply later edits over the last successful save. A failed default
        // change must roll back every device that was following that field.
        const later = pending.slice(1);
        const next = later.reduce(applyEdit, confirmed);
        const superseded = Object.keys(settings).every(field => later.some(item =>
          item.hostKey === hostKey && (Object.hasOwn(item.changes, field) || item.follow.includes(field as DeviceSetting))));
        set({ ...next, streamPreset: { ...next.streamPreset, downloadDir: get().streamPreset.downloadDir },
          ...(!superseded && { settingsError: { ...toDisplayError(error, 'settings.saveFailed'), hostKey } }) });
      } finally {
        pending.shift();
      }
    });
  }

  return {
    editControllerSettings: (key) => {
      const host = key?.toLowerCase() ?? null;
      if (!host) {
        get().setActiveSection('settings');
        get().setSettingsTab('streaming');
        return;
      }
      const pc = get().fleet.find((entry) =>
        entry.paired && !entry.is_self_host && entry.ed25519_pubkey_hex.toLowerCase() === host);
      if (!pc || !get().devicePresets[host]) return;
      set({ activeSection: 'controller', settingsTarget: host, deviceSubView: { mode: 'settings', deviceId: pc.device_id } });
    },
    saveDownloadDirectory: (path) => queuePreference(async () => {
      const downloadDir = path.trim();
      try {
        await invokeDesktopCommand('save_controller_settings', { hostKey: null, settings: { downloadDir } });
      } catch (error) {
        return { ...toDisplayError(error, 'settings.saveFailed'), message: tr('settings.folderSaveFailed') };
      }
      set(s => ({ streamPreset: { ...s.streamPreset, downloadDir } }));
      try {
        await get().commitScopedConfigPatch({ vsp_file_transfer_dir: downloadDir }, 'local');
        return null;
      } catch (error) {
        return { ...toDisplayError(error), message: tr('settings.folderSyncFailed') };
      }
    }),
    updateStreamPreset: (changes, hostKey = get().settingsTarget) => {
      if (Object.keys(changes).length > 0) {
        save({ hostKey, changes, follow: hostKey && changes.experimentRequests === -1 ? ['experimentRequests'] : [] });
      }
    },
    resetStreamPresetDefaults: (fields, hostKey = get().settingsTarget) => {
      const { deviceOverrides } = get();
      if (hostKey) {
        const follow = fields ?? deviceOverrides[hostKey] ?? [];
        if (follow.length) save({ hostKey, changes: {}, follow });
      } else if (!fields) {
        const { downloadDir: _dir, physicalScale: _physical, virtualScale: _virtual, ...changes } = DEFAULT_STREAM_PRESET;
        save({ hostKey, changes, follow: [] });
      }
    },
  };
};
