import { tr } from '@/i18n';
import { matchesDevice } from '@/store/stageSessions';
import { useStageLaunches } from '@/store/useStageLaunches';
import { useEffect } from 'react';
import { ThemeMenu } from './ThemeMenu';
import {
  ArrowLeft,
  Loader2,
  Monitor,
  RefreshCw,
} from 'lucide-react';
import { Button } from '@/components/ui/Primitives';
import { useWorkbenchStore, type WorkbenchSection } from '@/store/useWorkbenchStore';

function sectionTitle(section: WorkbenchSection): string {
  switch (section) {
    case 'controller':
      return tr('nav.remote');
    case 'host':
      return tr('nav.host');
    case 'network':
      return tr('nav.network');
    case 'settings':
      return tr('nav.settings');
  }
}

export function WorkspaceTopbar() {
  const activeSection = useWorkbenchStore(s => s.activeSection);
  const deviceSubView = useWorkbenchStore(s => s.deviceSubView);
  const activeDevice = useWorkbenchStore(s => s.deviceSubView.mode === 'none'
    ? null : s.fleet.find(d => d.device_id === s.deviceSubView.deviceId));
  const launchingSession = useStageLaunches().find(l => activeDevice && matchesDevice(activeDevice, l.pinnedEd25519Hex));
  const { closeDeviceSubView, connectToRemoteDevice, bootstrap } = useWorkbenchStore.getState();
  const page = deviceSubView.mode === 'none' ? sectionTitle(activeSection)
    : { apps: tr('nav.applications'), transfer: tr('nav.files'), terminal: tr('nav.terminal'), settings: tr('nav.streamSettings') }[deviceSubView.mode];
  const heading = activeDevice ? tr('nav.devicePage', page, activeDevice.display_name) : page;
  const title = tr('nav.pageTitle', page, tr('nav.brand'));
  useEffect(() => { document.title = title; }, [title]);

  return (
    <header className="flex h-14 shrink-0 items-center justify-between gap-3 border-b border-vd-border bg-vd-lowest/85 px-4 sm:px-6 backdrop-blur-sm">
      {deviceSubView.mode !== 'none' ? (
        <div className="flex min-w-0 items-center gap-3">
          <Button variant="outline" size="sm" onClick={closeDeviceSubView}>
            <ArrowLeft className="h-3.5 w-3.5" />{tr('nav.back')}</Button>
          <div className="min-w-0">
            <h1 id="workspace-heading" className="truncate font-display text-base font-semibold text-vd-fg">
              {heading}
            </h1>
            {activeDevice && <p className="truncate font-mono text-xs text-vd-muted tabular-nums">
              {activeDevice.endpoint}
            </p>}
          </div>
        </div>
      ) : (
        <h1 id="workspace-heading" className="truncate font-display text-base font-semibold text-vd-fg">
          {heading}
        </h1>
      )}

      <div className="flex shrink-0 items-center gap-2">
        <ThemeMenu />

        {activeDevice && deviceSubView.mode !== 'none' ? (
          <Button
            variant="primary"
            size="sm"
            disabled={!activeDevice.connectable || Boolean(launchingSession)}
            onClick={() => void connectToRemoteDevice(activeDevice, 1)}
          >
            {launchingSession ? (
              <><Loader2 className="h-3.5 w-3.5 animate-spin" />{tr('connection.connecting')}</>
            ) : (
              <><Monitor className="h-3.5 w-3.5" />{tr('nav.openDesktop')}</>
            )}
          </Button>
        ) : (
          <Button
            variant="outline"
            size="icon"
            onClick={() => void bootstrap()}
            aria-label={tr('nav.refreshStatus')}
            title={tr('nav.refresh')}
          >
            <RefreshCw className="h-4 w-4" />
          </Button>
        )}
      </div>
    </header>
  );
}
