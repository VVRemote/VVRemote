import { tr, useI18n } from '@/i18n';
import { lazy, Suspense, useEffect, useRef } from 'react';
import { X } from 'lucide-react';
import { WorkspaceSidebar } from '@/components/layout/WorkspaceSidebar';
import { WorkspaceTopbar } from '@/components/layout/WorkspaceTopbar';
import { ExitConfirmation } from '@/components/layout/ExitConfirmation';
import { ControllerWorkbenchView } from '@/features/controller/ControllerWorkbenchView';
import { useDesktopFileDropRouter } from '@/features/host/useDesktopFileDropRouter';
import { AppUpdateBanner } from '@/features/update/AppUpdateBanner';
import { useRuntimeSync } from '@/store/useRuntimeSync';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { paintTheme } from '@/store/workbenchTypes';

const DeviceAppListView = lazy(() => import('@/features/controller/DeviceDetailViews')
  .then(m => ({ default: m.DeviceAppListView })));
const DeviceTransferView = lazy(() => import('@/features/controller/ScreenWallAndToolsView')
  .then(m => ({ default: m.DeviceTransferView })));
const ControllerSettingsCard = lazy(() => import('@/features/controller/ControllerSettingsCard')
  .then(m => ({ default: m.ControllerSettingsCard })));
const HostCenterView = lazy(() => import('@/features/host/HostCenterView')
  .then(m => ({ default: m.HostCenterView })));
const NetworkDiagnosticsView = lazy(() => import('@/features/network/NetworkDiagnosticsView')
  .then(m => ({ default: m.NetworkDiagnosticsView })));
const HostSettingsCenterView = lazy(() => import('@/features/host/HostSettingsCenterView')
  .then(m => ({ default: m.HostSettingsCenterView })));

function Loading() {
  return <div role="status" className="rounded-[8px] border border-vd-border bg-vd-low p-8 text-center text-xs text-vd-muted">{tr('common.loading')}</div>;
}

function RuntimeSync() {
  useRuntimeSync();
  return null;
}

export function App() {
  useI18n();
  const ready = useWorkbenchStore(s => s.ready);
  const controllerReady = useWorkbenchStore(s => s.controllerReady);
  const activeSection = useWorkbenchStore(s => s.activeSection);
  const deviceSubView = useWorkbenchStore(s => s.deviceSubView);
  const theme = useWorkbenchStore(s => s.theme);
  const { hydratePreferences, setSidebarCollapsed, bootstrap } = useWorkbenchStore.getState();
  const autoCollapsedRef = useRef(false);
  const mainRef = useRef<HTMLElement>(null);
  const bannerRef = useRef<HTMLDivElement>(null);
  const route = `${activeSection}/${deviceSubView.mode}/${deviceSubView.deviceId ?? ''}`;
  const previousRoute = useRef(route);
  const { dragging, dragHint, banner, dismissBanner } = useDesktopFileDropRouter();

  const handleDismissBanner = () => {
    const focusedInside = bannerRef.current?.contains(document.activeElement) ?? false;
    dismissBanner();
    if (focusedInside) mainRef.current?.focus({ preventScroll: true });
  };

  useEffect(() => {
    if (previousRoute.current === route) return;
    previousRoute.current = route;
    if (!mainRef.current) return;
    mainRef.current.scrollTop = 0;
    if (!document.querySelector('dialog[open]')) mainRef.current.focus({ preventScroll: true });
  }, [route]);

  useEffect(() => {
    hydratePreferences();
    void bootstrap();
  }, [hydratePreferences, bootstrap]);

  useEffect(() => {
    if (theme !== 'system') return;
    const media = window.matchMedia?.('(prefers-color-scheme: light)');
    if (!media) return;
    const repaint = () => {
      if (useWorkbenchStore.getState().theme === 'system') paintTheme('system', media.matches);
    };
    repaint();
    media.addEventListener?.('change', repaint);
    return () => media.removeEventListener?.('change', repaint);
  }, [theme]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const syncViewportDensity = () => {
      if (window.innerWidth < 950 && window.innerWidth >= 768) {
        if (!useWorkbenchStore.getState().sidebarCollapsed) {
          autoCollapsedRef.current = true;
          setSidebarCollapsed(true);
        }
      } else if (window.innerWidth >= 1120 && autoCollapsedRef.current) {
        autoCollapsedRef.current = false;
        setSidebarCollapsed(false);
      }
    };
    syncViewportDensity();
    window.addEventListener('resize', syncViewportDensity);
    return () => window.removeEventListener('resize', syncViewportDensity);
  }, [setSidebarCollapsed]);

  return (
    <div className="relative flex h-screen w-screen overflow-hidden bg-vd-surface text-vd-fg">
      <RuntimeSync />
      <a href="#workspace-main"
        className="fixed left-3 top-3 z-50 -translate-y-[200%] rounded-md bg-vd-primary px-3 py-2 text-sm text-vd-on-primary focus:translate-y-0"
        onClick={event => { event.preventDefault(); mainRef.current?.focus(); }}>
        {tr('nav.skipToMain')}
      </a>
      {dragging && (
        <div className="pointer-events-none fixed inset-3 z-50 flex items-center justify-center rounded-[10px] border-2 border-dashed border-vd-primary bg-vd-surface/85 backdrop-blur-xs">
          <span role="status" className="rounded-[6px] bg-vd-high px-4 py-2 text-sm font-medium text-vd-fg shadow-md">
            {dragHint}
          </span>
        </div>
      )}
      <div
        ref={bannerRef}
        className={banner
          ? `fixed bottom-4 right-4 z-50 flex max-w-[90vw] items-start gap-2 rounded-[6px] border px-3.5 py-2 text-xs shadow-md ${
            banner.isError
              ? 'border-vd-error/45 bg-vd-high text-vd-error'
              : 'border-vd-secondary/45 bg-vd-high text-vd-secondary'
          }`
          : 'sr-only'}
      >
        <p role="status" className="min-w-0 flex-1 break-words py-1 empty:sr-only">
          {banner && !banner.isError ? banner.text : null}
        </p>
        {banner?.isError && (
          <p role="alert" className="min-w-0 flex-1 break-words py-1">
            {banner.text}
          </p>
        )}
        {banner && (
          <button
            type="button"
            aria-label={tr('common.dismissNotice')}
            onClick={handleDismissBanner}
            className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[4px] text-vd-muted transition-colors duration-120 hover:bg-vd-highest hover:text-vd-fg cursor-pointer"
          >
            <X aria-hidden="true" className="h-3.5 w-3.5" />
          </button>
        )}
      </div>
      <WorkspaceSidebar />
      <div className="flex min-w-0 flex-1 flex-col">
        <WorkspaceTopbar />
        <AppUpdateBanner />
        <main id="workspace-main" aria-labelledby="workspace-heading" ref={mainRef} tabIndex={0}
          className="vd-scroll flex-1 scroll-pb-16 overflow-y-auto p-4 pb-20 sm:p-6 sm:pb-20 md:scroll-pb-0 md:pb-6">
          <div className="mx-auto max-w-6xl">
            {!ready && !(controllerReady && activeSection === 'controller') ? (
              <Loading />
            ) : (
              <Suspense fallback={<Loading />}>
                {activeSection === 'controller' && deviceSubView.mode === 'none' && (
                  <ControllerWorkbenchView />
                )}
                {activeSection === 'controller' && deviceSubView.mode === 'apps' && (
                  <DeviceAppListView />
                )}
                {activeSection === 'controller' && deviceSubView.mode === 'transfer' && (
                  <DeviceTransferView />
                )}
                {activeSection === 'controller' && deviceSubView.mode === 'settings' && (
                  <ControllerSettingsCard key={deviceSubView.deviceId} />
                )}
                {activeSection === 'host' && <HostCenterView />}
                {activeSection === 'network' && <NetworkDiagnosticsView />}
                {activeSection === 'settings' && <HostSettingsCenterView />}
              </Suspense>
            )}
          </div>
        </main>
      </div>
      <ExitConfirmation />
    </div>
  );
}
