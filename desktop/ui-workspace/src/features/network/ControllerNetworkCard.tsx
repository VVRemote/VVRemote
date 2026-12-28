import { tr } from '@/i18n';
import { useEffect, useState } from 'react';
import { AlertTriangle, Cable, CheckCircle2, SlidersHorizontal } from 'lucide-react';
import { Button, Card } from '@/components/ui/Primitives';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { useActiveVisibility } from '@/store/useRuntimeSync';
import { isTcpOrWsPeerUri, streamLabel, webLabels } from '@/lib/networkPreferences';

import { isOfficial, loadServers } from './MeshServers';
import { NetworkEditor } from './NetworkEditor';

const describeError = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function ControllerNetworkCard() {
  const natDiagnostics = useWorkbenchStore((s) => s.natDiagnostics);
  const hostConfig = useWorkbenchStore((s) => s.hostConfig);
  const uiActive = useActiveVisibility();
  const snapshot = useWorkbenchStore((s) => s.controllerNetwork);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState('');
  const [saved, setSaved] = useState(false);

  const [applyingFallback, setApplyingFallback] = useState(false);

  const configuredServers = loadServers(hostConfig, String(hostConfig.easytier_peers ?? ''));
  const hasTcpWsRelay =
    hostConfig.easytier_transport_policy !== 'strict_p2p' &&
    hostConfig.easytier_p2p_only !== true &&
    hostConfig.easytier_enable_relay !== false &&
    configuredServers.some((srv) => srv.enabled && srv.allowRelay && !isOfficial(srv.uri) && isTcpOrWsPeerUri(srv.uri));
  const tcpWsFallbackActive = hostConfig.easytier_transport_policy === 'force_relay' && hostConfig.easytier_relay_transport_mode === 'tcp_ws_only';
  const showUdpBlockedBanner = Boolean(natDiagnostics?.fallback_recommended);

  async function enableTcpWsFallback() {
    if (!hasTcpWsRelay || hostConfig.easytier_transport_policy === 'strict_p2p' || hostConfig.easytier_p2p_only === true || hostConfig.easytier_enable_relay === false) return;
    setError('');
    setApplyingFallback(true);
    try {
      await useWorkbenchStore.getState().commitScopedConfigPatch({
        easytier_transport_policy: 'force_relay',
        easytier_relay_transport_mode: 'tcp_ws_only',
        easytier_need_p2p: false,
        easytier_sym_hole_punching: false,
        easytier_p2p_only: false,
        easytier_enable_relay: true,
      });
      setSaved(true);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setApplyingFallback(false);
    }
  }

  async function refresh() {
    setError('');
    try {
      await useWorkbenchStore.getState().refreshControllerAdapterSnapshot();
    } catch (e) {
      setError(describeError(e));
    }
  }

  useEffect(() => {
    if (snapshot) setError('');
    else if (uiActive) void refresh();
  }, [snapshot, uiActive]);

  return (
    <Card className="flex flex-wrap items-center justify-between gap-3 p-4">
      <div className="flex min-w-0 flex-1 items-start gap-3">
        <Cable className="mt-0.5 h-4 w-4 shrink-0 text-vd-primary" />
        <div className="min-w-0 space-y-1">
          <h2 className="flex flex-wrap items-center gap-2 font-display text-sm font-semibold">
            {tr('network.adapter')}
            {saved && (
              <span role="status" className="inline-flex items-center gap-1 text-xs font-normal text-vd-secondary">
                <CheckCircle2 className="h-3.5 w-3.5" />
                {tr('network.saved')}
              </span>
            )}
          </h2>
          {snapshot && (
            <p className="text-xs leading-5 text-vd-muted">
              {tr('network.routeSummary', streamLabel(snapshot), webLabels[snapshot.preferences.web.mode], tr(snapshot.preferences.background_checks ? 'network.enabled' : 'network.disabled'))}
            </p>
          )}
          {showUdpBlockedBanner && (
            <div role="status" className="mt-2 flex flex-wrap items-center justify-between gap-2 rounded-[6px] border border-vd-tertiary/40 bg-vd-container px-3 py-2 text-xs">
              <div className="flex items-start gap-2 min-w-0">
                <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-vd-tertiary" aria-hidden />
                <div className="min-w-0">
                  <p className="font-medium text-vd-fg">{tr('network.udpBlockedTitle')}</p>
                  <p className="text-vd-muted">{tcpWsFallbackActive ? tr('network.udpBlockedActive') : hasTcpWsRelay ? tr('network.udpBlockedReady') : tr('network.udpBlockedNoRelay')}</p>
                </div>
              </div>
              {!tcpWsFallbackActive && hasTcpWsRelay && (
                <Button size="sm" variant="primary" disabled={applyingFallback} onClick={() => void enableTcpWsFallback()}>
                  {tr('network.enableTcpWsFallback')}
                </Button>
              )}
            </div>
          )}
          {snapshot?.web_restart && <p className="text-xs text-vd-tertiary">{tr('network.restartHint')}</p>}
          {error && (
            <p role="alert" className="text-xs text-vd-error">
              {error}
            </p>
          )}
        </div>
      </div>
      <Button
        variant="outline"
        size="sm"
        onClick={() => {
          if (!snapshot) {
            void refresh();
            return;
          }
          setSaved(false);
          setOpen(true);
        }}
        disabled={!snapshot && !error}
      >
        <SlidersHorizontal className="h-3.5 w-3.5" />
        {error ? tr('network.retry') : tr('network.settings')}
      </Button>
      {open && snapshot && (
        <NetworkEditor
          snapshot={snapshot}
          onClose={() => setOpen(false)}
          onSaved={(next) => {
            useWorkbenchStore.setState({
              controllerNetwork: next,
              prewarmEnabled: Boolean(next.preferences.background_checks),
            });
            setOpen(false);
            setSaved(true);
            void useWorkbenchStore.getState().refreshControllerNetwork(next.preferences.background_checks);
          }}
        />
      )}
    </Card>
  );
}
