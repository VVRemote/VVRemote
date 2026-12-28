import { useId, useState } from 'react';
import { tr } from '@/i18n';
import { Button, ModalDialog } from './Primitives';

type RemovalDialogProps = {
  title: string;
  message: string;
  detail?: string;
  warning?: string;
  action: string;
  error: string;
  onClose: () => void;
  onConfirm: () => Promise<void>;
};

export function RemovalDialog({ title, message, detail, warning, action, error, onClose, onConfirm }: RemovalDialogProps) {
  const description = useId();
  const [state, setState] = useState<'ready' | 'busy' | 'failed'>('ready');
  const busy = state === 'busy';

  const confirm = async () => {
    if (busy) return;
    setState('busy');
    try {
      await onConfirm();
      onClose();
    } catch {
      setState('failed');
    }
  };

  return (
    <ModalDialog
      open
      title={title}
      descriptionId={description}
      onClose={onClose}
      closeDisabled={busy}
      footer={
        <>
          <Button variant="outline" size="sm" disabled={busy} onClick={onClose}>
            {tr('stream.cancel')}
          </Button>
          <Button variant="danger" size="sm" disabled={busy} onClick={() => void confirm()}>
            {action}
          </Button>
        </>
      }
    >
      <div id={description} className="flex flex-col gap-3">
        <p className="break-words text-sm text-vd-fg">{message}</p>
        {detail && <p className="break-all font-mono text-xs text-vd-muted">{detail}</p>}
        {warning && (
          <p role="status" className="rounded-[6px] border border-vd-error/40 bg-vd-error-box px-3 py-2 text-xs text-vd-on-error-box">
            {warning}
          </p>
        )}
      </div>
      {state === 'failed' && (
        <p role="alert" className="text-sm text-vd-error">
          {error}
        </p>
      )}
    </ModalDialog>
  );
}
