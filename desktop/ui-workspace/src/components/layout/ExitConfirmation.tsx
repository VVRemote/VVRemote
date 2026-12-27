import { useEffect, useState } from 'react';
import { Power } from 'lucide-react';
import { Button, ModalDialog } from '@/components/ui/Primitives';
import { tr } from '@/i18n';
import { hasTauriInternals, invokeDesktopCommand } from '@/lib/tauriBridge';

const openEvent = 'vvremote:request-exit';

export function ExitButton() {
  return (
    <Button variant="outline" size="sm" onClick={() => window.dispatchEvent(new Event(openEvent))}>
      <Power aria-hidden className="h-4 w-4" />
      {tr('quit.action')}
    </Button>
  );
}

export function ExitConfirmation() {
  const [token, setToken] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    const show = (id: number | null) => {
      if (id && alive) {
        setError(false);
        setToken(id);
      }
    };
    const request = () => {
      if (hasTauriInternals()) {
        void invokeDesktopCommand<number>('request_desktop_exit').then(show);
      } else {
        show(1);
      }
    };
    window.addEventListener(openEvent, request);
    if (hasTauriInternals()) {
      void import('@tauri-apps/api/event').then(async ({ listen }) => {
        const stop = await listen<number>('vvremote://confirm-exit', (event) => show(event.payload));
        if (!alive) {
          stop();
          return;
        }
        unlisten = stop;
        show(await invokeDesktopCommand<number | null>('pending_desktop_exit'));
      });
    }
    return () => {
      alive = false;
      unlisten?.();
      window.removeEventListener(openEvent, request);
    };
  }, []);

  const answer = async (confirmed: boolean) => {
    if (!token || busy) return;
    setBusy(true);
    try {
      if (hasTauriInternals()) {
        await invokeDesktopCommand('answer_desktop_exit', { token, confirmed });
      }
      setToken(null);
    } catch {
      setError(true);
    } finally {
      setBusy(false);
    }
  };

  return (
    <ModalDialog
      open={token !== null}
      title={tr('quit.title')}
      closeDisabled={busy}
      onClose={() => void answer(false)}
      footer={
        <>
          <Button variant="outline" size="sm" disabled={busy} onClick={() => void answer(false)}>
            {tr('stream.cancel')}
          </Button>
          <Button variant="danger" size="sm" disabled={busy} onClick={() => void answer(true)}>
            {tr('quit.action')}
          </Button>
        </>
      }
    >
      <p className="text-sm text-vd-muted">{tr('quit.details')}</p>
      {error && (
        <p role="alert" className="text-sm text-vd-error">
          {tr('quit.failed')}
        </p>
      )}
    </ModalDialog>
  );
}
