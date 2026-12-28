import { renderUiText, tr, type UiText } from '@/i18n';
import { useCallback, useEffect, useRef, useState } from 'react';
import { hasTauriInternals } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { dispatchHostFilesToController } from './dispatchHostFiles';

export const CONTROLLER_NATIVE_DROP_EVENT = 'vvremote:controller-native-drop';

// The transfer view may still be loading when the OS delivers the drop.
// Retain it only for the original route and paired device identity.
let pendingDrop: { id: string; pin: string; paths: string[] } | undefined;

function discardUnrelatedDrop() {
  if (!pendingDrop) return;
  const { activeSection, deviceSubView, fleet } = useWorkbenchStore.getState();
  const { id, pin } = pendingDrop;
  if (activeSection !== 'controller' || deviceSubView.mode !== 'transfer' || deviceSubView.deviceId !== id || !fleet.some((d) => d.device_id === id && d.paired && d.ed25519_pubkey_hex === pin)) {
    pendingDrop = undefined;
  }
}

export function takeNativeDrop(id?: string, pin?: string) {
  discardUnrelatedDrop();
  if (!pendingDrop || id !== pendingDrop.id || pin !== pendingDrop.pin) return [];
  const { paths } = pendingDrop;
  pendingDrop = undefined;
  return paths;
}

function queueNativeDrop(id: string, pin: string, paths: string[]) {
  pendingDrop ??= { id, pin, paths: [] };
  pendingDrop.paths.push(...paths);
  window.dispatchEvent(new Event(CONTROLLER_NATIVE_DROP_EVENT));
}

export interface DropOverlayBanner {
  readonly text: string;
  isError?: boolean;
}

export function useDesktopFileDropRouter() {
  const [dragging, setDragging] = useState(false);
  const [bannerState, setBannerState] = useState<{ msg: UiText; isError?: boolean } | null>(null);
  const timerRef = useRef<number | null>(null);

  const clearBannerTimer = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const dismissBanner = useCallback(() => {
    clearBannerTimer();
    setBannerState(null);
  }, [clearBannerTimer]);

  useEffect(() => {
    if (!hasTauriInternals()) return;
    let disposed = false;
    const unlisteners = [useWorkbenchStore.subscribe(discardUnrelatedDrop)];

    const showBanner = (msg: UiText, isError?: boolean) => {
      clearBannerTimer();
      setBannerState({ msg, isError });
      if (!isError) {
        timerRef.current = window.setTimeout(() => {
          timerRef.current = null;
          setBannerState(null);
        }, 4200);
      }
    };

    void import('@tauri-apps/api/event').then(async ({ listen }) => {
      if (disposed) return;
      const unDrag = await listen<boolean>('vibe://file-drag', (ev) => {
        if (!disposed) setDragging(Boolean(ev.payload));
      });
      if (disposed) return unDrag();
      unlisteners.push(unDrag);
      const unDrop = await listen<string[]>('vibe://file-drop', async (ev) => {
        if (disposed) return;
        setDragging(false);
        const paths = (ev.payload ?? []).map((p) => p.trim()).filter(Boolean);
        if (paths.length === 0) return;

        const st = useWorkbenchStore.getState();
        const inControllerTransfer = st.activeSection === 'controller' && st.deviceSubView.mode === 'transfer';

        if (inControllerTransfer) {
          const target = st.fleet.find((d) => d.paired && d.device_id === st.deviceSubView.deviceId);
          if (target) queueNativeDrop(target.device_id, target.ed25519_pubkey_hex, paths);
          return;
        }

        if (st.hostStatus?.client_connected) {
          const res = await dispatchHostFilesToController(paths);
          if (disposed) return;
          showBanner({ raw: res.text }, res.isError);
          return;
        }

        const pairedTargets = st.fleet.filter((d) => !d.is_self_host && d.paired);
        if (st.activeSection === 'controller' && pairedTargets.length === 1) {
          const target = pairedTargets[0];
          st.openDeviceSubView(target.device_id, 'transfer');
          queueNativeDrop(target.device_id, target.ed25519_pubkey_hex, paths);
          return;
        }

        showBanner({ id: 'drop.noConnection' }, true);
      });
      if (disposed) return unDrop();
      unlisteners.push(unDrop);
    });

    return () => {
      disposed = true;
      pendingDrop = undefined;
      clearBannerTimer();
      for (const fn of unlisteners) fn();
    };
  }, [clearBannerTimer]);

  const dragHint = useWorkbenchStore((s) =>
    !dragging
      ? ''
      : s.activeSection === 'controller' && s.deviceSubView.mode === 'transfer'
        ? tr('drop.toHost')
        : s.hostStatus?.client_connected
          ? tr('drop.toController', s.hostStatus.active_client_name ?? tr('push.current'))
          : tr('drop.files'),
  );

  const banner: DropOverlayBanner | null = bannerState ? { text: renderUiText(bannerState.msg), isError: bannerState.isError } : null;
  return { dragging, dragHint, banner, dismissBanner };
}
