import { useEffect, useState } from 'react';
import { onLanguageRefresh } from '@/i18n';
import { useAppUpdaterStore } from '@/features/update/useAppUpdater';
import {
  hasTauriInternals,
  type AppUpdateCheckReport,
  type AppUpdateDownloadStatus,
} from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

/**
 * Reactive visibility & streaming-pause predicate shared across all desktop UI views:
 * returns `true` only when the window is visible AND no native `vv-stage-worker` session is active.
 */
export function useActiveVisibility(): boolean {
  const activeWorkerPid = useWorkbenchStore((s) => s.stageStatus?.active_worker_pid ?? null);
  const [visible, setVisible] = useState(
    () => typeof document === 'undefined' || document.visibilityState === 'visible',
  );

  useEffect(() => {
    if (typeof document === 'undefined') return;
    const sync = () => setVisible(document.visibilityState === 'visible');
    sync();
    document.addEventListener('visibilitychange', sync);
    return () => document.removeEventListener('visibilitychange', sync);
  }, []);

  return visible && activeWorkerPid == null;
}

/**
 * Single declarative runtime coordinator mounted once in `<App />`:
 * - Pauses ALL periodic timers (`0 Hz`) when minimized/hidden or while native Stage streaming runs;
 * - Immediately reconciles host, fleet, adapter, and updater state on window resume/focus;
 * - Subscribes to Tauri push events (`vvremote://sync`, `vvremote://updater-report`, `vvremote://updater-download`);
 * - Refreshes localized Rust snapshots automatically when UI language switches.
 */
export function useRuntimeSync() {
  const ready = useWorkbenchStore((s) => s.ready);
  const activeSection = useWorkbenchStore((s) => s.activeSection);
  const prewarmEnabled = useWorkbenchStore((s) => s.prewarmEnabled);
  const autoCheck = useAppUpdaterStore((s) => s.autoCheck);
  const previews = useAppUpdaterStore((s) => s.previews);
  const uiActive = useActiveVisibility();
  const pairing = useWorkbenchStore(s => !!s.pairingTicket);

  useEffect(() => {
    return onLanguageRefresh(() => {
      void useWorkbenchStore.getState().refreshDynamicLocaleState();
    });
  }, []);

  useEffect(() => {
    if (!hasTauriInternals()) return;
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    void import('@tauri-apps/api/event').then(async ({ listen }) => {
      if (disposed) return;
      const unSync = await listen<string>('vvremote://sync', (ev) => {
        if (disposed) return;
        const st = useWorkbenchStore.getState();
        if (!st.ready) return;
        if (ev.payload === 'bootstrap' || ev.payload === 'language') {
          void st.bootstrap();
        } else {
          void st.pollHostRuntimeState();
          void st.refreshControllerNetwork();
        }
      });
      const unUpdater = await listen<AppUpdateCheckReport>('vvremote://updater-report', (ev) => {
        if (!disposed && ev.payload) {
          useAppUpdaterStore.getState().receiveDaemonReport(ev.payload);
        }
      });
      const unDownload = await listen<AppUpdateDownloadStatus>('vvremote://updater-download', (ev) => {
        if (!disposed && ev.payload) {
          useAppUpdaterStore.getState().applyDownloadSnapshot(ev.payload);
        }
      });
      unlisteners.push(unSync, unUpdater, unDownload);
    });

    return () => {
      disposed = true;
      for (const fn of unlisteners) fn();
    };
  }, []);

  useEffect(() => {
    if (!ready || !hasTauriInternals()) return;
    useAppUpdaterStore.getState().syncPreferencesToDaemon();
    void useAppUpdaterStore.getState().recoverActiveDownload();
  }, [ready]);

  useEffect(() => {
    if (!ready || !uiActive || !hasTauriInternals()) return;
    const timer = window.setInterval(() => {
      void useWorkbenchStore.getState().pollHostRuntimeState();
    }, pairing ? 700 : 1_800);
    return () => window.clearInterval(timer);
  }, [ready, uiActive, pairing]);

  useEffect(() => {
    if (!ready || !uiActive || !hasTauriInternals()) return;
    let lastFleetRefreshMs = 0;
    const fleetCadenceMs =
      activeSection === 'controller' || activeSection === 'network' ? 6_000 : 15_000;

    const refreshFleetThrottled = (minGapMs: number) => {
      const now = Date.now();
      if (now - lastFleetRefreshMs < minGapMs) return;
      lastFleetRefreshMs = now;
      const st = useWorkbenchStore.getState();
      void st.refreshControllerNetwork(st.prewarmEnabled);
      if (st.activeSection === 'network') {
        void st.refreshControllerAdapterSnapshot();
      }
    };

    const resumeSync = () => {
      if (document.visibilityState !== 'visible') return;
      const st = useWorkbenchStore.getState();
      if (st.stageStatus?.active_worker_pid != null) return;
      void st.pollHostRuntimeState();
      refreshFleetThrottled(3_500);
      const up = useAppUpdaterStore.getState();
      void up.recoverActiveDownload();
      if (up.autoCheck) {
        void up.checkForUpdates(false);
      }
    };

    resumeSync();
    const fleetTimer = window.setInterval(() => {
      refreshFleetThrottled(fleetCadenceMs - 250);
    }, fleetCadenceMs);

    window.addEventListener('focus', resumeSync);
    return () => {
      window.clearInterval(fleetTimer);
      window.removeEventListener('focus', resumeSync);
    };
  }, [ready, uiActive, activeSection, prewarmEnabled, autoCheck, previews]);
}
