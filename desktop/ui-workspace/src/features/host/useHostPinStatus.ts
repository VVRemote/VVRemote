import { tr } from '@/i18n';
import { useEffect, useRef, useState } from 'react';
import { hasTauriInternals } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

type Notice = { text: string; isError: boolean; pending?: boolean };

export function useHostPinStatus() {
  const { hostStatus, pairedClients, pollHostRuntimeState, submitControllerPin, captureLocalHostPreview } =
    useWorkbenchStore();
  const [controllerPin, setControllerPin] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [pinNotice, setPinNotice] = useState<Notice | null>(null);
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
      setPinNotice({ text: connected ? tr('pair.connected') : tr('pair.paired'), isError: false });
    }
    if (hasTauriInternals() && hostStatus?.ipc_connected && hostStatus.os_family !== 'macos') {
      void captureLocalHostPreview();
    }
  }, [connected, pairedClients, hostStatus?.ipc_connected, hostStatus?.os_family, captureLocalHostPreview]);

  useEffect(() => {
    if (!pinNotice) return;
    if (!pinNotice.pending) {
      const timeout = window.setTimeout(() => setPinNotice(null), 4000);
      return () => window.clearTimeout(timeout);
    }
    // Pairing is asynchronous. Check early, then leave the regular visible-window poll in charge.
    const timers = [300, 950].map(ms => window.setTimeout(() => {
      if (document.visibilityState === 'visible') void pollHostRuntimeState();
    }, ms));
    return () => timers.forEach(id => window.clearTimeout(id));
  }, [pinNotice, pollHostRuntimeState]);

  async function submit() {
    if (controllerPin.length !== 6 || submitting) return;
    setSubmitting(true);
    pending.current = true;
    setPinNotice(null);
    try {
      const result = await submitControllerPin(controllerPin);
      if (result.ok) setControllerPin('');
      // A host status change can arrive before the command reply.
      if (!pending.current) return;
      pending.current = result.ok;
      setPinNotice(result.ok
        ? { text: tr('pair.pinSubmitted'), isError: false, pending: true }
        : { text: result.error ?? tr('pair.submitFailed'), isError: true });
    } catch {
      if (pending.current) setPinNotice({ text: tr('pair.serviceFailed'), isError: true });
      pending.current = false;
    } finally {
      setSubmitting(false);
    }
  }

  return { controllerPin, setControllerPin, submitting, pinNotice, submit };
}
