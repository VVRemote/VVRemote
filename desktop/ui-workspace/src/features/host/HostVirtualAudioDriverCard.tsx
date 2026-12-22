import { tr } from '@/i18n';
import { useState } from 'react';
import { Volume2, X } from 'lucide-react';
import { Badge, Button } from '@/components/ui/Primitives';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

export function HostVirtualAudioDriverCard() {
  const { hostAudioDriver, installHostVirtualAudioDriver } = useWorkbenchStore();
  const [dialogOpen, setDialogOpen] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [doneMsg, setDoneMsg] = useState<string | null>(null);

  if (!hostAudioDriver || !hostAudioDriver.supported_os) {
    return null;
  }

  const installed = hostAudioDriver.virtual_sink_installed;
  const noPhysical = hostAudioDriver.physical_render_count === 0;

  return (
    <>
      <div
        className={`flex flex-wrap items-center justify-between gap-2 rounded-[6px] border p-3 ${
          !installed && noPhysical
            ? 'border-vd-tertiary/45 bg-vd-tertiary/10'
            : 'border-vd-border bg-vd-container'
        }`}
      >
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[0.8125rem] font-medium text-vd-fg">{tr('virtualAudio.title')}</span>
            <Badge tone={installed ? 'emerald' : noPhysical ? 'amber' : 'neutral'}>
              {installed ? tr('virtualAudio.ready') : noPhysical ? tr('virtualAudio.missing') : tr('virtualAudio.notInstalled')}
            </Badge>
          </div>
          <span className="block text-xs text-vd-muted mt-0.5">
            {installed
              ? tr('virtualAudio.detected', hostAudioDriver.virtual_sink_name || tr('virtualAudio.title'))
              : tr('virtualAudio.description')}
          </span>
          {doneMsg && <span className="block text-xs text-vd-secondary mt-1">{doneMsg}</span>}
        </div>
        {!installed && (
          <Button
            variant={noPhysical ? 'amber' : 'secondary'}
            size="xs"
            onClick={() => {
              setErrorMsg(null);
              setDialogOpen(true);
            }}
          >
            <Volume2 className="h-3.5 w-3.5" />{tr('virtualAudio.install')}</Button>
        )}
      </div>

      {dialogOpen && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
          role="dialog"
          aria-modal="true"
          aria-labelledby="vd-valve-audio-title"
        >
          <div className="w-full max-w-md rounded-[8px] border border-vd-border bg-vd-surface p-5 shadow-xl flex flex-col gap-3.5">
            <div className="flex items-center justify-between gap-2">
              <h3 id="vd-valve-audio-title" className="font-display text-sm font-semibold text-vd-fg">{tr('virtualAudio.download')}</h3>
              <button
                type="button"
                aria-label={tr('nav.closeDialog')}
                disabled={installing}
                onClick={() => setDialogOpen(false)}
                className="rounded p-1 text-vd-muted hover:text-vd-fg disabled:opacity-40"
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            <div className="text-xs text-vd-muted leading-relaxed flex flex-col gap-2">
              <p>{tr('virtualAudio.valvePrefix')}<code className="font-mono text-vd-fg">cdn.akamai.steamstatic.com</code>{tr('virtualAudio.valveDownload')} <span className="text-vd-fg font-medium">Steam Streaming Speakers</span>{' '}{tr('virtualAudio.valveSuffix')}</p>
              <p>{tr('virtualAudio.copyright')}</p>
              <p>{tr('virtualAudio.approval')}</p>
            </div>

            {errorMsg && (
              <p className="rounded-[6px] border border-vd-error/40 bg-vd-error/10 px-3 py-2 text-xs text-vd-error">
                {errorMsg}
              </p>
            )}

            <div className="flex items-center justify-end gap-2 pt-1">
              <Button
                variant="secondary"
                size="sm"
                disabled={installing}
                onClick={() => setDialogOpen(false)}
              >{tr('stream.cancel')}</Button>
              <Button
                variant="primary"
                size="sm"
                disabled={installing}
                onClick={async () => {
                  setInstalling(true);
                  setErrorMsg(null);
                  try {
                    const res = await installHostVirtualAudioDriver(true);
                    setDoneMsg(res.message);
                    setDialogOpen(false);
                  } catch (err) {
                    setErrorMsg(err instanceof Error ? err.message : String(err));
                  } finally {
                    setInstalling(false);
                  }
                }}
              >
                {installing ? tr('virtualAudio.progress') : tr('virtualAudio.confirm')}
              </Button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
