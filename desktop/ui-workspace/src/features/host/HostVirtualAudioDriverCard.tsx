import { tr } from '@/i18n';
import { Fragment, useState } from 'react';
import { Volume2 } from 'lucide-react';
import { ErrorBanner } from '@/components/ui/ErrorBanner';
import { Badge, Button, ModalDialog } from '@/components/ui/Primitives';
import { toDisplayError, type DisplayError } from '@/lib/uiErrors';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const VALVE_CDN_TOKEN = '__VALVE_CDN__';
const VALVE_DRIVER_TOKEN = '__VALVE_DRIVER__';

function renderValveNotice() {
  const formatted = tr('virtualAudio.valveNotice', VALVE_CDN_TOKEN, VALVE_DRIVER_TOKEN);
  return formatted.split(new RegExp(`(${VALVE_CDN_TOKEN}|${VALVE_DRIVER_TOKEN})`, 'g')).map((part, index) => {
    const key = `${part}-${index}`;
    if (part === VALVE_CDN_TOKEN) {
      return (
        <code key={key} className="font-mono text-vd-fg">
          cdn.akamai.steamstatic.com
        </code>
      );
    }
    if (part === VALVE_DRIVER_TOKEN) {
      return (
        <span key={key} className="text-vd-fg font-medium">
          Steam Streaming Speakers
        </span>
      );
    }
    return <Fragment key={key}>{part}</Fragment>;
  });
}

export function HostVirtualAudioDriverCard() {
  const hostAudioDriver = useWorkbenchStore((s) => s.hostAudioDriver);
  const { installHostVirtualAudioDriver } = useWorkbenchStore.getState();
  const [dialogOpen, setDialogOpen] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [errorMsg, setErrorMsg] = useState<DisplayError | null>(null);
  const [doneMsg, setDoneMsg] = useState<string | null>(null);

  if (!hostAudioDriver || !hostAudioDriver.supported_os) {
    return null;
  }

  const installed = hostAudioDriver.virtual_sink_installed;
  const noPhysical = hostAudioDriver.physical_render_count === 0;

  return (
    <>
      <div className={`flex flex-wrap items-center justify-between gap-2 rounded-[6px] border p-3 ${!installed && noPhysical ? 'border-vd-tertiary/45 bg-vd-tertiary/10' : 'border-vd-border bg-vd-container'}`}>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[0.8125rem] font-medium text-vd-fg">{tr('virtualAudio.title')}</span>
            <Badge tone={installed ? 'emerald' : noPhysical ? 'amber' : 'neutral'}>{installed ? tr('virtualAudio.ready') : noPhysical ? tr('virtualAudio.missing') : tr('virtualAudio.notInstalled')}</Badge>
          </div>
          <span className="block text-xs text-vd-muted mt-0.5">{installed ? tr('virtualAudio.detected', hostAudioDriver.virtual_sink_name || tr('virtualAudio.title')) : tr('virtualAudio.description')}</span>
          {doneMsg && (
            <span role="status" className="block text-xs text-vd-secondary mt-1">
              {doneMsg}
            </span>
          )}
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
            <Volume2 className="h-3.5 w-3.5" />
            {tr('virtualAudio.install')}
          </Button>
        )}
      </div>

      <ModalDialog
        open={dialogOpen}
        title={tr('virtualAudio.download')}
        onClose={() => setDialogOpen(false)}
        closeDisabled={installing}
        footer={
          <>
            <Button variant="secondary" size="sm" disabled={installing} onClick={() => setDialogOpen(false)}>
              {tr('stream.cancel')}
            </Button>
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
                  setErrorMsg(toDisplayError(err, 'audio.installFailed'));
                } finally {
                  setInstalling(false);
                }
              }}
            >
              {installing ? tr('virtualAudio.progress') : tr('virtualAudio.confirm')}
            </Button>
          </>
        }
      >
        <div className="text-xs text-vd-muted leading-relaxed flex flex-col gap-2">
          <p>{renderValveNotice()}</p>
          <p>{tr('virtualAudio.copyright')}</p>
          <p>{tr('virtualAudio.approval')}</p>
        </div>
        {errorMsg && <ErrorBanner error={errorMsg} />}
      </ModalDialog>
    </>
  );
}
