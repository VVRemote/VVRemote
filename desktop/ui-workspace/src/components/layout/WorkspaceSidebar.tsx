import { tr } from '@/i18n';
import { useEffect, useState } from 'react';
import {
  Monitor,
  Network,
  PanelLeftClose,
  PanelLeftOpen,
  ShieldCheck,
  SlidersHorizontal,
  Unlink,
} from 'lucide-react';
import { Badge } from '@/components/ui/Primitives';
import { cn } from '@/lib/utils';
import { useWorkbenchStore, type WorkbenchSection } from '@/store/useWorkbenchStore';

export const NAV_ITEMS: Array<{
  id: WorkbenchSection;
  readonly label: string;
  Icon: typeof Monitor;
}> = [
  { id: 'controller', get label() { return tr('nav.remote'); }, Icon: Monitor },
  { id: 'host', get label() { return tr('nav.host'); }, Icon: ShieldCheck },
  { id: 'network', get label() { return tr('nav.network'); }, Icon: Network },
  { id: 'settings', get label() { return tr('nav.settings'); }, Icon: SlidersHorizontal },
];

export function WorkspaceSidebar() {
  const activeSection = useWorkbenchStore(s => s.activeSection);
  const sidebarCollapsed = useWorkbenchStore(s => s.sidebarCollapsed);
  const dirtyCount = useWorkbenchStore(s => Object.keys(s.dirtyConfigPatch).length);
  const remoteOnlineCount = useWorkbenchStore(s => s.fleet.reduce(
    (count, d) => count + Number(!d.is_self_host && d.online !== false), 0));
  const isHostActiveSession = useWorkbenchStore(s => Boolean(s.hostStatus?.client_connected));
  const activeClientName = useWorkbenchStore(s => s.hostStatus?.active_client_name);
  const { setActiveSection, setSidebarCollapsed, kickActiveRemoteClient } = useWorkbenchStore.getState();

  const [isCompactBottomNav, setIsCompactBottomNav] = useState(
    () => typeof window !== 'undefined' && window.innerWidth < 768,
  );

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onResize = () => setIsCompactBottomNav(window.innerWidth < 768);
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  if (isCompactBottomNav) {
    return (
      <nav
        aria-label={tr('nav.workspace')}
        className="fixed bottom-0 left-0 right-0 z-30 flex h-14 items-center justify-around border-t border-vd-border bg-vd-lowest/95 px-2 backdrop-blur-md"
      >
        {NAV_ITEMS.map(({ id, label, Icon }) => {
          const active = activeSection === id;
          return (
            <button
              key={id}
              type="button"
              onClick={() => setActiveSection(id)}
              aria-current={active ? 'page' : undefined}
              className={cn(
                'flex flex-col items-center justify-center gap-0.5 px-3 py-1 text-xs cursor-pointer',
                active ? 'text-vd-primary font-medium' : 'text-vd-muted hover:text-vd-fg',
              )}
            >
              <Icon className="h-4 w-4" />
              <span>{label}</span>
            </button>
          );
        })}
      </nav>
    );
  }

  return (
    <aside
      aria-label={tr('nav.brand')}
      className={cn(
        'flex h-full shrink-0 flex-col border-r border-vd-border bg-vd-lowest select-none transition-[width] duration-150 ease-out',
        sidebarCollapsed ? 'w-16' : 'w-52',
      )}
    >
      <div className={cn('flex items-center', sidebarCollapsed
        ? 'flex-col gap-2' : 'h-14 justify-between gap-2.5 border-b border-vd-border px-4')}>
        <div className={cn('flex min-w-0 items-center gap-2.5',
          sidebarCollapsed && 'h-14 w-full justify-center border-b border-vd-border px-2')}>
          <img src="/vv-remote.svg" alt="" aria-hidden="true" width={32} height={32} className="shrink-0" />
          {!sidebarCollapsed && (
            <span className="truncate font-display text-sm font-semibold text-vd-fg">{tr('nav.brand')}</span>
          )}
        </div>
        <button
          type="button"
          onClick={() => setSidebarCollapsed(!sidebarCollapsed)}
          aria-label={tr(sidebarCollapsed ? 'nav.expandNavigation' : 'nav.collapseNavigation')}
          aria-controls="workspace-navigation"
          aria-expanded={!sidebarCollapsed}
          title={tr(sidebarCollapsed ? 'nav.expandSidebar' : 'nav.collapseSidebar')}
          className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[6px] text-vd-muted hover:bg-vd-high hover:text-vd-fg cursor-pointer"
        >
          {sidebarCollapsed ? <PanelLeftOpen aria-hidden className="h-4 w-4" /> : <PanelLeftClose aria-hidden className="h-4 w-4" />}
        </button>
      </div>

      <nav
        id="workspace-navigation" tabIndex={0}
        aria-label={tr('nav.workspace')}
        className="vd-scroll flex-1 flex flex-col gap-1 overflow-y-auto p-3"
      >
        {NAV_ITEMS.map(({ id, label, Icon }) => {
          const active = activeSection === id;
          return (
            <button
              key={id}
              type="button"
              onClick={() => setActiveSection(id)}
              aria-current={active ? 'page' : undefined}
              aria-label={sidebarCollapsed ? label : undefined}
              title={sidebarCollapsed ? label : undefined}
              className={cn(
                'flex w-full items-center rounded-[8px] border text-left transition-colors duration-120 ease-out cursor-pointer',
                sidebarCollapsed ? 'justify-center p-2.5' : 'gap-2.5 px-3 py-2.5',
                active
                  ? 'border-vd-primary bg-vd-primary-box text-vd-on-primary-box'
                  : 'border-transparent text-vd-muted hover:bg-vd-low hover:text-vd-fg',
              )}
            >
              <Icon className="h-4 w-4 shrink-0" />
              {!sidebarCollapsed && (
                <div className="flex min-w-0 flex-1 items-center justify-between gap-1">
                  <span className="truncate text-[0.8125rem] font-medium">{label}</span>
                  {id === 'controller' && remoteOnlineCount > 0 && (
                    <span className="inline-flex items-center rounded-full border border-vd-border bg-vd-high px-2 py-0.5 font-mono text-xs text-vd-fg tabular-nums">
                      <span aria-hidden>{remoteOnlineCount}</span>
                      <span className="sr-only">{tr('nav.onlineDevices', remoteOnlineCount)}</span>
                    </span>
                  )}
                  {id === 'host' && isHostActiveSession && (
                    <Badge tone="emerald" className="px-2 py-0">{tr('nav.incoming')}</Badge>
                  )}
                  {id === 'settings' && dirtyCount > 0 && (
                    <Badge tone="amber" className="px-2 py-0">
                      <span aria-hidden>{dirtyCount}</span>
                      <span className="sr-only">{tr('advanced.unsaved', dirtyCount)}</span>
                    </Badge>
                  )}
                </div>
              )}
            </button>
          );
        })}
      </nav>

      {isHostActiveSession && (
        <div className="border-t border-vd-border p-3">
          {sidebarCollapsed ? (
            <button
              type="button"
              onClick={() => void kickActiveRemoteClient()}
              aria-label={tr('nav.disconnect')}
              title={tr('nav.incomingHint')}
              className="flex h-10 w-full items-center justify-center rounded-[8px] border border-vd-error bg-vd-error-box text-vd-on-error-box hover:bg-vd-error hover:text-vd-on-error cursor-pointer"
            >
              <Unlink className="h-4 w-4" />
            </button>
          ) : (
            <div className="rounded-[8px] border border-vd-secondary/50 bg-vd-secondary/10 px-3 py-2.5 flex items-center justify-between gap-2">
              <span role="status" className="inline-flex min-w-0 items-center gap-1.5 text-xs font-semibold text-vd-secondary">
                <span className="h-2 w-2 shrink-0 rounded-full bg-vd-secondary animate-pulse" />
                <span className="truncate">
                  {activeClientName ? tr('nav.controlledBy', activeClientName) : tr('nav.beingControlled')}
                </span>
              </span>
              <button
                type="button"
                onClick={() => void kickActiveRemoteClient()}
                className="inline-flex shrink-0 items-center gap-1 rounded-[6px] border border-vd-error bg-vd-error-box px-2 py-0.5 text-xs font-medium text-vd-on-error-box hover:bg-vd-error hover:text-vd-on-error cursor-pointer"
              >
                <Unlink className="h-3 w-3" />{tr('nav.disconnect')}</button>
            </div>
          )}
        </div>
      )}
    </aside>
  );
}
