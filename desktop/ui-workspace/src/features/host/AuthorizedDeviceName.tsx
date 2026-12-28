import { useId, useLayoutEffect, useRef, useState } from 'react';
import { Pencil } from 'lucide-react';
import { tr, useI18n } from '@/i18n';
import { Button, Input } from '@/components/ui/Primitives';
import type { PairedClientRecord } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

export function AuthorizedDeviceName({ device }: { device: PairedClientRecord }) {
  const rename = useWorkbenchStore((s) => s.renameClient);
  const [draft, edit] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const errorId = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const formRef = useRef<HTMLFormElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const restoreFocus = useRef(false);
  const close = () => {
    restoreFocus.current = true;
    edit(null);
    setFailed(false);
  };
  useLayoutEffect(() => {
    if (draft === null && restoreFocus.current) {
      restoreFocus.current = false;
      trigger.current?.focus();
    }
  }, [draft]);
  useLayoutEffect(() => {
    if (draft === null || busy || !failed || document.querySelector('dialog[open]')) return;
    const active = document.activeElement;
    if (!active || active === document.body || formRef.current?.contains(active)) {
      inputRef.current?.focus();
    }
  }, [busy, failed, draft]);
  if (draft === null)
    return (
      <>
        <span className="text-sm font-semibold text-vd-fg break-all">{device.display_name}</span>
        <button
          type="button"
          className="rounded p-1 text-vd-muted hover:text-vd-primary hover:bg-vd-high"
          ref={trigger}
          aria-label={tr('access.rename', device.display_name)}
          title={tr('access.editName')}
          onClick={() => edit(device.display_name)}
        >
          <Pencil className="h-3.5 w-3.5" />
        </button>
      </>
    );
  const value = draft.trim();
  return (
    <form
      ref={formRef}
      className="flex flex-wrap items-center gap-1.5"
      onSubmit={async (e) => {
        e.preventDefault();
        if (!value || busy) return;
        if (value === device.display_name) return close();
        setBusy(true);
        const ok = await rename(device.ed25519_pubkey_hex, value);
        setBusy(false);
        if (ok) close();
        else setFailed(true);
      }}
    >
      <Input
        ref={inputRef}
        autoFocus
        aria-label={tr('access.editName')}
        textSize="sm"
        widthClass="w-44 max-w-full"
        maxLength={64}
        aria-invalid={failed || undefined}
        aria-describedby={failed ? errorId : undefined}
        required
        disabled={busy}
        value={draft}
        onChange={(e) => {
          edit(e.target.value);
          setFailed(false);
        }}
        onKeyDown={(e) => {
          if (!busy && e.key === 'Escape' && !e.nativeEvent.isComposing) close();
        }}
      />
      <Button type="submit" size="xs" disabled={!value || busy}>
        {tr(busy ? 'network.saving' : 'network.save')}
      </Button>
      <Button type="button" variant="secondary" size="xs" disabled={busy} onClick={close}>
        {tr('stream.cancel')}
      </Button>
      {failed && (
        <p id={errorId} role="alert" className="basis-full text-xs text-vd-error">
          {tr('access.nameFailed')}
        </p>
      )}
    </form>
  );
}

export function DeviceLastAccess({ seconds }: { seconds: number }) {
  const { locale } = useI18n();
  const date = new Date(seconds * 1000);
  const valid = seconds > 0 && Number.isFinite(date.valueOf());
  return (
    <p className="mt-1 text-xs text-vd-muted tabular-nums">{valid ? <time dateTime={date.toISOString()}>{tr('access.lastAccess', date.toLocaleString(locale, { dateStyle: 'medium', timeStyle: 'medium' }))}</time> : tr('access.noVisits')}</p>
  );
}
