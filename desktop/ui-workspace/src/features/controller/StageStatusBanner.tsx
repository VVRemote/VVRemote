import { tr } from '@/i18n';
import { ErrorBanner } from '@/components/ui/ErrorBanner';
import { useStageLaunches } from '@/store/useStageLaunches';
import { rejectedHost } from '@/store/stageSessions';
import { VSP_ERR_CONNECTION_TIMED_OUT } from '@/generated/vspConstants';
import { Loader2, RotateCw, ShieldAlert } from 'lucide-react';
import { Button } from '@/components/ui/Primitives';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

export function StageStatusBanner() {
  const launches = useStageLaunches();
  const error = useWorkbenchStore(s => s.stageCommandError);
  const cancelStageLaunch = useWorkbenchStore(s => s.cancelStageLaunch);
  return <>
    {error && <div className="flex items-center justify-between gap-2 border-b border-vd-error/45 bg-vd-error-box/40 px-4 py-2.5">
      <ErrorBanner error={error} compact />
      <Button variant="outline" size="xs" onClick={() => useWorkbenchStore.setState({ stageCommandError: null })}>
        {tr('connection.close')}
      </Button>
    </div>}
    <StageFailureBanner />
    {launches.map(launchingSession => (
      <div key={launchingSession.pinnedEd25519Hex} role="group" aria-label={launchingSession.displayName}
        className="border-b border-vd-primary/30 bg-vd-high/95 px-4 py-2.5 text-xs">
        <div className="mx-auto flex max-w-6xl flex-wrap items-center justify-between gap-2">
          <div role="status" className="flex min-w-0 flex-1 items-center gap-2">
            <Loader2 className="h-4 w-4 shrink-0 animate-spin text-vd-primary" />
            <span className="truncate font-medium text-vd-fg">
              {tr('connection.connectingTo', launchingSession.displayName)}
            </span>
          </div>
          <Button variant="secondary" size="xs" disabled={launchingSession.cancelling}
            onClick={() => void cancelStageLaunch(launchingSession)}>
            {tr('connection.cancel')}
          </Button>
        </div>
      </div>
    ))}
  </>;
}

function StageFailureBanner() {
  const lastFailedLaunch = useWorkbenchStore((s) => s.lastFailedLaunch);
  const securityAlert = useWorkbenchStore((s) => s.stageStatus?.security_alert_banner ?? null);
  const lastExitCode = useWorkbenchStore((s) => s.stageStatus?.last_exit_code ?? 0);
  const hasPairingModal = useWorkbenchStore(s => Boolean(rejectedHost(s.stageStatus)));
  const { retryLastStageLaunch, dismissSecurityBanner } = useWorkbenchStore.getState();

  if (!securityAlert || hasPairingModal) {
    return null;
  }

  const isTimeout = lastExitCode === VSP_ERR_CONNECTION_TIMED_OUT;
  const heading = lastFailedLaunch
    ? isTimeout
      ? tr('connection.disconnectedHost', lastFailedLaunch.displayName)
      : tr('connection.failedHost', lastFailedLaunch.displayName)
    : isTimeout
      ? tr('connection.disconnected')
      : tr('connection.failed');

  return (
    <div className="border-b border-vd-error/45 bg-vd-error-box/40 px-4 py-2.5 text-xs">
      <div className="mx-auto flex max-w-6xl flex-wrap items-start justify-between gap-3">
        <div className="flex min-w-0 flex-1 items-start gap-2.5">
          <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-vd-error" />
          <div role="alert" className="min-w-0">
            <p className="font-semibold text-vd-fg">{heading}</p>
            <p className="mt-0.5 text-vd-muted">{securityAlert}</p>
          </div>
        </div>
        <div className="flex shrink-0 flex-wrap items-center gap-2">
          {lastFailedLaunch && (
            <Button variant="primary" size="xs" onClick={() => void retryLastStageLaunch()}>
              <RotateCw className="h-3.5 w-3.5" />
              {tr('connection.retry')}
            </Button>
          )}
          <Button variant="danger" size="xs" onClick={() => void dismissSecurityBanner()}>
            {tr('connection.close')}
          </Button>
        </div>
      </div>
    </div>
  );
}
