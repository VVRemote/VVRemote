import { CircleDot, FileArchive, FolderOpen, LoaderCircle } from 'lucide-react';
import { useEffect, useId, useRef, useState } from 'react';
import { Button, Card, LiveNotice } from '@/components/ui/Primitives';
import { tr, useI18n, type Message } from '@/i18n';
import { hasTauriInternals, invokeDesktopCommand, type HostDebugCaptureStatus } from '@/lib/tauriBridge';
import { toDisplayError } from '@/lib/uiErrors';
import { useActiveVisibility } from '@/store/useRuntimeSync';

type Action = 'start_host_debug_capture' | 'stop_host_debug_capture' | 'reveal_host_debug_bundle';

function duration(ms: number) {
  const sec = Math.floor(ms / 1000);
  const parts = [Math.floor(sec / 60) % 60, sec % 60];
  if (sec >= 3600) parts.unshift(Math.floor(sec / 3600));
  return parts.map(part => String(part).padStart(2, '0')).join(':');
}

export function HostDebugExport({ embedded = false }: { embedded?: boolean }) {
  useI18n();
  const hint = useId();
  const visible = useActiveVisibility();
  const live = hasTauriInternals();
  const revision = useRef(0);
  const [status, setStatus] = useState<HostDebugCaptureStatus | null>(null);
  const [pending, setPending] = useState<Action | null>(null);
  const [error, setError] = useState<Message | null>(null);

  // Tauri owns the recording across page changes and closing to the tray.
  // Discard a slow status response if the user has since stopped or started.
  useEffect(() => {
    if (!visible || !live) return;
    setStatus(null);
    setError(null);
    return () => { ++revision.current; };
  }, [visible, live]);

  useEffect(() => {
    if (!live || !visible || pending || error) return;
    if (status && status.phase !== 'recording' && status.phase !== 'saving') return;
    const ticket = ++revision.current;
    async function refresh() {
      try {
        const next = await invokeDesktopCommand<HostDebugCaptureStatus>('host_debug_capture_status');
        if (ticket === revision.current) setStatus(next);
      } catch {
        if (ticket === revision.current) setError('diagnostics.captureStatusFailed');
      }
    }
    const timer = status ? window.setTimeout(refresh, 1000) : undefined;
    if (!status) void refresh();
    return () => { ++revision.current; window.clearTimeout(timer); };
  }, [live, visible, status, pending, error]);

  async function run(command: Action) {
    if (pending) return;
    ++revision.current;
    setPending(command);
    setError(null);
    try {
      if (command === 'reveal_host_debug_bundle') {
        await invokeDesktopCommand<void>('reveal_host_debug_bundle');
      } else if (command === 'start_host_debug_capture') {
        setStatus(await invokeDesktopCommand<HostDebugCaptureStatus>('start_host_debug_capture'));
      } else {
        setStatus(await invokeDesktopCommand<HostDebugCaptureStatus>('stop_host_debug_capture'));
      }
    } catch (e) {
      if (command === 'reveal_host_debug_bundle') setError('diagnostics.revealFailed');
      else if (toDisplayError(e).code === 'diagnostics.captureBusy') setError('diagnostics.captureBusy');
      else setError(command === 'start_host_debug_capture' ? 'diagnostics.captureFailed' : 'diagnostics.exportFailed');
    } finally {
      setPending(null);
    }
  }

  const recording = status?.phase === 'recording';
  const saving = status?.phase === 'saving' || pending === 'stop_host_debug_capture';
  const failed = status?.phase === 'failed';
  const saved = status?.phase === 'saved' && status.path;
  const retryRead = error === 'diagnostics.captureStatusFailed' || error === 'diagnostics.captureBusy';
  const failure = error || (failed && !saving ? 'diagnostics.exportFailed' : null);
  const feedback = failure ?? (saving ? 'diagnostics.exporting' : recording ? 'diagnostics.captureActive'
    : saved ? 'diagnostics.exportSaved' : null);

  const content = (
    <div className="flex min-w-0 flex-wrap items-center gap-x-4 gap-y-3">
      <div className="min-w-0 flex-[1_1_20rem] space-y-1">
        <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('diagnostics.exportTitle')}</h2>
        <p id={hint} className="text-xs text-vd-muted">{tr(recording ? 'diagnostics.captureHint' : 'diagnostics.exportHint')}</p>
        <LiveNotice isError={!!failure}>{feedback ? tr(feedback) : undefined}</LiveNotice>
        {status && status.phase !== 'idle' && (
          <p className="text-xs text-vd-fg tabular-nums">
            {tr('diagnostics.captureDetail', duration(status.elapsed_ms), status.samples)}
            {status.truncated && <span className="ml-2 text-vd-tertiary">{tr('diagnostics.captureTruncated')}</span>}
          </p>
        )}
        {saved && <code dir="auto" className="block select-all break-all text-xs text-vd-fg">{saved}</code>}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {retryRead ? (
          <Button onClick={() => { setError(null); setStatus(null); }}>{tr('network.retry')}</Button>
        ) : saving ? (
          <Button disabled aria-busy><LoaderCircle aria-hidden className="h-4 w-4 motion-safe:animate-spin" />{tr('diagnostics.exporting')}</Button>
        ) : recording || failed ? (
          <Button variant="primary" aria-describedby={hint} disabled={!!pending} onClick={() => void run('stop_host_debug_capture')}>
            <FileArchive aria-hidden className="h-4 w-4" />{tr(failed ? 'diagnostics.retrySave' : 'diagnostics.stopCapture')}
          </Button>
        ) : (
          <>
            {saved && (
              <Button disabled={!!pending} onClick={() => void run('reveal_host_debug_bundle')}>
                <FolderOpen aria-hidden className="h-4 w-4" />{tr('diagnostics.revealBundle')}
              </Button>
            )}
            <Button variant="primary" aria-describedby={hint} aria-busy={!!pending}
              disabled={!status || !!pending || !live} onClick={() => void run('start_host_debug_capture')}>
              <CircleDot aria-hidden className="h-4 w-4" />{tr('diagnostics.startCapture')}
            </Button>
          </>
        )}
      </div>
    </div>
  );
  return embedded
    ? <div className="border-t border-vd-border pt-3">{content}</div>
    : <Card className="min-w-0 p-4">{content}</Card>;
}
