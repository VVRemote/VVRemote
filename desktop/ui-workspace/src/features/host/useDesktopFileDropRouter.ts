import { tr } from '@/i18n';
import { useEffect, useState } from 'react';
import { dispatchHostFilesToController } from '@/features/host/HostFilePushCard';
import { hasTauriInternals } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

export const CONTROLLER_NATIVE_DROP_EVENT = 'vvremote:controller-native-drop';

export interface DropOverlayBanner {
  text: string;
  isError?: boolean;
}

export function useDesktopFileDropRouter() {
  const [dragging, setDragging] = useState(false);
  const [banner, setBanner] = useState<DropOverlayBanner | null>(null);

  useEffect(() => {
    if (!hasTauriInternals()) return;
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    void import('@tauri-apps/api/event').then(async ({ listen }) => {
      if (disposed) return;
      const unDrag = await listen<boolean>('vibe://file-drag', (ev) => {
        if (!disposed) setDragging(Boolean(ev.payload));
      });
      const unDrop = await listen<string[]>('vibe://file-drop', async (ev) => {
        if (disposed) return;
        setDragging(false);
        const paths = (ev.payload ?? []).map((p) => p.trim()).filter(Boolean);
        if (paths.length === 0) return;

        const st = useWorkbenchStore.getState();
        const inControllerTransfer =
          st.activeSection === 'controller' && st.deviceSubView.mode === 'transfer';

        if (inControllerTransfer) {
          window.dispatchEvent(
            new CustomEvent<string[]>(CONTROLLER_NATIVE_DROP_EVENT, { detail: paths }),
          );
          return;
        }

        if (st.hostStatus?.client_connected) {
          const res = await dispatchHostFilesToController(paths);
          setBanner({ text: res.text, isError: res.isError });
          window.setTimeout(() => setBanner(null), 4200);
          return;
        }

        const pairedTargets = st.fleet.filter((d) => !d.is_self_host && d.paired);
        if (st.activeSection === 'controller' && pairedTargets.length === 1) {
          const target = pairedTargets[0];
          st.openDeviceSubView(target.device_id, 'transfer');
          window.setTimeout(() => {
            window.dispatchEvent(
              new CustomEvent<string[]>(CONTROLLER_NATIVE_DROP_EVENT, { detail: paths }),
            );
          }, 60);
          return;
        }

        setBanner({
          text: tr('drop.noConnection'),
          isError: true,
        });
        window.setTimeout(() => setBanner(null), 4200);
      });
      unlisteners.push(unDrag, unDrop);
    });

    return () => {
      disposed = true;
      for (const fn of unlisteners) fn();
    };
  }, []);

  const st = useWorkbenchStore();
  const dragHint =
    st.activeSection === 'controller' && st.deviceSubView.mode === 'transfer'
      ? tr('drop.toHost')
      : st.hostStatus?.client_connected
        ? tr('drop.toController', st.hostStatus.active_client_name ?? tr('push.current'))
        : tr('drop.files');

  return { dragging, dragHint, banner };
}
