import { tr } from '@/i18n';
import { useEffect, useState } from 'react';
import { useHostPinStatus } from './useHostPinStatus';
import {
  Camera, Check, EyeOff, KeyRound, PauseCircle, Power, QrCode, ShieldCheck, UserX, X,
} from 'lucide-react';
import { Badge, Button, Card, Input, LiveNotice, Switch } from '@/components/ui/Primitives';
import { HostClientsAndAppsPanel } from '@/features/host/HostClientsAndAppsPanel';
import { HostFilePushCard } from '@/features/host/HostFilePushCard';
import { HostDebugExport } from '@/features/host/HostDebugExport';
import { HostVirtualAudioDriverCard } from '@/features/host/HostVirtualAudioDriverCard';
import { MacHostPermissions } from './MacHostPermissions';
import { VSP_PERM_CLIPBOARD, VSP_PERM_FILE, VSP_PERM_INPUT } from '@/generated/vspConstants';
import { currentMesh } from '@/lib/meshInvitation';
import { generateSharePassphrase } from '@/lib/relayBundle';
import { HostMeshShareControls, HostPairingInvitation } from './HostPairingInvitation';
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
  const hostStatus = useWorkbenchStore(s => s.hostStatus);
  const hostDiagnostics = useWorkbenchStore(s => s.hostDiagnostics);
  const hostConfig = useWorkbenchStore(s => s.hostConfig);
  const autostartStatus = useWorkbenchStore(s => s.autostartStatus);
  const pairingTicket = useWorkbenchStore(s => s.pairingTicket);
  const localPreviewDataUri = useWorkbenchStore(s => s.localPreviewDataUri);
  const pairingDeviceName = useWorkbenchStore(s => s.pairingDeviceName);
  const invitationResult = useWorkbenchStore(s => s.invitationResult);
  const issuingInvitation = useWorkbenchStore(s => s.issuingInvitation);
  const hostMutationPending = useWorkbenchStore(s => s.hostMutationPending);
  const hostMutationError = useWorkbenchStore(s => s.hostMutationError);
  const {
    ensureLocalHostDaemon,
    toggleAutostart, captureLocalHostPreview, toggleHostMasterSwitch, armCpacePairing,
    kickActiveRemoteClient, togglePauseRemoteInput, togglePrivacyCurtain,
    recoverVirtualDisplay,
  } = useWorkbenchStore.getState();

  const uiActive = useActiveVisibility();
  const [shareMesh, setShareMesh] = useState(false);
  const [sharePassphrase, setSharePassphrase] = useState('');
  const { controllerPin, setControllerPin, pinNotice, dismissNotice, submit, submitting } = useHostPinStatus();
  const handleDismissPinNotice = () => {
    dismissNotice();
    const pinInput = document.getElementById('controller-pin');
    if (pinInput instanceof HTMLInputElement && pinInput.isConnected && !pinInput.disabled) {
      pinInput.focus({ preventScroll: true });
    } else document.getElementById('workspace-main')?.focus({ preventScroll: true });
  };
  const [autoStartingDaemon, setAutoStartingDaemon] = useState(false);
  const mac = hostStatus?.os_family === 'macos';
  const linux = hostStatus?.os_family === 'linux';
  const loginOnly = linux || mac;
  const [startupPending, setStartupPending] = useState(false);
  const [startupFailure, setStartupFailure] = useState<'settings.startupFailed' | 'settings.startupUnchanged'>();
  const startupIssue = startupFailure ?? (hostStatus?.os_family === 'windows' &&
    autostartStatus?.service_registered && !autostartStatus.enabled ? 'settings.startupServiceActive' : undefined);
  async function changeStartup(enabled: boolean) {
    setStartupPending(true);
    setStartupFailure(undefined);
    try {
      const actual = await toggleAutostart(enabled);
      if (actual.enabled !== enabled) setStartupFailure('settings.startupUnchanged');
    } catch {
      setStartupFailure('settings.startupFailed');
    } finally {
      setStartupPending(false);
    }
  }
  const [displayPending, setDisplayPending] = useState(false);
  const [displayFailure, setDisplayFailure] = useState<'host.curtainFailed' | 'host.restoreFailed'>();
  async function changeDisplay(curtain?: boolean) {
    setDisplayPending(true);
    setDisplayFailure(undefined);
    try {
      if (curtain === undefined) await recoverVirtualDisplay('golden_snapshot');
      else await togglePrivacyCurtain(curtain);
    } catch {
      setDisplayFailure(curtain === undefined ? 'host.restoreFailed' : 'host.curtainFailed');
    } finally {
      setDisplayPending(false);
    }
  }
  const liveCurtain = hostStatus?.client_connected || hostStatus?.privacy_screen_locked || hostStatus?.vdd_phase === 2;

  useEffect(() => {
    if (!uiActive || !hasTauriInternals() || hostStatus?.ipc_connected !== false || !hostStatus?.host_enabled) {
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
  }, [uiActive, hostStatus?.ipc_connected, hostStatus?.host_enabled, ensureLocalHostDaemon]);

  useEffect(() => {
    if (uiActive && hasTauriInternals() && hostStatus?.ipc_connected && !mac) {
      const timer = window.setTimeout(() => { void captureLocalHostPreview(); }, 150);
      return () => window.clearTimeout(timer);
    }
  }, [uiActive, hostStatus?.ipc_connected, hostStatus?.privacy_curtain_active, hostStatus?.client_connected, mac, captureLocalHostPreview]);

  const mesh = currentMesh(hostConfig, hostDiagnostics);
  const refreshForName = pairingTicket && (pairingTicket.armedName ?? '') !== pairingDeviceName.trim();
  useEffect(() => { if (!mesh) { setShareMesh(false); setSharePassphrase(''); } }, [!!mesh]);
  useEffect(() => { if (invitationResult === 'paired') { setShareMesh(false); setSharePassphrase(''); } }, [invitationResult]);
  const handleToggleShareMesh = (checked: boolean) => {
    setShareMesh(checked);
    setSharePassphrase(checked ? (prev) => prev || generateSharePassphrase() : '');
  };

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
        <Card surfaceClass="border-vd-tertiary/45 bg-vd-tertiary/10 text-vd-fg" className="p-3.5 flex flex-wrap items-center justify-between gap-3">
          <p role="alert" className="text-xs text-vd-fg">{tr('host.serviceStopped')}</p>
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
                <span role="status">{hostStatus?.host_enabled
                  ? hostStatus?.quic_running
                    ? tr('host.waiting')
                    : tr('host.portOffline')
                  : tr('host.disabled')}</span>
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
              disabled={Boolean(hostMutationPending.masterSwitch)}
              checked={Boolean(hostStatus?.host_enabled)}
              onCheckedChange={(en) => void toggleHostMasterSwitch(en).catch(() => undefined)}
            />
          </div>
        </div>

        <LiveNotice isError>{hostMutationError ?? undefined}</LiveNotice>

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
                disabled={Boolean(hostMutationPending.pauseInput)}
                onClick={() => void togglePauseRemoteInput(!hostStatus.input_paused).catch(() => undefined)}
              >
                <PauseCircle className="h-3.5 w-3.5 text-vd-tertiary" />
                {hostStatus.input_paused ? tr('host.resumeInput') : tr('host.pauseInput')}
              </Button>
              <Button
                variant="danger"
                size="sm"
                disabled={Boolean(hostMutationPending.kickSession)}
                onClick={() => void kickActiveRemoteClient().catch(() => undefined)}
              >
                <UserX className="h-3.5 w-3.5" />{tr('host.disconnect')}</Button>
            </div>
          </div>
        )}
        <HostFilePushCard />
        <HostDebugExport embedded />
      </Card>

      <div className="grid grid-cols-1 gap-5 lg:grid-cols-12 items-stretch">
        <Card className="lg:col-span-7 p-4 flex flex-col justify-between gap-4">
          <div className="flex flex-col gap-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <QrCode className="h-4 w-4 text-vd-primary" />
                <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('host.pair')}</h2>
              </div>
              <Button variant="primary" size="sm" disabled={issuingInvitation} onClick={() => void armCpacePairing(true)}>
                <QrCode className="h-3.5 w-3.5" />{tr(pairingTicket ? 'host.refreshQR' : 'host.generateQR')}</Button>
            </div>

            <label className="flex flex-wrap items-center gap-2 text-xs text-vd-fg">
              <span>{tr('access.deviceName')}</span>
              <Input value={pairingDeviceName} maxLength={64} autoComplete="off" disabled={submitting || issuingInvitation}
                aria-describedby={refreshForName ? 'refresh-name-hint' : undefined}
                onChange={e => useWorkbenchStore.setState({ pairingDeviceName: e.target.value, invitationResult: null })}
                textSize="sm" widthClass="flex-1 min-w-[150px]" placeholder={tr('access.nameOptional')} />
            </label>
            {refreshForName &&
              <p role="status" id="refresh-name-hint" className="text-xs text-vd-muted">{tr('access.refreshForName')}</p>}
            {mesh && (
              <HostMeshShareControls shareMesh={shareMesh} onToggleShareMesh={handleToggleShareMesh}
                sharePassphrase={sharePassphrase} onChangePassphrase={setSharePassphrase} />
            )}
            {pairingTicket && pairingTicket.enrollment_uri ? (
              <HostPairingInvitation ticket={pairingTicket} mesh={shareMesh ? mesh : null} passphrase={sharePassphrase}
                onRegeneratePassphrase={() => setSharePassphrase(generateSharePassphrase())} active={uiActive} />
            ) : (
              <div className="rounded-[6px] border border-dashed border-vd-border bg-vd-lowest p-4 flex flex-wrap items-center justify-between gap-3">
                {invitationResult === 'paired' ? (
                  <span role="status" className="flex items-center gap-2 text-sm font-medium text-vd-secondary">
                    <Check className="h-4 w-4" />{tr('pair.paired')}
                  </span>
                ) : (
                  <span role={invitationResult === 'error' ? 'alert' : 'status'} className="text-xs text-vd-muted">
                    {issuingInvitation ? tr('host.generatingQR') : invitationResult === 'expired'
                      ? tr('host.expired') : invitationResult === 'error' ? tr('host.qrFailed') : tr('host.generatePair')}
                  </span>
                )}
              </div>
            )}

            <div className="border-t border-vd-border/70 pt-3 flex flex-col gap-2">
              <div className="flex items-center gap-1.5">
                <KeyRound className="h-3.5 w-3.5 text-vd-secondary" />
                <label htmlFor="controller-pin" className="text-xs font-medium text-vd-fg">{tr('host.enterPin')}</label>
              </div>
              <form
                className="flex flex-wrap items-center gap-2"
                onSubmit={(e) => {
                  e.preventDefault();
                  void submit();
                }}
              >
                <Input
                  id="controller-pin" required aria-describedby="controller-pin-status" aria-description={tr('host.controllerPin')} aria-invalid={pinNotice?.invalid}
                  disabled={submitting}
                  autoComplete="off"
                  inputMode="numeric"
                  spellCheck={false}
                  value={controllerPin}
                  onChange={(e) => setControllerPin(e.target.value)}
                  placeholder={tr('host.pinPlaceholder')}
                  textSize="xs"
                  widthClass="flex-1 min-w-[160px]"
                  className="font-mono tracking-wider tabular-nums"
                />
                <Button type="submit" variant="secondary" size="sm" disabled={submitting || controllerPin.length !== 6}>{tr('host.confirm')}</Button>
              </form>
              <div className="flex items-start justify-between gap-2">
                <div className="min-w-0 flex-1 py-1">
                  <LiveNotice id="controller-pin-status" isError={pinNotice?.isError}>{pinNotice?.text}</LiveNotice>
                </div>
                {pinNotice?.isError && (
                  <button
                    type="button"
                    aria-label={tr('common.dismissNotice')}
                    onClick={handleDismissPinNotice}
                    className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[4px] text-vd-muted transition-colors duration-120 hover:bg-vd-high hover:text-vd-fg cursor-pointer"
                  >
                    <X aria-hidden="true" className="h-3.5 w-3.5" />
                  </button>
                )}
              </div>
            </div>
          </div>
        </Card>

        <Card className="lg:col-span-5 p-4 flex flex-col justify-between gap-3">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <EyeOff className="h-4 w-4 text-vd-muted" />
              <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('host.security')}</h2>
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
                <span id="blank-hint" className="text-xs text-vd-muted">{linux ? tr('host.linuxBlankUnavailable')
                  : hostStatus?.privacy_screen_locked ? tr('host.curtainLocked')
                  : liveCurtain ? tr('host.blankHint') : tr('host.curtainIdle')}</span>
              </div>
              <Switch
                ariaLabel={tr('host.blank')}
                aria-describedby="blank-hint"
                disabled={linux || displayPending || hostStatus?.privacy_screen_locked}
                checked={Boolean(liveCurtain ? hostStatus?.privacy_curtain_active : hostStatus?.privacy_curtain_configured)}
                onCheckedChange={(en) => void changeDisplay(en)}
              />
            </div>}

            <div className="flex items-center justify-between gap-3 rounded-[6px] border border-vd-border bg-vd-container p-3">
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-[0.8125rem] font-medium text-vd-fg">
                    {loginOnly ? tr('host.loginStartup') : tr('settings.startup')}
                  </span>
                  {autostartStatus?.service_registered && (
                    <Badge tone="emerald">{tr('settings.serviceRegistered')}</Badge>
                  )}
                </div>
                <span id="host-startup-hint" className="text-xs text-vd-muted">
                  {mac ? tr('host.macLoginHint') : linux ? tr('host.loginStartupHint') : tr('settings.startupHint')}
                </span>
              </div>
              <Switch
                ariaLabel={loginOnly ? tr('host.loginStartup') : tr('settings.startup')}
                aria-describedby={startupIssue ? 'host-startup-hint host-startup-error' : 'host-startup-hint'}
                disabled={startupPending}
                checked={Boolean(autostartStatus?.enabled)}
                onCheckedChange={(next) => void changeStartup(next)}
              />
            </div>
            {startupIssue && <p role="alert" id="host-startup-error" className="text-xs text-vd-error">
              {tr(startupIssue)}
            </p>}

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
                disabled={displayPending}
                onClick={() => void changeDisplay()}
              >{tr('host.restore')}</Button>
            </div>
            {displayFailure && <p role="alert" className="text-xs text-vd-error">{tr(displayFailure)}</p>}
            <HostVirtualAudioDriverCard />
            </>}
          </div>
        </Card>
      </div>
      <HostClientsAndAppsPanel />
    </div>
  );
}
