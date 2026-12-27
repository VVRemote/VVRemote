import { create } from 'zustand';
import { tr } from '@/i18n';
import {
  hasTauriInternals,
  invokeDesktopCommand,
  type AppUpdateCheckReport,
  type AppUpdateDownloadStatus,
  type AppUpdateInstallResult,
} from '@/lib/tauriBridge';

const STORAGE_AUTO_CHECK = 'vv.updater.autoCheck';
const STORAGE_IGNORED_VERSION = 'vv.updater.ignoredBuild';
const STORAGE_PREVIEWS = 'vv.updater.previews';
const STORAGE_LAST_CHECK_MS = 'vv.updater.lastAutoCheckMs';
export const AUTO_RECHECK_DEBOUNCE_MS = 2 * 60 * 1000;
const OFFICIAL_RELEASES_URL = 'https://github.com/VVRemote/VVRemote/releases/latest';

let lastSessionAutoCheckMs = 0;
let activePollTimer: number | null = null;

function stopProgressPolling(): void {
  if (activePollTimer !== null && typeof window !== 'undefined') {
    window.clearInterval(activePollTimer);
    activePollTimer = null;
  }
}

export function resetUpdaterDebounceForTest(): void {
  lastSessionAutoCheckMs = 0;
  stopProgressPolling();
}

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

function syncNativeUpdaterPreferences(
  autoCheck: boolean,
  previews: boolean,
  ignoredVersion: string,
): void {
  if (!hasTauriInternals()) return;
  const parsed = Number.parseInt(ignoredVersion, 10);
  const ignoredBuild = Number.isFinite(parsed) && parsed > 0 ? parsed : 0;
  void invokeDesktopCommand<boolean>('sync_updater_preferences', {
    autoCheck,
    previews,
    ignoredBuild,
  }).catch(() => {});
}

export function releaseLabel(r: AppUpdateCheckReport, current = false) {
  const version = current ? r.current_version : r.latest_version;
  const n = current ? r.current_build : r.latest_build;
  const label = n ? version + ' (' + n + ')' : version;
  return !current && r.preview ? tr('update.previewLabel', label) : label;
}

export function formatInstallProgressLabel(
  installing: boolean,
  phase: string,
  percent: number | null,
): string {
  if (!installing) return tr('update.downloadInstall');
  if (phase === 'launching') return tr('update.launching');
  if (phase === 'verifying') return tr('update.verifying');
  if (percent !== null && percent > 0) return tr('update.downloadingPct', String(percent));
  return tr('update.downloading');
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
  downloadPhase: string;
  downloadPercent: number | null;
  report: AppUpdateCheckReport | null;
  feedback: UpdaterFeedback | null;
  syncPreferencesToDaemon: () => void;
  recoverActiveDownload: () => Promise<void>;
  receiveDaemonReport: (report: AppUpdateCheckReport) => void;
  applyDownloadSnapshot: (snap: AppUpdateDownloadStatus) => void;
  setAutoCheck: (enabled: boolean) => void;
  ignoreVersion: (version: string) => void;
  dismissBanner: () => void;
  checkForUpdates: (manual: boolean) => Promise<void>;
  installUpdate: () => Promise<void>;
  cancelInstall: () => Promise<void>;
  openReleasePage: (url?: string) => Promise<void>;
}

export const useAppUpdaterStore = create<AppUpdaterState>((set, get) => {
  let downloadRevision = -1;
  const applyStatusSnapshot = (snap: AppUpdateDownloadStatus) => {
    // Native events can reach the window before a previous poll or command resolves.
    if (snap.revision <= downloadRevision) return get().installing;
    downloadRevision = snap.revision;
    if (snap.active) {
      set({
        installing: true,
        downloadPhase: snap.phase,
        downloadPercent: snap.percent,
      });
      return true;
    }
    stopProgressPolling();
    if (snap.phase === 'launched') {
      set({
        installing: false,
        downloadPhase: 'idle',
        downloadPercent: null,
        dismissedSessionVersion: snap.build ? String(snap.build) : get().dismissedSessionVersion,
        feedback: snap.message ? { text: snap.message, isError: false } : get().feedback,
      });
    } else if (snap.phase === 'cancelled') {
      set({
        installing: false,
        downloadPhase: 'idle',
        downloadPercent: null,
        feedback: { text: snap.message || tr('update.cancelled'), isError: false },
      });
    } else if (snap.phase === 'failed') {
      set({
        installing: false,
        downloadPhase: 'idle',
        downloadPercent: null,
        feedback: snap.message ? { text: snap.message, isError: true } : get().feedback,
      });
    } else {
      set({ installing: false, downloadPhase: 'idle', downloadPercent: null });
    }
    return false;
  };

  const ensureProgressPolling = () => {
    if (activePollTimer !== null || typeof window === 'undefined' || !hasTauriInternals()) return;
    activePollTimer = window.setInterval(() => {
      if (typeof document !== 'undefined' && document.visibilityState !== 'visible') return;
      void invokeDesktopCommand<AppUpdateDownloadStatus>('get_app_update_download_status')
        .then((snap) => {
          applyStatusSnapshot(snap);
        })
        .catch(() => {
          stopProgressPolling();
        });
    }, 600);
  };

  return {
    autoCheck: typeof window !== 'undefined' ? readBoolStorage(STORAGE_AUTO_CHECK, true) : true,
    previews: typeof window !== 'undefined' && readBoolStorage(STORAGE_PREVIEWS, false),
    ignoredVersion: typeof window !== 'undefined' ? readStringStorage(STORAGE_IGNORED_VERSION) : '',
    dismissedSessionVersion: '',
    checking: false,
    installing: false,
    downloadPhase: 'idle',
    downloadPercent: null,
    report: null,
    feedback: null,

    syncPreferencesToDaemon: () => {
      const { autoCheck, previews, ignoredVersion } = get();
      syncNativeUpdaterPreferences(autoCheck, previews, ignoredVersion);
    },

    recoverActiveDownload: async () => {
      if (!hasTauriInternals()) return;
      try {
        const snap = await invokeDesktopCommand<AppUpdateDownloadStatus>(
          'get_app_update_download_status',
        );
        if (snap.active) {
          applyStatusSnapshot(snap);
          ensureProgressPolling();
        }
      } catch {
        // Ignore when running outside desktop shell.
      }
    },

    receiveDaemonReport: (report) => {
      lastSessionAutoCheckMs = Date.now();
      set({ checking: false, report });
    },

    applyDownloadSnapshot: (snap) => {
      if (applyStatusSnapshot(snap)) {
        ensureProgressPolling();
      }
    },

    setPreviews: (enabled) => {
      if (get().installing || get().checking || get().previews === enabled) return;
      writeStorage(STORAGE_PREVIEWS, enabled ? '1' : '0');
      writeStorage(STORAGE_LAST_CHECK_MS, '0');
      lastSessionAutoCheckMs = 0;
      set({ previews: enabled, report: null, feedback: null, dismissedSessionVersion: '' });
      syncNativeUpdaterPreferences(get().autoCheck, enabled, get().ignoredVersion);
    },

    setAutoCheck: (enabled) => {
      writeStorage(STORAGE_AUTO_CHECK, enabled ? '1' : '0');
      if (enabled) {
        lastSessionAutoCheckMs = 0;
      }
      set({ autoCheck: enabled });
      syncNativeUpdaterPreferences(enabled, get().previews, get().ignoredVersion);
    },

    ignoreVersion: (version) => {
      const clean = version.trim();
      writeStorage(STORAGE_IGNORED_VERSION, clean);
      set({ ignoredVersion: clean, dismissedSessionVersion: clean });
      syncNativeUpdaterPreferences(get().autoCheck, get().previews, clean);
    },

    dismissBanner: () => {
      const ver = String(get().report?.latest_build ?? '');
      set({ dismissedSessionVersion: ver });
    },

    checkForUpdates: async (manual) => {
      if (get().checking || get().installing) return;
      if (!manual) {
        if (!get().autoCheck || !hasTauriInternals()) return;
        const now = Date.now();
        if (lastSessionAutoCheckMs > 0 && now - lastSessionAutoCheckMs < AUTO_RECHECK_DEBOUNCE_MS) {
          return;
        }
      }
      set({ checking: true, feedback: manual ? null : get().feedback });
      try {
        const report = await invokeDesktopCommand<AppUpdateCheckReport>('check_app_update', {
          manual,
          previews: get().previews,
        });
        const stamped = Date.now();
        lastSessionAutoCheckMs = stamped;
        if (manual || report.published_at || report.has_update) {
          writeStorage(STORAGE_LAST_CHECK_MS, String(stamped));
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
      set({ installing: true, downloadPhase: 'downloading', downloadPercent: 0, feedback: null });
      try {
        if (hasTauriInternals()) {
          const snap = await invokeDesktopCommand<AppUpdateDownloadStatus>(
            'start_app_update_download',
            {
              assetName: report.asset_name,
              version: report.latest_version,
              build: report.latest_build,
              previews: get().previews,
            },
          );
          if (applyStatusSnapshot(snap)) {
            ensureProgressPolling();
          }
          return;
        }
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
          downloadPhase: 'idle',
          downloadPercent: null,
          dismissedSessionVersion: String(report.latest_build),
          feedback: {
            text: res.message || tr('update.available', releaseLabel(report)),
            isError: false,
          },
        });
      } catch (err) {
        stopProgressPolling();
        const msg = err instanceof Error ? err.message : String(err);
        set({
          installing: false,
          downloadPhase: 'idle',
          downloadPercent: null,
          feedback: { text: msg, isError: true },
        });
      }
    },

    cancelInstall: async () => {
      if (get().downloadPhase === 'launching') return;
      if (!hasTauriInternals()) {
        set({ installing: false, downloadPhase: 'idle', downloadPercent: null });
        return;
      }
      try {
        const snap = await invokeDesktopCommand<AppUpdateDownloadStatus>(
          'cancel_app_update_download',
        );
        if (applyStatusSnapshot(snap)) ensureProgressPolling();
      } catch {
        ensureProgressPolling();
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
  };
});
