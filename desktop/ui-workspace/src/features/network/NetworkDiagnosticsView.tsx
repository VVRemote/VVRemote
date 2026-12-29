import { NetworkReportCard } from './NetworkReportCard';
import { HostDebugExport } from '@/features/host/HostDebugExport';
import { tr } from '@/i18n';
import { DEFAULT_EASYTIER_BOOTSTRAP_PEER } from '@/generated/vspConstants';
import { useState } from 'react';
import { StreamPerformanceMetrics } from './StreamPerformanceMetrics';
import { AlertTriangle, CheckCircle2, Copy, Gauge, Network, Plus } from 'lucide-react';
import { Badge, Button, Card, LiveNotice } from '@/components/ui/Primitives';
import { MeshPeerSummary, MeshServerSummary } from './MeshServers';
import { JoinMeshNetworkModal } from '@/features/network/JoinMeshNetworkModal';
import { ControllerNetworkCard } from '@/features/network/ControllerNetworkCard';
import { hasTauriInternals, validateEasyTierUrisLocal } from '@/lib/tauriBridge';
import { cn, formatMicrosToMs } from '@/lib/utils';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

function CheckIndicator({ ok, label }: { ok: boolean; label: string }) {
  const Icon = ok ? CheckCircle2 : AlertTriangle;
  return <Icon role="img" aria-label={tr(ok ? 'diagnostics.checkOk' : 'diagnostics.checkWarning', label)}
    className={cn('h-5 w-5 shrink-0', ok ? 'text-vd-secondary' : 'text-vd-tertiary')} />;
}

export function NetworkDiagnosticsView() {
  const hostStatus = useWorkbenchStore(s => s.hostStatus);
  const hostDiagnostics = useWorkbenchStore(s => s.hostDiagnostics);
  const hostConfig = useWorkbenchStore(s => s.hostConfig);
  const dirtyConfigPatch = useWorkbenchStore(s => s.dirtyConfigPatch);
  const natDiagnostics = useWorkbenchStore(s => s.natDiagnostics);
  const telemetry = useWorkbenchStore(s => s.telemetry);
  const fleet = useWorkbenchStore(s => s.fleet);
  const nodeProbeMetrics = useWorkbenchStore(s => s.nodeProbeMetrics);
  const lastProbeLabel = useWorkbenchStore(s => s.lastProbeLabel);
  const { probeMeshNodes } = useWorkbenchStore.getState();

  const isLiveTauri = hasTauriInternals();
  const currentPeers = String(
    'easytier_peers' in dirtyConfigPatch
      ? dirtyConfigPatch.easytier_peers
      : (hostConfig.easytier_peers ?? DEFAULT_EASYTIER_BOOTSTRAP_PEER),
  );
  const currentMeshName = String(
    'easytier_network_name' in dirtyConfigPatch
      ? dirtyConfigPatch.easytier_network_name
      : (hostConfig.easytier_network_name ?? 'vibe-studio-mesh'),
  );

  const [meshModalOpen, setMeshModalOpen] = useState(false);
  const [probeBanner, setProbeBanner] = useState<{ text: string; summary?: string; isError?: boolean } | null>(null);

  const remoteNodes = fleet.filter((d) => !d.is_self_host);
  const directCount = remoteNodes.filter(
    (d) => d.route_badge === 'lan_direct' || d.route_badge === 'p2p_hole_punched',
  ).length;
  const directRatioPct =
    remoteNodes.length > 0 ? Math.round((directCount / remoteNodes.length) * 100) : 0;

  const stages = [
    { label: tr('diagnostics.capture'), us: telemetry.capture_dur_us ?? 0, tone: 'bg-vd-primary', pattern: '' },
    { label: tr('encoder.section'), us: telemetry.encode_dur_us ?? 0, tone: 'bg-vd-secondary', pattern: 'vd-latency-stripe' },
  ];
  const activeStages = stages.filter((s) => s.us > 0);
  const totalUs = telemetry.host_processing_us ?? stages.reduce((acc, s) => acc + s.us, 0);
  const hasHistory = Boolean(telemetry.experiment_duration_ms);
  const hasActiveTelemetry = !hasHistory && (totalUs > 0 || Boolean(telemetry.requested_fps)) &&
    (!isLiveTauri || Boolean(hostStatus?.client_connected));

  const meshRunning = Boolean(
    hostStatus?.easytier_enabled && (hostDiagnostics?.easytier_running ?? !isLiveTauri),
  );
  const meshConnected = meshRunning && (hostDiagnostics?.easytier_connected ?? !isLiveTauri);
  const meshError = meshRunning && !meshConnected ? (hostDiagnostics?.easytier_error ?? '') : '';
  const meshLocalVip = hostDiagnostics?.easytier_local_ipv4 ?? '';
  const meshPeers = hostDiagnostics?.easytier_peers ?? [];
  const meshActive = meshRunning && meshPeers.length > 0;
  const meshWaiting = hostDiagnostics?.easytier_route_sync_pending
    ? tr(hostDiagnostics.easytier_route_sync_stalled ? 'diagnostics.routeTimeout' : 'diagnostics.syncing')
    : tr('diagnostics.waiting');
  const lanIpDisplay = hostDiagnostics?.lan_ip || (isLiveTauri ? '127.0.0.1' : '100.64.0.11');
  const mappedWanEndpoint = hostStatus?.mapped_wan_endpoint || hostDiagnostics?.mapped_wan_endpoint || '';
  const udpOk = Boolean(hostDiagnostics?.udp_quic_listening ?? hostStatus?.quic_running);
  const encoderLabel = hostDiagnostics?.hw_encoder || (isLiveTauri ? tr('diagnostics.pending') : 'NVENC AV1 / HEVC');
  const captureLabel = hostDiagnostics?.capture_backend || 'dxgi_duplication';
  const encoderOk = captureLabel !== 'offline' && (!isLiveTauri || Boolean(hostDiagnostics?.hw_encoder));
  const stunOk = Boolean(natDiagnostics && natDiagnostics.nat_tier_code > 0 && natDiagnostics.nat_tier_code <= 4);
  const natStatus = natDiagnostics?.upnp_pcp_status || tr('diagnostics.checking');
  const natDetails = [natDiagnostics?.nat_tier_label, natStatus].filter(Boolean).join('\n');

  return (
    <div className="flex flex-col gap-6">
      <section
        aria-label={tr('diagnostics.overview')}
        className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4 items-stretch"
      >
        <Card className="p-4 flex flex-col justify-between gap-1">
          <span className="text-xs font-medium text-vd-muted">{tr('diagnostics.localAddress')}</span>
          <span className="font-mono text-base font-semibold text-vd-primary tabular-nums">
            {lanIpDisplay}
          </span>
          <span role={meshError ? undefined : 'status'} className={cn('text-xs', meshActive ? 'text-vd-secondary' : meshError ? 'text-vd-error' : 'text-vd-muted')}>
            {meshActive
              ? tr('diagnostics.connected', meshLocalVip || currentMeshName)
              : meshConnected ? meshWaiting : meshError
                ? tr('diagnostics.failed')
                : meshRunning
                  ? tr('diagnostics.connecting')
                  : tr('diagnostics.disabled')}
          </span>
        </Card>

        <Card className="p-4 flex flex-col justify-between gap-1">
          <span className="text-xs font-medium text-vd-muted">{tr('diagnostics.listeningPort')}</span>
          <span className="font-mono text-base font-semibold text-vd-fg tabular-nums">
            {String(hostStatus?.quic_bound_port || hostConfig.vsp_quic_port || 47999)}/udp
          </span>
          <span className="truncate text-xs text-vd-muted" title={mappedWanEndpoint || undefined}>
            {mappedWanEndpoint
              ? tr('diagnostics.wanMapped', mappedWanEndpoint)
              : (udpOk ? tr('diagnostics.listening') : tr('diagnostics.hostOff'))}
          </span>
        </Card>

        <Card className="p-4 flex flex-col justify-between gap-1">
          <span className="text-xs font-medium text-vd-muted">{tr('diagnostics.directRatio')}</span>
          <span className="font-mono text-base font-semibold text-vd-secondary tabular-nums">
            {remoteNodes.length > 0 ? `${directRatioPct}%` : '—'}
          </span>
          <span className="text-xs text-vd-muted">
            {remoteNodes.length > 0
              ? tr('diagnostics.directCount', remoteNodes.length, directCount)
              : tr('diagnostics.none')}
          </span>
        </Card>

        <Card className="p-4 flex flex-col justify-between gap-1">
          <span className="text-xs font-medium text-vd-muted">{tr('diagnostics.processing')}</span>
          <span className="font-mono text-base font-semibold text-vd-fg tabular-nums">
            {hasActiveTelemetry ? formatMicrosToMs(totalUs) : '—'}
          </span>
          <span className={cn('text-xs', hasActiveTelemetry ? 'text-vd-secondary' : 'text-vd-muted')}>
            {hasActiveTelemetry ? telemetry.desktop_idle ? tr('diagnostics.paused') : tr('diagnostics.excludes') : tr('diagnostics.idle')}
          </span>
        </Card>
      </section>

      <HostDebugExport />
      <ControllerNetworkCard />

      <Card className="p-4 flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-col gap-1 min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <Network className="h-4 w-4 text-vd-primary shrink-0" />
            <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('diagnostics.mesh')}</h2>
            {meshActive ? <MeshPeerSummary peers={meshPeers} /> : (
              <span className={cn('text-xs font-medium', meshError ? 'text-vd-error' : meshRunning ? 'text-vd-tertiary' : 'text-vd-muted')}>
                {meshConnected ? meshWaiting : meshError ? tr('diagnostics.connectionFailed')
                  : meshRunning ? tr('diagnostics.inProgress') : tr('diagnostics.off')}
              </span>
            )}
          </div>
          <p className="truncate font-mono text-xs text-vd-muted tabular-nums">{tr('diagnostics.name')} {currentMeshName}
            {meshLocalVip ? tr('diagnostics.virtualIp', meshLocalVip) : ''} {tr('diagnostics.servers')} {validateEasyTierUrisLocal(currentPeers).valid_uris.length}
          </p>
          <MeshServerSummary peers={currentPeers} />
          {meshError && <p role="alert" className="break-words text-xs text-vd-error">{meshError}</p>}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button variant="secondary" size="md" onClick={() => setMeshModalOpen(true)}>
            <Plus className="h-3.5 w-3.5" />{tr('diagnostics.join')}</Button>
          <Button
            variant="secondary"
            size="md"
            onClick={async () => {
              const portNum = hostStatus?.quic_bound_port || hostConfig.vsp_quic_port || 47999;
              const summary = tr('diagnostics.summary', lanIpDisplay, portNum, natDiagnostics?.nat_tier_label ?? tr('diagnostics.unknownNat'), meshActive ? currentMeshName : meshConnected ? meshWaiting : meshRunning ? tr('diagnostics.connectingShort') : tr('diagnostics.off'));
              let copied = false;
              try {
                if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
                  await navigator.clipboard.writeText(summary);
                  copied = true;
                }
              } catch {
                copied = false;
              }
              setProbeBanner({ text: tr(copied ? 'diagnostics.copied' : 'diagnostics.copyFailed'), summary, isError: !copied });
            }}
          >
            <Copy className="h-3.5 w-3.5" />{tr('diagnostics.copy')}</Button>
          <Button
            variant="primary"
            size="md"
            onClick={async () => {
              const res = await probeMeshNodes();
              if (res.note) { setProbeBanner({ text: res.note, isError: !res.ok }); return; }
              setProbeBanner({
                text: res.probed_count > 0
                  ? tr('diagnostics.finished', res.probed_count)
                  : tr('diagnostics.noTests'),
                isError: !res.ok,
              });
            }}
          >
            <Gauge className="h-4 w-4" />{tr('diagnostics.testAll')}</Button>
        </div>
      </Card>

      <div className={probeBanner ? 'rounded-lg border border-vd-border bg-vd-container px-4 py-2.5 text-xs' : 'sr-only'}>
        <LiveNotice isError={probeBanner?.isError} tone="primary">{probeBanner?.text}</LiveNotice>
        {probeBanner?.summary && <code className="block break-words select-all">{probeBanner.summary}</code>}
      </div>

      <Card className="overflow-hidden">
        <div className="border-b border-vd-border px-4 py-3 flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 id="latency-heading" className="font-display text-sm font-semibold text-vd-fg">{tr('diagnostics.latency')}</h2>
            <p className="text-xs text-vd-muted">{tr('diagnostics.description')}</p>
          </div>
          <span className="font-mono text-xs text-vd-muted tabular-nums">{tr('diagnostics.lastTest')} {lastProbeLabel}</span>
        </div>

        <div className="vd-scroll overflow-x-auto" tabIndex={0} role="region" aria-labelledby="latency-heading">
          <table aria-labelledby="latency-heading" className="w-full text-left border-collapse min-w-[560px]">
            <thead>
              <tr className="border-b border-vd-border bg-vd-container">
                <th scope="col" className="px-4 py-2.5 text-xs font-medium text-vd-muted">{tr('diagnostics.device')}</th>
                <th scope="col" className="px-4 py-2.5 text-xs font-medium text-vd-muted">{tr('diagnostics.method')}</th>
                <th scope="col" className="px-4 py-2.5 text-xs font-medium text-vd-muted">{tr('diagnostics.endpoint')}</th>
                <th scope="col" className="px-4 py-2.5 text-xs font-medium text-vd-muted">{tr('diagnostics.rtt')}</th>
                <th scope="col" className="px-4 py-2.5 text-xs font-medium text-vd-muted">{tr('diagnostics.jitterLoss')}</th>
                <th scope="col" className="px-4 py-2.5 text-right text-xs font-medium text-vd-muted">{tr('diagnostics.actions')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-vd-border/60">
              {remoteNodes.length === 0 ? (
                <tr>
                  <td colSpan={6} className="px-4 py-6 text-center text-xs text-vd-muted">{tr('diagnostics.empty')}</td>
                </tr>
              ) : (
                remoteNodes.map((node) => {
                  const isLan = node.route_badge === 'lan_direct';
                  const isP2p = node.route_badge === 'p2p_hole_punched';
                  const meshPeer = !isLan
                    ? meshPeers.find((mp) => mp.virtual_ipv4 && node.endpoint.startsWith(`${mp.virtual_ipv4}:`))
                    : undefined;
                  const protoSuffix = meshPeer?.tunnel_proto ? ` · ${meshPeer.tunnel_proto.toUpperCase()}` : '';
                  const metric = nodeProbeMetrics[node.device_id];
                  const rttText = metric
                    ? metric.reachable === false
                      ? tr('diagnostics.unreachable')
                      : `${metric.rtt_ms} ms`
                    : node.rtt_ms > 0
                      ? `${node.rtt_ms} ms`
                      : tr('devices.pending');
                  const jitterLabel = metric
                    ? `${metric.jitter_ms.toFixed(1)} ms · ${metric.loss_pct.toFixed(0)}%`
                    : tr('diagnostics.testHint');
                  return (
                    <tr key={node.device_id} className="hover:bg-vd-container/60">
                      <th scope="row" className="px-4 py-3 text-left text-sm font-semibold text-vd-fg">
                        {node.display_name}
                      </th>
                      <td className="px-4 py-3 text-xs font-medium">
                        <span
                          className={cn(
                            isLan
                              ? 'text-vd-secondary'
                              : isP2p
                                ? 'text-vd-primary'
                                : 'text-vd-tertiary',
                          )}
                        >
                          {isLan ? tr('devices.lan') : isP2p ? tr('devices.p2p') : node.route_badge === 'socks5' ? tr('devices.proxy') : node.route_badge === 'mesh_pending' ? tr('devices.checking') : tr('diagnostics.relay')}{protoSuffix}
                        </span>
                      </td>
                      <td className="px-4 py-3 font-mono text-xs text-vd-muted tabular-nums">
                        {node.endpoint}
                      </td>
                      <td
                        className={cn(
                          'px-4 py-3 font-mono text-xs font-medium tabular-nums',
                          metric?.reachable === false
                            ? 'text-vd-error'
                            : isLan
                              ? 'text-vd-secondary'
                              : isP2p
                                ? 'text-vd-primary'
                                : 'text-vd-tertiary',
                        )}
                      >
                        {rttText}
                      </td>
                      <td className="px-4 py-3 font-mono text-xs text-vd-muted tabular-nums">
                        {jitterLabel}
                      </td>
                      <td className="px-4 py-3 text-right">
                        <Button
                          variant="secondary"
                          size="xs"
                          aria-label={tr('diagnostics.testDevice', node.display_name)}
                          onClick={async () => {
                            const res = await probeMeshNodes(node.device_id);
                            if (res.note) { setProbeBanner({ text: res.note, isError: !res.ok }); return; }
                            const hit = res.nodes[0];
                            setProbeBanner({
                              text: hit
                                ? hit.reachable === false
                                  ? tr('diagnostics.timeout', hit.display_name, hit.endpoint)
                                  : tr('diagnostics.result', hit.display_name, hit.endpoint, hit.rtt_ms, hit.jitter_ms.toFixed(1), hit.loss_pct.toFixed(0))
                                : tr('diagnostics.sent', node.display_name, node.endpoint),
                              isError: !res.ok || hit?.reachable === false,
                            });
                          }}
                        >{tr('diagnostics.test')}</Button>
                      </td>
                    </tr>
                  );
                })
              )}
            </tbody>
          </table>
        </div>
      </Card>

      <NetworkReportCard />

      <Card className="p-4 flex flex-col gap-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('diagnostics.systemChecks')}</h2>
          <Badge tone={hasActiveTelemetry ? 'emerald' : 'neutral'}>
            {hasActiveTelemetry ? tr('diagnostics.hostProcess', formatMicrosToMs(totalUs)) : tr('diagnostics.inactive')}
          </Badge>
        </div>

        {(hasActiveTelemetry || hasHistory) && <StreamPerformanceMetrics data={telemetry} />}
        {hasActiveTelemetry && totalUs > 0 && (
          <div className="flex flex-col gap-2">
            <div className="flex h-2.5 w-full gap-0.5 overflow-hidden rounded-full bg-vd-highest">
              {activeStages.map((s) => (
                <div key={s.label} role="img" aria-label={`${s.label} ${formatMicrosToMs(s.us)}`}
                  className={cn(s.tone, s.pattern)}
                  style={{ width: `${Math.max(4, (s.us / Math.max(1, totalUs)) * 100)}%` }}
                  title={`${s.label}: ${formatMicrosToMs(s.us)}`} />
              ))}
            </div>
            {activeStages.length > 0 && (
              <ul className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-vd-muted tabular-nums">
                {activeStages.map((s) => (
                  <li key={s.label} className="inline-flex items-center gap-1.5">
                    <span aria-hidden="true" className={cn('h-2.5 w-3.5 shrink-0 rounded-[2px]', s.tone, s.pattern)} />
                    <span className="font-medium text-vd-fg">{s.label}</span>
                    <span className="font-mono">{formatMicrosToMs(s.us)} ({Math.round((s.us / Math.max(1, totalUs)) * 100)}%)</span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        )}

        <div className="grid grid-cols-1 gap-3 md:grid-cols-3 items-stretch pt-1">
          <div className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex items-center justify-between gap-2">
            <div>
              <span className="block text-[0.8125rem] font-medium text-vd-fg">
                UDP {String(hostStatus?.quic_bound_port || hostConfig.vsp_quic_port || 47999)} {tr('diagnostics.port')}</span>
              <span className="text-xs text-vd-muted">
                {udpOk ? tr('diagnostics.bound') : tr('diagnostics.stopped')}
              </span>
            </div>
            <CheckIndicator ok={udpOk} label="UDP" />
          </div>

          <div className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <span className="block text-[0.8125rem] font-medium text-vd-fg">{tr('diagnostics.video')}</span>
              <span className="block truncate font-mono text-xs text-vd-muted">
                {encoderLabel} ({captureLabel})
              </span>
            </div>
            <CheckIndicator ok={encoderOk} label={tr('diagnostics.video')} />
          </div>

          <div title={natDetails} className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <span className="block text-[0.8125rem] font-medium text-vd-fg">{tr('diagnostics.nat')}</span>
              <span className="sr-only">{natDiagnostics?.nat_tier_label}</span>
              <span className="block truncate text-xs text-vd-muted">{natStatus}</span>
            </div>
            <CheckIndicator ok={stunOk} label={tr('diagnostics.nat')} />
          </div>
        </div>
      </Card>

      <JoinMeshNetworkModal
        open={meshModalOpen}
        onClose={() => setMeshModalOpen(false)}
        initialMeshName={currentMeshName}
        initialPeers={currentPeers}
      />
    </div>
  );
}
