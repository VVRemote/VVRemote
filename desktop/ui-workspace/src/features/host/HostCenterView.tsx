import { tr } from '@/i18n';
import { useEffect, useMemo, useState } from 'react';
import { useHostPinStatus } from './useHostPinStatus';
import {
  Camera, Check, Copy, EyeOff, KeyRound, PauseCircle, Power, QrCode, ShieldCheck, UserX,
} from 'lucide-react';
import { Badge, Button, Card, Input, Switch } from '@/components/ui/Primitives';
import { HostClientsAndAppsPanel } from '@/features/host/HostClientsAndAppsPanel';
import { HostFilePushCard } from '@/features/host/HostFilePushCard';
import { HostVirtualAudioDriverCard } from '@/features/host/HostVirtualAudioDriverCard';
import { MacHostPermissions } from './MacHostPermissions';
import { VSP_PERM_CLIPBOARD, VSP_PERM_FILE, VSP_PERM_INPUT } from '@/generated/vspConstants';
import { currentMesh, withMesh } from '@/lib/meshInvitation';
import { buildPairingQrCells } from '@/lib/qrMatrixSvg';
import { hasTauriInternals } from '@/lib/tauriBridge';
import { formatBitrateMbps, formatEd25519Fingerprint } from '@/lib/utils';
import { useActiveVisibility } from '@/store/useRuntimeSync';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

function summarizeActivePermissions(mask: number): string {
  const tags: string[] = [];
  if (mask & VSP_PERM_INPUT) tags.push(tr('host.input'));
  if (mask & VSP_PERM_CLIPBOARD) tags.push(tr('transfer.clipboard'));
  if (mask & VSP_PERM_FILE) tags.push(tr('transfer.heading'));
  return tags.length > 0 ? tr('host.allowed', tags.join(' / ')) : tr('host.viewOnly');
}

export function HostCenterView() {
  const {
    hostStatus, hostDiagnostics, hostConfig, autostartStatus,
    pairingTicket, localPreviewDataUri, ensureLocalHostDaemon,
    pairingDeviceName, invitationResult, issuingInvitation,
    toggleAutostart, captureLocalHostPreview, toggleHostMasterSwitch, armCpacePairing,
    kickActiveRemoteClient, togglePauseRemoteInput, togglePrivacyCurtain,
    recoverVirtualDisplay,
  } = useWorkbenchStore();

  const uiActive = useActiveVisibility();
  const [remainingTtl, setRemainingTtl] = useState<number>(() => pairingTicket?.ttl_seconds ?? 0);
  const [copiedKey, setCopiedKey] = useState(false);
  const [shareMesh, setShareMesh] = useState(false);
  const { controllerPin, setControllerPin, pinNotice, submit, submitting } = useHostPinStatus();
  const [autoStartingDaemon, setAutoStartingDaemon] = useState(false);
  const mac = hostStatus?.os_family === 'macos';
  const linux = hostStatus?.os_family === 'linux';
  const loginOnly = linux || mac;

  useEffect(() => {
    if (!hasTauriInternals() || hostStatus?.ipc_connected !== false || !hostStatus?.host_enabled) {
      return;
    }
    let cancelled = false;
    setAutoStartingDaemon(true);
    void ensureLocalHostDaemon().finally(() => {
      if (!cancelled) setAutoStartingDaemon(false);
    });
    return () => {
      cancelled = true;
    };
  }, [hostStatus?.ipc_connected, hostStatus?.host_enabled, ensureLocalHostDaemon]);

  useEffect(() => {
    if (uiActive && hasTauriInternals() && hostStatus?.ipc_connected && !mac) {
      void captureLocalHostPreview();
    }
  }, [uiActive, hostStatus?.ipc_connected, hostStatus?.privacy_curtain_active, hostStatus?.client_connected, mac, captureLocalHostPreview]);

  useEffect(() => {
    if (!pairingTicket) {
      setRemainingTtl(0);
      return;
    }
    const deadlineMs = pairingTicket.expiresAt ?? Date.now() + pairingTicket.ttl_seconds * 1000;
    const syncTtl = () => setRemainingTtl(Math.max(0, Math.ceil((deadlineMs - Date.now()) / 1000)));
    syncTtl();
    if (!uiActive) return;
    const timer = window.setInterval(() => {
      const next = Math.max(0, Math.ceil((deadlineMs - Date.now()) / 1000));
      setRemainingTtl(next);
      if (next <= 0) {
        window.clearInterval(timer);
      }
    }, 1000);
    return () => window.clearInterval(timer);
  }, [pairingTicket, uiActive]);

  const mesh = currentMesh(hostConfig, hostDiagnostics);
  const invitation = pairingTicket && remainingTtl > 0
    ? withMesh(pairingTicket.enrollment_uri, shareMesh ? mesh : null) : '';
  const qrMatrix = useMemo(() => {
    const matrix = buildPairingQrCells(invitation);
    if (!matrix) return null;
    const path = matrix.cells.map((row, y) =>
      row.map((filled, x) => filled ? 'M' + x + ' ' + y + 'h1v1h-1z' : '').join('')).join('');
    return { size: matrix.size, path };
  }, [invitation]);
  useEffect(() => { if (!mesh) setShareMesh(false); }, [!!mesh]);
  useEffect(() => { setCopiedKey(false); }, [invitation]);
  useEffect(() => { if (invitationResult === 'paired') setShareMesh(false); }, [invitationResult]);

  const port = hostStatus?.quic_bound_port ?? 47999;
  const lanIp = hostDiagnostics?.lan_ip && hostDiagnostics.lan_ip !== '127.0.0.1'
    ? `${hostDiagnostics.lan_ip}:${port}`
    : `0.0.0.0:${port}`;
  const endpointSummary = hostStatus?.mapped_wan_endpoint
    ? tr('host.wanAndLan', hostStatus.mapped_wan_endpoint, lanIp)
    : tr('host.lanOnly', lanIp);

  return (
    <div className="flex flex-col gap-6">
      {hostStatus?.ipc_connected === false && !autoStartingDaemon && (
        <Card className="border-vd-tertiary/45 bg-vd-tertiary/10 p-3.5 flex flex-wrap items-center justify-between gap-3">
          <p className="text-xs text-vd-fg">{tr('host.serviceStopped')}</p>
          <Button variant="amber" size="xs" onClick={() => void ensureLocalHostDaemon()}>
            <Power className="h-3.5 w-3.5" />{tr('host.startService')}</Button>
        </Card>
      )}

      <Card className="p-4 flex flex-col gap-4">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="flex flex-col gap-1 min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <ShieldCheck className="h-5 w-5 text-vd-secondary shrink-0" />
              <h2 className="font-display text-base font-semibold text-vd-fg">
                {hostStatus?.host_name || 'Studio-PC'}
              </h2>
              <Badge tone={hostStatus?.host_enabled && hostStatus?.quic_running ? 'emerald' : 'neutral'}>
                {hostStatus?.host_enabled
                  ? hostStatus?.quic_running
                    ? tr('host.waiting')
                    : tr('host.portOffline')
                  : tr('host.disabled')}
              </Badge>
            </div>
            <p className="text-xs text-vd-muted">
              <span className="font-mono text-vd-fg tabular-nums">{endpointSummary}</span> {tr('host.fingerprint')}{' '}
              <span className="font-mono text-vd-fg tabular-nums">
                {formatEd25519Fingerprint(hostStatus?.host_ed25519_pubkey_hex ?? '')}
              </span>
            </p>
          </div>

          <div className="flex items-center gap-3">
            <span className="text-[0.8125rem] font-medium text-vd-fg">{tr('host.allowRemote')}</span>
            <Switch
              ariaLabel={tr('host.allowRemote')}
              checked={Boolean(hostStatus?.host_enabled)}
              onCheckedChange={(en) => void toggleHostMasterSwitch(en)}
            />
          </div>
        </div>

        {hostStatus?.client_connected && (
          <div className="rounded-[6px] border border-vd-secondary/40 bg-vd-secondary/10 px-4 py-3 flex flex-wrap items-center justify-between gap-3">
            <div className="flex flex-col gap-1 min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <span className="inline-flex items-center rounded-full bg-vd-secondary px-2.5 py-0.5 text-xs font-medium text-vd-on-secondary">{tr('nav.beingControlled')}</span>
                <span className="text-sm font-semibold text-vd-fg">
                  {hostStatus.active_client_name ?? tr('host.authorized')}
                </span>
              </div>
              <p className="font-mono text-xs text-vd-muted tabular-nums">
                {hostStatus.active_client_transport ?? tr('devices.p2p')} {tr('host.bitrate')}{' '}
                {formatBitrateMbps(hostStatus.active_client_bitrate_kbps ?? 0)} ·{' '}
                {summarizeActivePermissions(hostStatus.active_client_permissions ?? 0)}
              </p>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <Button
                variant="secondary"
                size="sm"
                onClick={() => void togglePauseRemoteInput(!hostStatus.input_paused)}
              >
                <PauseCircle className="h-3.5 w-3.5 text-vd-tertiary" />
                {hostStatus.input_paused ? tr('host.resumeInput') : tr('host.pauseInput')}
              </Button>
              <Button
                variant="danger"
                size="sm"
                onClick={() => void kickActiveRemoteClient()}
              >
                <UserX className="h-3.5 w-3.5" />{tr('host.disconnect')}</Button>
            </div>
          </div>
        )}
        <HostFilePushCard />
      </Card>

      <div className="grid grid-cols-1 gap-5 lg:grid-cols-12 items-stretch">
        <Card className="lg:col-span-7 p-4 flex flex-col justify-between gap-4">
          <div className="flex flex-col gap-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <QrCode className="h-4 w-4 text-vd-primary" />
                <h3 className="font-display text-sm font-semibold text-vd-fg">{tr('host.pair')}</h3>
              </div>
              <Button variant="primary" size="sm" disabled={issuingInvitation} onClick={() => void armCpacePairing(true)}>
                <QrCode className="h-3.5 w-3.5" />{tr(pairingTicket ? 'host.refreshQR' : 'host.generateQR')}</Button>
            </div>

            <label className="flex flex-wrap items-center gap-2 text-xs text-vd-fg">
              <span>{tr('access.deviceName')}</span>
              <Input value={pairingDeviceName} maxLength={64} autoComplete="off" disabled={submitting || issuingInvitation}
                onChange={e => useWorkbenchStore.setState({ pairingDeviceName: e.target.value, invitationResult: null })}
                className="flex-1 min-w-[150px] text-sm" placeholder={tr('access.nameOptional')} />
            </label>
            {pairingTicket && (pairingTicket.armedName ?? '') !== pairingDeviceName.trim() &&
              <p className="text-xs text-vd-muted">{tr('access.refreshForName')}</p>}
            {mesh && (
              <div className="space-y-1">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs text-vd-fg">{tr('host.includeRoom')}</span>
                  <Switch checked={shareMesh} ariaLabel={tr('host.includeRoom')} onCheckedChange={setShareMesh} />
                </div>
                {shareMesh && <p className="text-xs text-vd-muted">{tr('host.shareRoomWarning')}</p>}
              </div>
            )}
            {pairingTicket && pairingTicket.enrollment_uri ? (
              <div className="rounded-[6px] border border-vd-border bg-vd-lowest p-3.5 flex flex-wrap items-center gap-4">
                {qrMatrix && (
                  <div
                    className={`${shareMesh ? "h-60 w-60" : "h-40 w-40"} shrink-0 rounded-[6px] border border-vd-border bg-white p-1 flex items-center justify-center transition-opacity duration-150 ${remainingTtl <= 0 ? 'opacity-35' : ''}`}
                  >
                    <svg
                      shapeRendering="crispEdges"
                      viewBox={`-4 -4 ${qrMatrix.size + 8} ${qrMatrix.size + 8}`}
                      className="h-full w-full"
                      aria-label={tr('host.qrCode')}
                    >
                      <path d={qrMatrix.path} fill="#111319" />
                    </svg>
                  </div>
                )}
                <div className="flex flex-col gap-2.5 min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-xs font-medium text-vd-fg">{tr('host.scanOrCopy')}</span>
                    <Badge tone={remainingTtl > 0 ? 'emerald' : 'amber'} className="font-mono">
                      {remainingTtl > 0 ? tr('host.remaining', remainingTtl) : tr('host.expired')}
                    </Badge>
                  </div>
                  <div>
                    {remainingTtl > 0 && !qrMatrix && <p className="mb-2 text-xs text-vd-muted">{tr('host.copyInstead')}</p>}
                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={!invitation}
                      onClick={async () => {
                        if (!navigator.clipboard) return;
                        try { await navigator.clipboard.writeText(invitation); }
                        catch { return; }
                        setCopiedKey(true);
                        window.setTimeout(() => setCopiedKey(false), 1800);
                      }}
                    >
                      {copiedKey ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
                      {copiedKey ? tr('host.copied') : tr('host.copyKey')}
                    </Button>
                  </div>
                </div>
              </div>
            ) : (
              <div className="rounded-[6px] border border-dashed border-vd-border bg-vd-lowest p-4 flex flex-wrap items-center justify-between gap-3">
                {invitationResult === 'paired' ? (
                  <span role="status" className="flex items-center gap-2 text-sm font-medium text-vd-secondary">
                    <Check className="h-4 w-4" />{tr('pair.paired')}
                  </span>
                ) : (
                  <span role="status" className="text-xs text-vd-muted">
                    {issuingInvitation ? tr('host.generatingQR') : invitationResult === 'expired'
                      ? tr('host.expired') : invitationResult === 'error' ? tr('host.qrFailed') : tr('host.generatePair')}
                  </span>
                )}
              </div>
            )}

            <div className="border-t border-vd-border/70 pt-3 flex flex-col gap-2">
              <div className="flex items-center gap-1.5">
                <KeyRound className="h-3.5 w-3.5 text-vd-secondary" />
                <span className="text-xs font-medium text-vd-fg">{tr('host.enterPin')}</span>
              </div>
              <form
                className="flex flex-wrap items-center gap-2"
                onSubmit={(e) => {
                  e.preventDefault();
                  void submit();
                }}
              >
                <Input
                  aria-label={tr('host.controllerPin')}
                  disabled={submitting}
                  autoComplete="off"
                  inputMode="numeric"
                  spellCheck={false}
                  value={controllerPin}
                  onChange={(e) => setControllerPin(e.target.value)}
                  placeholder={tr('host.pinPlaceholder')}
                  className="font-mono text-xs tracking-wider tabular-nums flex-1 min-w-[160px]"
                />
                <Button type="submit" variant="secondary" size="sm" disabled={submitting || controllerPin.length !== 6}>{tr('host.confirm')}</Button>
              </form>
              {pinNotice && (
                <p role="status" className={`text-xs ${pinNotice.isError ? 'text-vd-error' : 'text-vd-secondary'}`}>
                  {pinNotice.text}
                </p>
              )}
            </div>
          </div>
        </Card>

        <Card className="lg:col-span-5 p-4 flex flex-col justify-between gap-3">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <EyeOff className="h-4 w-4 text-vd-muted" />
              <h3 className="font-display text-sm font-semibold text-vd-fg">{tr('host.security')}</h3>
            </div>
            {hasTauriInternals() && !mac && (
              <Button variant="outline" size="xs" onClick={() => void captureLocalHostPreview()}>
                <Camera className="h-3 w-3" />{tr('host.refreshPreview')}</Button>
            )}
          </div>

          {localPreviewDataUri && (
            <div className="overflow-hidden rounded-[6px] border border-vd-border bg-vd-lowest">
              <img
                src={localPreviewDataUri}
                alt={tr('host.capturePreview')}
                className="aspect-video w-full object-cover"
              />
            </div>
          )}

          <div className="flex flex-col gap-2.5">
            {mac ? <MacHostPermissions /> : <div className="flex items-center justify-between gap-3 rounded-[6px] border border-vd-border bg-vd-container p-3">
              <div className="min-w-0">
                <span className="block text-[0.8125rem] font-medium text-vd-fg">{tr('host.blank')}</span>
                <span className="text-xs text-vd-muted">{linux ? tr('host.linuxBlankUnavailable') : tr('host.blankHint')}</span>
              </div>
              <Switch
                ariaLabel={tr('host.blank')}
                disabled={linux}
                checked={Boolean(hostStatus?.privacy_curtain_active)}
                onCheckedChange={(en) => void togglePrivacyCurtain(en)}
              />
            </div>}

            <div className="flex items-center justify-between gap-3 rounded-[6px] border border-vd-border bg-vd-container p-3">
              <div className="min-w-0">
                <span className="block text-[0.8125rem] font-medium text-vd-fg">
                  {loginOnly ? tr('host.loginStartup') : tr('settings.startup')}
                </span>
                <span className="text-xs text-vd-muted">
                  {mac ? tr('host.macLoginHint') : linux ? tr('host.loginStartupHint') : tr('settings.startupHint')}
                </span>
              </div>
              <Switch
                ariaLabel={loginOnly ? tr('host.loginStartup') : tr('settings.startup')}
                checked={Boolean(autostartStatus?.enabled)}
                onCheckedChange={(next) => void toggleAutostart(next)}
              />
            </div>

            {loginOnly ? <p className="rounded-md border border-vd-border bg-vd-container p-3 text-xs text-vd-muted">
              {mac ? tr('host.macDisplayHint') : tr('host.linuxAudio')}</p> : <>
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-[6px] border border-vd-border bg-vd-container p-3">
              <div className="min-w-0">
                <span className="block text-[0.8125rem] font-medium text-vd-fg">{tr('host.virtualDisplay')}</span>
                <span className="text-xs text-vd-muted tabular-nums">{tr('host.keepFor')} {hostStatus?.vdd_disconnect_grace_sec ?? 300} {tr('host.seconds')}</span>
              </div>
              <Button
                variant="secondary"
                size="xs"
                onClick={() => void recoverVirtualDisplay('golden_snapshot')}
              >{tr('host.restore')}</Button>
            </div>
            <HostVirtualAudioDriverCard />
            </>}
          </div>
        </Card>
      </div>
      <HostClientsAndAppsPanel />
    </div>
  );
}
