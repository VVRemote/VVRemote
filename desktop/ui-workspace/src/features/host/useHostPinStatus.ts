import { renderUiText, type UiText } from '@/i18n';
import { useEffect, useRef, useState } from 'react';
import { hasTauriInternals } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

type NoticeState = { msg: UiText; isError: boolean; pending?: boolean };

export function useHostPinStatus() {
  const { hostStatus, pairedClients, pollHostRuntimeState, submitControllerPin, captureLocalHostPreview } =
    useWorkbenchStore();
  const [controllerPin, setControllerPin] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [noticeState, setNoticeState] = useState<NoticeState | null>(null);
  const connected = !!hostStatus?.client_connected;
  const keys = pairedClients.map(c => c.ed25519_pubkey_hex.toLowerCase());
  const previous = useRef({ connected, keys: new Set(keys) });
  const pending = useRef(false);

  useEffect(() => {
    const was = previous.current;
    const justConnected = connected && !was.connected;
    const added = keys.some(key => !was.keys.has(key));
    previous.current = { connected, keys: new Set(keys) };
    if (!justConnected && !added) return;
    if (pending.current) {
      pending.current = false;
      setNoticeState({ msg: { id: connected ? 'pair.connected' : 'pair.paired' }, isError: false });
    }
    if (hasTauriInternals() && hostStatus?.ipc_connected && hostStatus.os_family !== 'macos') {
      void captureLocalHostPreview();
    }
  }, [connected, pairedClients, hostStatus?.ipc_connected, hostStatus?.os_family, captureLocalHostPreview]);

  useEffect(() => {
    if (!noticeState) return;
    if (!noticeState.pending) {
      const timeout = window.setTimeout(() => setNoticeState(null), 4000);
      return () => window.clearTimeout(timeout);
    }
    const timers = [300, 950].map(ms => window.setTimeout(() => {
      if (document.visibilityState === 'visible') void pollHostRuntimeState();
    }, ms));
    return () => timers.forEach(id => window.clearTimeout(id));
  }, [noticeState, pollHostRuntimeState]);

  async function submit() {
    if (controllerPin.length !== 6 || submitting) return;
    setSubmitting(true);
    pending.current = true;
    setNoticeState(null);
    try {
      const result = await submitControllerPin(controllerPin);
      if (result.ok) setControllerPin('');
      if (!pending.current) return;
      pending.current = result.ok;
      setNoticeState(result.ok
        ? { msg: { id: 'pair.pinSubmitted' }, isError: false, pending: true }
        : { msg: result.error ? { raw: result.error } : { id: 'pair.submitFailed' }, isError: true });
    } catch {
      if (pending.current) setNoticeState({ msg: { id: 'pair.serviceFailed' }, isError: true });
      pending.current = false;
    } finally {
      setSubmitting(false);
    }
  }

  const pinNotice = noticeState
    ? { text: renderUiText(noticeState.msg), isError: noticeState.isError, pending: noticeState.pending }
    : null;
  return { controllerPin, setControllerPin, submitting, pinNotice, submit };
}
