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
  const launching = useWorkbenchStore((s) => Boolean(s.launchingSession));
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

  if (!showReleasePrompt || !report) return null;

  const firstNoteLine = report.release_notes
    .split(/\r?\n/)
    .map((line) => line.replace(/^[#*\-\s]+/, '').trim())
    .find(Boolean);

  return (
    <div className="border-b border-vd-primary/30 bg-vd-high/95 px-4 py-2.5 text-xs">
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
              variant="primary"
              size="sm"
              disabled={installing}
              onClick={() => void installUpdate()}
            >
              {formatInstallProgressLabel(installing, downloadPhase, downloadPercent)}
            </Button>
          )}
          {installing && downloadPhase !== 'launching' && (
            <Button variant="secondary" size="sm" onClick={() => void cancelInstall()}>
              {tr('update.cancelDownload')}
            </Button>
          )}
          <Button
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
