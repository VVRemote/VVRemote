import { useEffect, useRef, useState } from 'react';
import { onLanguageRefresh, tr } from '@/i18n';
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

function visible() {
  return document.visibilityState === 'visible' && useWorkbenchStore.getState().stageStatus?.active_worker_pid == null;
}

// Do not queue ticks while a slow command is in flight. A focus refresh
// also moves the next deadline, without restarting the other schedules.
function repeat(delay: number, last: { current: number }, task: () => Promise<unknown>) {
  let disposed = false;
  let timer: number;
  const schedule = () => {
    const remaining = delay - (Date.now() - last.current);
    timer = window.setTimeout(tick, Math.max(0, Math.min(remaining, delay)));
  };
  const tick = async () => {
    if (disposed || !visible()) return;
    const elapsed = Date.now() - last.current;
    if (elapsed >= delay || elapsed < 0) {
      last.current = Date.now();
      await task();
      last.current = Date.now();
    }
    if (!disposed) schedule();
  };
  schedule();
  return () => { disposed = true; window.clearTimeout(timer); };
}

async function refreshFleet() {
  const st = useWorkbenchStore.getState();
  await Promise.all([
    st.refreshControllerNetwork(),
    st.activeSection === 'network' ? st.refreshControllerAdapterSnapshot().catch(() => null) : null,
  ]);
}

// Each schedule is independent. A tab changes fleet cadence, never focus.
export function useRuntimeSync() {
  const ready = useWorkbenchStore((s) => s.ready);
  const fastFleet = useWorkbenchStore(s => s.activeSection === 'controller' || s.activeSection === 'network');
  const autoCheck = useAppUpdaterStore((s) => s.autoCheck);
  const previews = useAppUpdaterStore((s) => s.previews);
  const installing = useAppUpdaterStore(s => s.installing);
  const active = useActiveVisibility() && ready && hasTauriInternals();
  const pairing = useWorkbenchStore(s => !!s.pairingTicket);
  const lastHost = useRef(0);
  const lastFleet = useRef(0);
  const lastDownload = useRef(0);
  const resumed = useRef(false);
  const initialized = useRef(false);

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
        if (!st.ready && !st.bootstrapping) return;
        if (ev.payload === 'bootstrap' || ev.payload === 'language') {
          void st.bootstrap('changed');
        } else if (ev.payload === 'host_error') {
          useWorkbenchStore.setState({ hostMutationError: tr('host.serviceStopped') });
          if (visible()) void st.pollHostRuntimeState('changed');
        } else if (visible()) {
          // Tray actions affect the host only, not LAN discovery or P2P.
          void st.pollHostRuntimeState('changed');
        }
      });
      if (disposed) return unSync();
      unlisteners.push(unSync);
      const unUpdater = await listen<AppUpdateCheckReport>('vvremote://updater-report', (ev) => {
        if (!disposed && ev.payload) {
          useAppUpdaterStore.getState().receiveDaemonReport(ev.payload);
        }
      });
      if (disposed) return unUpdater();
      unlisteners.push(unUpdater);
      const unDownload = await listen<AppUpdateDownloadStatus>('vvremote://updater-download', (ev) => {
        if (!disposed && ev.payload) {
          useAppUpdaterStore.getState().applyDownloadSnapshot(ev.payload);
        }
      });
      if (disposed) return unDownload();
      unlisteners.push(unDownload);
    });

    return () => {
      disposed = true;
      for (const fn of unlisteners) fn();
    };
  }, []);

  useEffect(() => {
    if (!ready || !hasTauriInternals()) return;
    useAppUpdaterStore.getState().syncPreferencesToDaemon();
  }, [ready]);

  useEffect(() => {
    if (active && autoCheck) void useAppUpdaterStore.getState().checkForUpdates(false);
  }, [active, autoCheck, previews]);

  useEffect(() => {
    if (!active) {
      resumed.current = ready;
      return;
    }
    const refresh = (resume: boolean) => {
      if (!visible()) return;
      const now = Date.now();
      if (resume || now - lastHost.current >= 700) {
        lastHost.current = now;
        void useWorkbenchStore.getState().pollHostRuntimeState();
      }
      if (resume || now - lastFleet.current >= 3_500) {
        lastFleet.current = now;
        void refreshFleet();
      }
      if (resume || now - lastDownload.current >= 3_500) {
        lastDownload.current = now;
        const updater = useAppUpdaterStore.getState();
        void updater.recoverActiveDownload();
        if (!resume && updater.autoCheck) void updater.checkForUpdates(false);
      }
    };

    // Bootstrap has already supplied the first host, adapter and fleet snapshots.
    if (resumed.current) refresh(true);
    else if (!initialized.current) {
      lastHost.current = lastFleet.current = lastDownload.current = Date.now();
      void useAppUpdaterStore.getState().recoverActiveDownload();
    }
    resumed.current = false;
    initialized.current = true;
    const onFocus = () => refresh(false);
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [ready, active]);

  useEffect(() => {
    if (active) return repeat(pairing ? 700 : 1_800, lastHost, useWorkbenchStore.getState().pollHostRuntimeState);
  }, [active, pairing]);

  useEffect(() => {
    if (active) return repeat(fastFleet ? 6_000 : 15_000, lastFleet, refreshFleet);
  }, [active, fastFleet]);

  useEffect(() => {
    if (active && installing) {
      lastDownload.current = Date.now();
      return repeat(600, lastDownload, useAppUpdaterStore.getState().recoverActiveDownload);
    }
  }, [active, installing]);
}
