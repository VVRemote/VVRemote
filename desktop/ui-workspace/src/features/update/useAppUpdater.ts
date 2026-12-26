import { create } from 'zustand';
import { tr } from '@/i18n';
import {
  hasTauriInternals,
  invokeDesktopCommand,
  type AppUpdateCheckReport,
  type AppUpdateInstallResult,
} from '@/lib/tauriBridge';

const STORAGE_AUTO_CHECK = 'vv.updater.autoCheck';
const STORAGE_IGNORED_VERSION = 'vv.updater.ignoredBuild';
const STORAGE_PREVIEWS = 'vv.updater.previews';
const STORAGE_LAST_CHECK_MS = 'vv.updater.lastAutoCheckMs';
const AUTO_CHECK_COOLDOWN_MS = 6 * 60 * 60 * 1000;
const OFFICIAL_RELEASES_URL = 'https://github.com/VVRemote/VVRemote/releases/latest';

function readBoolStorage(key: string, fallback: boolean): boolean {
  try {
    const raw = window.localStorage?.getItem(key);
    if (raw === '0' || raw === 'false') return false;
    if (raw === '1' || raw === 'true') return true;
  } catch {
    // Ignore restricted storage environments.
  }
  return fallback;
}

function readStringStorage(key: string): string {
  try {
    return window.localStorage?.getItem(key)?.trim() ?? '';
  } catch {
    return '';
  }
}

function writeStorage(key: string, value: string): void {
  try {
    window.localStorage?.setItem(key, value);
  } catch {
    // Ignore restricted storage environments.
  }
}

export function releaseLabel(r: AppUpdateCheckReport, current = false) {
  const version = current ? r.current_version : r.latest_version;
  const n = current ? r.current_build : r.latest_build;
  const label = n ? version + ' (' + n + ')' : version;
  return !current && r.preview ? tr('update.previewLabel', label) : label;
}

export interface UpdaterFeedback {
  text: string;
  isError: boolean;
}

interface AppUpdaterState {
  autoCheck: boolean;
  previews: boolean;
  setPreviews: (enabled: boolean) => void;
  ignoredVersion: string;
  dismissedSessionVersion: string;
  checking: boolean;
  installing: boolean;
  report: AppUpdateCheckReport | null;
  feedback: UpdaterFeedback | null;
  setAutoCheck: (enabled: boolean) => void;
  ignoreVersion: (version: string) => void;
  dismissBanner: () => void;
  checkForUpdates: (manual: boolean) => Promise<void>;
  installUpdate: () => Promise<void>;
  openReleasePage: (url?: string) => Promise<void>;
}

export const useAppUpdaterStore = create<AppUpdaterState>((set, get) => ({
  autoCheck: typeof window !== 'undefined' ? readBoolStorage(STORAGE_AUTO_CHECK, true) : true,
  previews: typeof window !== 'undefined' && readBoolStorage(STORAGE_PREVIEWS, false),
  ignoredVersion: typeof window !== 'undefined' ? readStringStorage(STORAGE_IGNORED_VERSION) : '',
  dismissedSessionVersion: '',
  checking: false,
  installing: false,
  report: null,
  feedback: null,

  setPreviews: (enabled) => {
    if (get().installing || get().checking || get().previews === enabled) return;
    writeStorage(STORAGE_PREVIEWS, enabled ? '1' : '0');
    writeStorage(STORAGE_LAST_CHECK_MS, '0');
    set({ previews: enabled, report: null, feedback: null, dismissedSessionVersion: '' });
  },

  setAutoCheck: (enabled) => {
    writeStorage(STORAGE_AUTO_CHECK, enabled ? '1' : '0');
    set({ autoCheck: enabled });
  },

  ignoreVersion: (version) => {
    const clean = version.trim();
    writeStorage(STORAGE_IGNORED_VERSION, clean);
    set({ ignoredVersion: clean, dismissedSessionVersion: clean });
  },

  dismissBanner: () => {
    const ver = String(get().report?.latest_build ?? '');
    set({ dismissedSessionVersion: ver });
  },

  checkForUpdates: async (manual) => {
    if (get().checking || get().installing) return;
    if (!manual) {
      if (!get().autoCheck || !hasTauriInternals()) return;
      const lastRaw = Number(readStringStorage(STORAGE_LAST_CHECK_MS) || '0');
      if (Number.isFinite(lastRaw) && lastRaw > 0 && Date.now() - lastRaw < AUTO_CHECK_COOLDOWN_MS) {
        return;
      }
    }
    set({ checking: true, feedback: manual ? null : get().feedback });
    try {
      const report = await invokeDesktopCommand<AppUpdateCheckReport>('check_app_update', {
        manual, previews: get().previews,
      });
      if (manual || report.published_at || report.has_update) {
        writeStorage(STORAGE_LAST_CHECK_MS, String(Date.now()));
      }
      set({
        checking: false,
        report,
        dismissedSessionVersion: manual ? '' : get().dismissedSessionVersion,
        feedback: manual
          ? {
              text: report.has_update
                ? tr('update.available', releaseLabel(report))
                : tr('update.upToDate', releaseLabel(report, true)),
              isError: false,
            }
          : get().feedback,
      });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      set({
        checking: false,
        feedback: manual ? { text: msg, isError: true } : null,
      });
    }
  },

  installUpdate: async () => {
    const { report, installing } = get();
    if (!report || !report.can_in_app_install || installing) return;
    set({ installing: true, feedback: null });
    try {
      const res = await invokeDesktopCommand<AppUpdateInstallResult>(
        'download_and_install_app_update',
        {
          assetName: report.asset_name,
          version: report.latest_version,
          build: report.latest_build,
          previews: get().previews,
        },
      );
      set({
        installing: false,
        dismissedSessionVersion: String(report.latest_build),
        feedback: { text: res.message || tr('update.available', releaseLabel(report)), isError: false },
      });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      set({
        installing: false,
        feedback: { text: msg, isError: true },
      });
    }
  },

  openReleasePage: async (url) => {
    const target = url?.trim() || get().report?.release_url || OFFICIAL_RELEASES_URL;
    if (hasTauriInternals()) {
      await invokeDesktopCommand<boolean>('open_release_download_page', { url: target });
    } else if (typeof window !== 'undefined') {
      window.open(target, '_blank', 'noopener,noreferrer');
    }
  },
}));
