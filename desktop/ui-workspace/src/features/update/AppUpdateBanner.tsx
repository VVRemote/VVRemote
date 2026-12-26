import { useEffect } from 'react';
import { tr } from '@/i18n';
import { Button } from '@/components/ui/Primitives';
import { hasTauriInternals } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { releaseLabel, useAppUpdaterStore } from '@/features/update/useAppUpdater';

export function AppUpdateBanner() {
  const ready = useWorkbenchStore((s) => s.ready);
  const activeWorkerPid = useWorkbenchStore((s) => s.stageStatus?.active_worker_pid ?? null);
  const {
    autoCheck, previews,
    ignoredVersion,
    dismissedSessionVersion,
    installing,
    report,
    feedback,
    checkForUpdates,
    installUpdate,
    openReleasePage,
    ignoreVersion,
  } = useAppUpdaterStore();

  useEffect(() => {
    if (!ready || !autoCheck || !hasTauriInternals() || activeWorkerPid != null) return;
    const timer = window.setTimeout(() => {
      if (useWorkbenchStore.getState().stageStatus?.active_worker_pid == null) {
        void checkForUpdates(false);
      }
    }, 1800);
    return () => window.clearTimeout(timer);
  }, [ready, autoCheck, previews, activeWorkerPid, checkForUpdates]);

  const showReleasePrompt =
    Boolean(report?.has_update) &&
    String(report!.latest_build) !== ignoredVersion &&
    String(report!.latest_build) !== dismissedSessionVersion;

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
              {installing ? tr('update.downloading') : tr('update.downloadInstall')}
            </Button>
          )}
          <Button
            variant="secondary"
            size="sm"
            onClick={() => void openReleasePage(report.release_url)}
          >
            {tr('update.openGithub')}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            disabled={installing}
            onClick={() => ignoreVersion(String(report.latest_build))}
          >
            {tr('update.ignore')}
          </Button>
        </div>
      </div>
    </div>
  );
}
