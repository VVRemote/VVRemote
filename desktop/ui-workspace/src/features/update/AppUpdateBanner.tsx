import { useLayoutEffect, useRef } from 'react';
import { tr } from '@/i18n';
import { Button } from '@/components/ui/Primitives';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import {
  formatInstallProgressLabel,
  releaseLabel,
  useAppUpdaterStore,
} from '@/features/update/useAppUpdater';

export function AppUpdateBanner() {
  const ready = useWorkbenchStore((s) => s.ready);
  const inSettings = useWorkbenchStore(s => s.activeSection === 'settings');
  const stagePhase = useWorkbenchStore((s) => s.stageStatus?.phase ?? 'idle');
  const activeWorkerPid = useWorkbenchStore((s) => s.stageStatus?.active_worker_pid ?? null);
  const launching = useWorkbenchStore((s) => s.pendingLaunches.length > 0);
  const pairing = useWorkbenchStore(s => Boolean(s.stageStatus?.pairing_target || s.pairingTicket));
  const ignoredVersion = useAppUpdaterStore(s => s.ignoredVersion);
  const dismissedSessionVersion = useAppUpdaterStore(s => s.dismissedSessionVersion);
  const installing = useAppUpdaterStore(s => s.installing);
  const downloadPhase = useAppUpdaterStore(s => s.downloadPhase);
  const downloadPercent = useAppUpdaterStore(s => s.downloadPercent);
  const report = useAppUpdaterStore(s => s.report);
  const feedback = useAppUpdaterStore(s => s.feedback);
  const {
    installUpdate,
    cancelInstall,
    openReleasePage,
    ignoreVersion,
  } = useAppUpdaterStore.getState();

  const bannerRef = useRef<HTMLDivElement>(null);
  const hadFocusRef = useRef(false);
  const installRef = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const releasePageRef = useRef<HTMLButtonElement>(null);

  const opportuneToPrompt =
    ready &&
    activeWorkerPid == null &&
    !launching &&
    stagePhase !== 'handshaking' &&
    stagePhase !== 'streaming_zero_webview' &&
    !pairing;

  const showReleasePrompt =
    opportuneToPrompt &&
    (installing ||
      (Boolean(report?.has_update) &&
        String(report!.latest_build) !== ignoredVersion &&
        String(report!.latest_build) !== dismissedSessionVersion));

  const visible = showReleasePrompt && Boolean(report);
  const canInAppInstall = Boolean(report?.can_in_app_install);

  useLayoutEffect(() => {
    if (!hadFocusRef.current) return;
    if (document.querySelector('dialog[open]')) {
      if (!visible) hadFocusRef.current = false;
      return;
    }
    if (!visible) {
      hadFocusRef.current = false;
      const main = document.getElementById('workspace-main') ?? document.querySelector('main');
      if (main instanceof HTMLElement) main.focus({ preventScroll: true });
      return;
    }
    const active = document.activeElement;
    if (active instanceof HTMLElement && bannerRef.current?.contains(active) && !active.matches(':disabled')) {
      return;
    }
    if (installing) {
      const target = downloadPhase !== 'launching'
        ? (cancelRef.current ?? releasePageRef.current)
        : releasePageRef.current;
      target?.focus();
    } else {
      const target = canInAppInstall
        ? (installRef.current ?? releasePageRef.current)
        : releasePageRef.current;
      target?.focus();
    }
  }, [visible, installing, downloadPhase, canInAppInstall]);

  if (!visible || !report) return null;

  const firstNoteLine = report.release_notes
    .split(/\r?\n/)
    .map((line) => line.replace(/^[#*\-\s]+/, '').trim())
    .find(Boolean);

  return (
    <div
      ref={bannerRef}
      className="border-b border-vd-primary/30 bg-vd-high/95 px-4 py-2.5 text-xs"
      onFocus={() => { hadFocusRef.current = true; }}
      onBlur={(e) => {
        const next = e.relatedTarget;
        if (next instanceof Node && e.currentTarget.contains(next)) return;
        if (next || (e.target.isConnected && !(e.target instanceof HTMLButtonElement && e.target.disabled))) {
          hadFocusRef.current = false;
        }
      }}
    >
      <div className="mx-auto flex max-w-6xl flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
          <span role="status" className="font-medium text-vd-primary">
            {tr('update.available', releaseLabel(report))}
          </span>
          {firstNoteLine && (
            <span className="truncate text-vd-muted max-w-[420px]">{firstNoteLine}</span>
          )}
          {feedback?.isError && <span role={inSettings ? undefined : 'alert'} className="text-vd-error">{feedback.text}</span>}
          <span role="status" className="sr-only">
            {installing && formatInstallProgressLabel(true, downloadPhase, null)}
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {report.can_in_app_install && (
            <Button
              ref={installRef}
              variant="primary"
              size="sm"
              disabled={installing}
              onClick={() => void installUpdate()}
            >
              {formatInstallProgressLabel(installing, downloadPhase, downloadPercent)}
            </Button>
          )}
          {installing && downloadPhase !== 'launching' && (
            <Button ref={cancelRef} variant="secondary" size="sm" onClick={() => void cancelInstall()}>
              {tr('update.cancelDownload')}
            </Button>
          )}
          <Button
            ref={releasePageRef}
            variant="secondary"
            size="sm"
            onClick={() => void openReleasePage(report.release_url)}
          >
            {tr('update.openGithub')}
          </Button>
          {!installing && (
            <Button
              variant="ghost"
              size="sm"
              onClick={() => ignoreVersion(String(report.latest_build))}
            >
              {tr('update.ignore')}
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}
