import { tr, type Message } from '@/i18n';
import { useCallback, useEffect, useRef, useState } from 'react';
import { hasTauriInternals, normalizeControllerPin, type HostPinPairing, type HostStatusSnapshot } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

type Notice = { id: Message; isError: boolean };
type Submission = { before: HostStatusSnapshot | null; attempt?: string };
const outcomes: Partial<Record<HostPinPairing['state'], Message>> = {
  paired: 'pair.paired',
  failed: 'pair.pinFailed',
  cancelled: 'pair.pinCancelled',
  expired: 'pair.pinExpired',
};
const errors = {
  not_waiting: 'pair.pinNotWaiting',
  unavailable: 'pair.pinUnavailable',
  busy: 'pair.pinBusy',
} as const;

export function useHostPinStatus() {
  const hostStatus = useWorkbenchStore((s) => s.hostStatus);
  const pairedClients = useWorkbenchStore((s) => s.pairedClients);
  const pollHostRuntimeState = useWorkbenchStore((s) => s.pollHostRuntimeState);
  const submitControllerPin = useWorkbenchStore((s) => s.submitControllerPin);
  const captureLocalHostPreview = useWorkbenchStore((s) => s.captureLocalHostPreview);
  const [controllerPin, setInput] = useState('');
  const [notice, setNotice] = useState<Notice | null>(null);
  const [pending, setPending] = useState<Submission | null>(null);
  const active = useRef<Submission | null>(null);
  const status = hostStatus?.pin_pairing;
  const offline = hostStatus?.ipc_connected === false || hostStatus?.host_enabled === false || hostStatus?.quic_running === false;
  const waiting = !offline && status?.state === 'waiting' ? status.attempt_id : undefined;
  const connected = !!hostStatus?.client_connected;
  const keys = pairedClients.map((c) => c.ed25519_pubkey_hex.toLowerCase());
  const previous = useRef({ connected, keys: new Set(keys) });

  // Connection and list changes refresh the preview only. They may belong
  // to QR pairing, another device, or a host poll recovering from an error.
  useEffect(() => {
    const was = previous.current;
    const justConnected = connected && !was.connected;
    const added = keys.some((key) => !was.keys.has(key));
    previous.current = { connected, keys: new Set(keys) };
    if (!justConnected && !added) return;
    if (hasTauriInternals() && hostStatus?.ipc_connected && hostStatus.os_family !== 'macos') {
      void captureLocalHostPreview();
    }
  }, [connected, pairedClients, hostStatus?.ipc_connected, hostStatus?.os_family, captureLocalHostPreview]);

  const finish = useCallback((id: Message) => {
    active.current = null;
    setPending(null);
    if (id === 'pair.paired') useWorkbenchStore.setState({ pairingDeviceName: '' });
    if (id !== 'pair.pinNotWaiting') setInput('');
    setNotice({ id, isError: id !== 'pair.paired' });
  }, []);

  useEffect(
    () => () => {
      active.current = null;
    },
    [],
  );
  useEffect(() => {
    if (waiting) setNotice(null);
  }, [waiting]);

  useEffect(() => {
    if (!pending || hostStatus === pending.before) return;
    if (offline) {
      finish('pair.pinUnavailable');
      return;
    }
    // A status poll can finish before the submission response. Wait for
    // the response's ID and compare it with the latest snapshot.
    if (!pending.attempt || !status) return;
    const prior = pending.before?.pin_pairing;
    // A poll already in flight can replay the preceding request, even
    // after the host has accepted the new one. It cannot end this attempt.
    if (status.attempt_id !== pending.attempt && prior?.attempt_id === status.attempt_id) return;
    const outcome = outcomes[status.state];
    if (status.attempt_id === pending.attempt && outcome) {
      finish(outcome);
    } else if (status.state === 'idle' || status.attempt_id !== pending.attempt) {
      if (waiting) {
        active.current = null;
        setPending(null);
      } else {
        finish('pair.pinCancelled');
      }
    }
  }, [pending, hostStatus, offline, status, waiting, finish]);

  useEffect(() => {
    if (!pending) return;
    const timeout = window.setTimeout(() => {
      if (active.current !== pending) return;
      finish('pair.pinUnconfirmed');
    }, 15000);
    const polls = pending.attempt
      ? [300, 950].map((ms) =>
          window.setTimeout(() => {
            if (document.visibilityState === 'visible') void pollHostRuntimeState();
          }, ms),
        )
      : [];
    return () => {
      window.clearTimeout(timeout);
      for (const id of polls) window.clearTimeout(id);
    };
  }, [pending, pollHostRuntimeState, finish]);

  useEffect(() => {
    if (!notice || notice.isError) return;
    const timeout = window.setTimeout(() => setNotice(null), 6000);
    return () => window.clearTimeout(timeout);
  }, [notice]);

  const dismissNotice = useCallback(() => {
    setNotice(null);
  }, []);

  function setControllerPin(value: string) {
    const digits = normalizeControllerPin(value);
    setInput(digits ?? '');
    setNotice(digits === null ? { id: 'errors.invalidPin', isError: true } : null);
  }

  async function submit() {
    if (controllerPin.length !== 6 || active.current) return;
    const request = { before: hostStatus };
    active.current = request;
    setPending(request);
    setNotice(null);
    try {
      const result = await submitControllerPin(controllerPin);
      if (active.current !== request) return;
      if (!result.ok) {
        finish((result.reason && errors[result.reason]) || 'pair.submitFailed');
        return;
      }
      setInput('');
      if (typeof result.attempt_id !== 'string' || !result.attempt_id) {
        finish('pair.pinUnconfirmed');
        return;
      }
      const submitted = { ...request, attempt: result.attempt_id };
      active.current = submitted;
      setPending(submitted);
    } catch {
      if (active.current !== request) return;
      finish('pair.serviceFailed');
    }
  }

  const message = pending ? (pending.attempt ? 'pair.pinSubmitted' : 'pair.pinSending') : (notice?.id ?? (waiting ? 'pair.pinWaiting' : null));
  const pinNotice = message
    ? {
        text: tr(message),
        isError: !!notice?.isError,
        pending: !!pending,
        invalid: message === 'errors.invalidPin' || message === 'pair.pinFailed',
      }
    : null;
  return { controllerPin, setControllerPin, submitting: !!pending, pinNotice, dismissNotice, submit };
}
