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
  const {
    activeSection,
    setActiveSection,
    sidebarCollapsed,
    setSidebarCollapsed,
    hostStatus,
    dirtyConfigPatch,
    fleet,
    kickActiveRemoteClient,
  } = useWorkbenchStore();

  const [isCompactBottomNav, setIsCompactBottomNav] = useState(
    () => typeof window !== 'undefined' && window.innerWidth < 768,
  );

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onResize = () => setIsCompactBottomNav(window.innerWidth < 768);
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  const dirtyCount = Object.keys(dirtyConfigPatch).length;
  const remoteOnlineCount = fleet.filter((d) => !d.is_self_host && d.online !== false).length;
  const isHostActiveSession = Boolean(hostStatus?.client_connected);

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
      className={cn(
        'flex h-full shrink-0 flex-col border-r border-vd-border bg-vd-lowest select-none transition-[width] duration-150 ease-out',
        sidebarCollapsed ? 'w-16' : 'w-52',
      )}
    >
      <div
        className={cn(
          'flex h-14 items-center border-b border-vd-border',
          sidebarCollapsed ? 'justify-center px-2' : 'justify-between gap-2.5 px-4',
        )}
      >
        <div className="flex min-w-0 items-center gap-2.5">
          <img src="/vv-remote.svg" alt="" aria-hidden="true" width={32} height={32} className="shrink-0" />
          {!sidebarCollapsed && (
            <span className="truncate font-display text-sm font-semibold text-vd-fg">{tr('nav.brand')}</span>
          )}
        </div>
        {!sidebarCollapsed && (
          <button
            type="button"
            onClick={() => setSidebarCollapsed(true)}
            aria-label={tr('nav.collapseNavigation')}
            title={tr('nav.collapseSidebar')}
            className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[6px] text-vd-muted hover:bg-vd-high hover:text-vd-fg cursor-pointer"
          >
            <PanelLeftClose className="h-4 w-4" />
          </button>
        )}
      </div>

      {sidebarCollapsed && (
        <div className="flex justify-center pt-2">
          <button
            type="button"
            onClick={() => setSidebarCollapsed(false)}
            aria-label={tr('nav.expandNavigation')}
            title={tr('nav.expandSidebar')}
            className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] text-vd-muted hover:bg-vd-high hover:text-vd-fg cursor-pointer"
          >
            <PanelLeftOpen className="h-4 w-4" />
          </button>
        </div>
      )}

      <nav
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
              title={sidebarCollapsed ? label : undefined}
              className={cn(
                'flex w-full items-center rounded-[8px] border text-left transition-colors duration-120 ease-out cursor-pointer',
                sidebarCollapsed ? 'justify-center p-2.5' : 'gap-2.5 px-3 py-2.5',
                active
                  ? 'border-vd-primary/40 bg-vd-primary/15 text-vd-primary'
                  : 'border-transparent text-vd-muted hover:bg-vd-low hover:text-vd-fg',
              )}
            >
              <Icon className="h-4 w-4 shrink-0" />
              {!sidebarCollapsed && (
                <div className="flex min-w-0 flex-1 items-center justify-between gap-1">
                  <span className="truncate text-[0.8125rem] font-medium">{label}</span>
                  {id === 'controller' && remoteOnlineCount > 0 && (
                    <span className="inline-flex items-center rounded-full border border-vd-border bg-vd-high px-2 py-0.5 font-mono text-xs text-vd-fg tabular-nums">
                      {remoteOnlineCount}
                    </span>
                  )}
                  {id === 'host' && isHostActiveSession && (
                    <Badge tone="emerald" className="px-2 py-0">{tr('nav.incoming')}</Badge>
                  )}
                  {id === 'settings' && dirtyCount > 0 && (
                    <Badge tone="amber" className="px-2 py-0">
                      {dirtyCount}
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
              title={tr('nav.incomingHint')}
              className="flex h-10 w-full items-center justify-center rounded-[8px] border border-vd-error/45 bg-vd-error/12 text-vd-error hover:bg-vd-error/20 cursor-pointer"
            >
              <Unlink className="h-4 w-4" />
            </button>
          ) : (
            <div className="rounded-[8px] border border-vd-secondary/50 bg-vd-secondary/10 px-3 py-2.5 flex items-center justify-between gap-2">
              <span className="inline-flex min-w-0 items-center gap-1.5 text-xs font-semibold text-vd-secondary">
                <span className="h-2 w-2 shrink-0 rounded-full bg-vd-secondary animate-pulse" />
                <span className="truncate">
                  {hostStatus?.active_client_name ? tr('nav.controlledBy', hostStatus.active_client_name) : tr('nav.beingControlled')}
                </span>
              </span>
              <button
                type="button"
                onClick={() => void kickActiveRemoteClient()}
                className="inline-flex shrink-0 items-center gap-1 rounded-[6px] border border-vd-error/40 bg-vd-error/10 px-2 py-0.5 text-xs font-medium text-vd-error hover:bg-vd-error/20 cursor-pointer"
              >
                <Unlink className="h-3 w-3" />{tr('nav.disconnect')}</button>
            </div>
          )}
        </div>
      )}
    </aside>
  );
}
