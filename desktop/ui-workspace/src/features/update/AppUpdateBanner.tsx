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
  const stagePhase = useWorkbenchStore((s) => s.stageStatus?.phase ?? 'idle');
  const activeWorkerPid = useWorkbenchStore((s) => s.stageStatus?.active_worker_pid ?? null);
  const pairingTarget = useWorkbenchStore((s) => s.stageStatus?.pairing_target ?? null);
  const pairingTicket = useWorkbenchStore((s) => s.pairingTicket);
  const {
    ignoredVersion,
    dismissedSessionVersion,
    installing,
    downloadPhase,
    downloadPercent,
    report,
    feedback,
    installUpdate,
    cancelInstall,
    openReleasePage,
    ignoreVersion,
  } = useAppUpdaterStore();

  const opportuneToPrompt =
    ready &&
    activeWorkerPid == null &&
    stagePhase !== 'handshaking' &&
    stagePhase !== 'streaming_zero_webview' &&
    pairingTarget == null &&
    pairingTicket == null;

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
          <span className="font-medium text-vd-primary">
            {tr('update.available', releaseLabel(report))}
          </span>
          {firstNoteLine && (
            <span className="truncate text-vd-muted max-w-[420px]">{firstNoteLine}</span>
          )}
          {feedback?.isError && <span className="text-vd-error">{feedback.text}</span>}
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
