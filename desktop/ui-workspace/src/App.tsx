import { tr } from '@/i18n';
import { useEffect, useRef } from 'react';
import { hasTauriInternals } from '@/lib/tauriBridge';
import { WorkspaceSidebar } from '@/components/layout/WorkspaceSidebar';
import { WorkspaceTopbar } from '@/components/layout/WorkspaceTopbar';
import { ExitConfirmation } from '@/components/layout/ExitConfirmation';
import { ControllerSettingsCard } from '@/features/controller/ControllerSettingsCard';
import { ControllerWorkbenchView } from '@/features/controller/ControllerWorkbenchView';
import { DeviceAppListView, DeviceTransferView } from '@/features/controller/DeviceDetailViews';
import { HostCenterView } from '@/features/host/HostCenterView';
import { HostSettingsCenterView } from '@/features/host/HostSettingsCenterView';
import { useDesktopFileDropRouter } from '@/features/host/useDesktopFileDropRouter';
import { NetworkDiagnosticsView } from '@/features/network/NetworkDiagnosticsView';
import { AppUpdateBanner } from '@/features/update/AppUpdateBanner';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { paintTheme } from '@/store/workbenchTypes';

export function App() {
  const {
    ready,
    controllerReady,
    activeSection,
    deviceSubView,
    hydratePreferences,
    theme,
    setSidebarCollapsed,
    bootstrap,
    pollHostRuntimeState,
    prewarmEnabled,
    refreshControllerNetwork,
  } = useWorkbenchStore();
  const autoCollapsedRef = useRef(false);
  const { dragging, dragHint, banner } = useDesktopFileDropRouter();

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
    if (!ready || !hasTauriInternals()) return;
    const tick = () => {
      if (document.visibilityState === 'visible') {
        void pollHostRuntimeState();
      }
    };
    const timer = window.setInterval(tick, 1800);
    window.addEventListener('focus', tick);
    document.addEventListener('visibilitychange', tick);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener('focus', tick);
      document.removeEventListener('visibilitychange', tick);
    };
  }, [ready, pollHostRuntimeState]);

  useEffect(() => {
    if (!ready || !prewarmEnabled) return;
    let lastRefresh = Date.now();
    const refresh = () => {
      if (document.visibilityState !== 'visible' || Date.now() - lastRefresh < 16_000) return;
      lastRefresh = Date.now();
      void refreshControllerNetwork();
    };
    window.addEventListener('focus', refresh);
    window.addEventListener('pointerover', refresh);
    return () => {
      window.removeEventListener('focus', refresh);
      window.removeEventListener('pointerover', refresh);
    };
  }, [ready, prewarmEnabled, refreshControllerNetwork]);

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
      {dragging && (
        <div className="pointer-events-none fixed inset-3 z-50 flex items-center justify-center rounded-[10px] border-2 border-dashed border-vd-primary bg-vd-surface/85 backdrop-blur-xs">
          <span className="rounded-[6px] bg-vd-high px-4 py-2 text-sm font-medium text-vd-fg shadow-md">
            {dragHint}
          </span>
        </div>
      )}
      {banner && (
        <div
          className={`fixed bottom-4 right-4 z-50 rounded-[6px] border px-3.5 py-2 text-xs shadow-md ${
            banner.isError
              ? 'border-vd-error/45 bg-vd-high text-vd-error'
              : 'border-vd-secondary/45 bg-vd-high text-vd-secondary'
          }`}
        >
          {banner.text}
        </div>
      )}
      <WorkspaceSidebar />
      <div className="flex min-w-0 flex-1 flex-col">
        <WorkspaceTopbar />
        <AppUpdateBanner />
        <main className="vd-scroll flex-1 overflow-y-auto p-4 pb-20 sm:p-6 md:pb-6">
          <div className="mx-auto max-w-6xl">
            {!ready && !(controllerReady && activeSection === 'controller') ? (
              <div className="rounded-[8px] border border-vd-border bg-vd-low p-8 text-center text-xs text-vd-muted">{tr('common.loading')}</div>
            ) : (
              <>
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
              </>
            )}
          </div>
        </main>
      </div>
      <ExitConfirmation />
    </div>
  );
}
