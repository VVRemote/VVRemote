import { tr } from '@/i18n';
import { RemovalDialog } from '@/components/ui/RemovalDialog';
import { formatMeshJoinProgress, hasMeshInvite, type MeshJoinProgress } from '@/lib/meshInvitation';
import { lazy, Suspense, useState } from 'react';
import { LayoutGrid, LayoutList, Loader2, Play, SlidersHorizontal, Zap } from 'lucide-react';
import { Badge, Button, Card, Input, LiveNotice, ModalDialog } from '@/components/ui/Primitives';
import { ActiveSessionsBar } from '@/features/controller/ActiveSessionsBar';
import { ErrorBanner } from '@/components/ui/ErrorBanner';
import { fromCommandError, toDisplayError, type DisplayError } from '@/lib/uiErrors';
import {
  FleetCardsGrid, FleetCompactGrid, isPhysicalLanDevice, formatResolutionShort,
} from '@/features/controller/FleetCardsAndWall';
import { type FleetDeviceCard } from '@/lib/tauriBridge';
import { matchesDevice, rejectedHost } from '@/store/stageSessions';
import { useStageLaunches } from '@/store/useStageLaunches';
import { cn } from '@/lib/utils';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const ControllerSettingsCard = lazy(() => import('@/features/controller/ControllerSettingsCard')
  .then(m => ({ default: m.ControllerSettingsCard })));

function generateRandomPin6(): string {
  const buf = new Uint32Array(1);
  if (typeof crypto !== 'undefined' && crypto.getRandomValues) crypto.getRandomValues(buf);
  else buf[0] = Math.floor(Math.random() * 1_000_000);
  return String(buf[0] % 1_000_000).padStart(6, '0');
}

function normalizeQuickTarget(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.startsWith('vsp://')) return trimmed;
  if (trimmed.startsWith('[')) return trimmed.includes(']:') ? trimmed : `${trimmed}:47999`;
  return trimmed.includes(':') ? trimmed : `${trimmed}:47999`;
}

type PairNotice = { text: string; isError: boolean; error?: DisplayError };

export function ControllerWorkbenchView() {
  const fleet = useWorkbenchStore(s => s.fleet);
  const fleetViewMode = useWorkbenchStore(s => s.fleetViewMode);
  const streamPreset = useWorkbenchStore(s => s.streamPreset);
  const shortcutPreview = useWorkbenchStore(s => s.shortcutPreview);
  const sessions = useWorkbenchStore(s => s.stageStatus?.active_sessions);
  const activeSessions = sessions?.filter(s => s.phase === 'streaming_zero_webview') ?? [];
  const savingKeepOpen = useWorkbenchStore(s => s.savingKeepWorkbenchOpen);
  const keepWorkbenchOpen = useWorkbenchStore(s => s.keepWorkbenchOpen);
  const launches = useStageLaunches();
  const rejected = useWorkbenchStore(s => rejectedHost(s.stageStatus));
  const {
    setFleetViewMode, openDeviceSubView, editControllerSettings, connectToRemoteDevice,
    setKeepWorkbenchOpen, focusStageSession, disconnectStageSession, buildShortcutCommand,
    dismissSecurityBanner, pairRemoteDevice, registerRemoteHost, removeRemoteHost, bootstrap,
  } = useWorkbenchStore.getState();

  const [quickInput, setQuickInput] = useState('');
  const [defaultsOpen, setDefaultsOpen] = useState(false);
  const [keyPairTarget, setKeyPairTarget] = useState<FleetDeviceCard | null>(null);
  const [pairingKeyInput, setPairingKeyInput] = useState('');
  const [pinPairSession, setPinPairSession] = useState<{
    device: FleetDeviceCard;
    pin: string;
    waiting: boolean;
  } | null>(null);
  const [pairStatusMsg, setPairStatusMsg] = useState<PairNotice | null>(null);
  const [manualSaveNotice, setManualSaveNotice] = useState<PairNotice | null>(null);
  const [removeTarget, requestRemoveHost] = useState<FleetDeviceCard | null>(null);

  const sameKey = (d: FleetDeviceCard) => Boolean(rejected?.ed25519_pubkey_hex)
    && d.ed25519_pubkey_hex.toLowerCase() === rejected?.ed25519_pubkey_hex.toLowerCase();
  const target = rejected && (fleet.find(sameKey) ?? rejected);
  const remoteHosts = fleet.filter(d => !d.is_self_host && (d.paired || d.online !== false || sameKey(d)))
    .map(d => sameKey(d) ? { ...d, paired: false, connectable: false, apps: [] } : d);

  const quickHost = remoteHosts.find(d => d.endpoint === normalizeQuickTarget(quickInput));
  const quickLaunching = quickHost && launches.some(l => matchesDevice(quickHost, l.pinnedEd25519Hex));

  // Native failures can include the submitted URL. Keep invitations out of live regions.
  const pair = (
    deviceId: string,
    endpoint: string,
    input: string,
    onProgress?: (progress: MeshJoinProgress) => void,
  ) =>
    pairRemoteDevice(deviceId, endpoint, input, onProgress).catch(() => ({ ok: false, message: tr('connection.failed') }));
  const requestPin = (device: FleetDeviceCard) => {
    const pin = generateRandomPin6();
    setPairStatusMsg(null);
    setPinPairSession({ device, pin, waiting: true });
    void pair(device.device_id, device.endpoint, pin).then(res => {
      if (res.ok) setManualSaveNotice({ text: res.message, isError: false });
      else {
        const display = fromCommandError(res, 'pair.connectFailed');
        setPairStatusMsg({ text: display.message, isError: true, error: display });
      }
      setPinPairSession(cur => cur?.pin === pin ? (res.ok ? null : { ...cur, waiting: false }) : cur);
    });
  };
  const requestKey = (device: FleetDeviceCard) => {
    setKeyPairTarget(device);
    setPairingKeyInput('');
    setPairStatusMsg(null);
  };
  const FleetGrid = fleetViewMode === 'cards' ? FleetCardsGrid : FleetCompactGrid;
  const closeRejection = () => { void dismissSecurityBanner(); };

  return (
    <div className="flex flex-col gap-6">
      <Card className="p-4 flex flex-col gap-3">
        <div className="flex items-center gap-2">
          <Zap className="h-4 w-4 text-vd-primary" />
          <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('connection.quickConnect')}</h2>
        </div>

        <form
          className="flex flex-wrap items-center gap-2.5"
          onSubmit={async (e) => {
            e.preventDefault();
            const target = normalizeQuickTarget(quickInput);
            if (!target || quickLaunching) return;
            if (target.startsWith('vsp://')) {
              if (hasMeshInvite(target)) setManualSaveNotice({ text: tr('connection.meshJoining'), isError: false });
              const res = await pair('', target, target, progress => {
                setManualSaveNotice({ text: formatMeshJoinProgress(progress), isError: false });
              });
              if (res.ok) {
                setManualSaveNotice({ text: res.message, isError: false });
                setQuickInput('');
              } else {
                const display = fromCommandError(res, 'pair.connectFailed');
                setManualSaveNotice({ text: display.message, isError: true, error: display });
              }
              return;
            }
            const existing = quickHost;
            if (existing && existing.paired) {
              setQuickInput('');
              await connectToRemoteDevice(existing, 1);
              return;
            }
            try {
              const saved = existing ?? (await registerRemoteHost('', target, ''));
              setQuickInput('');
              setKeyPairTarget(saved);
              setPairingKeyInput('');
              setPairStatusMsg(null);
            } catch (err) {
              const display = toDisplayError(err, 'pair.invalidAddress');
              setManualSaveNotice({ text: display.message, isError: true, error: display });
            }
          }}
        >
          <Input
            aria-label={tr('connection.addressOrKey')}
            required aria-invalid={manualSaveNotice?.isError}
            aria-describedby={hasMeshInvite(quickInput) ? 'address-room address-result' : 'address-result'}
            value={quickInput}
            type={quickInput.trim().startsWith('vsp://') ? 'password' : 'text'}
            autoComplete="off"
            onChange={(e) => { setQuickInput(e.target.value); setManualSaveNotice(null); }}
            placeholder={tr('connection.addressHint')}
            textSize="xs"
            widthClass="flex-1 min-w-[240px]"
            className="font-mono"
          />
          <Button type="submit" variant="primary" disabled={!quickInput.trim() || quickLaunching}>
            {quickLaunching ? (
              <><Loader2 className="h-4 w-4 animate-spin" />{tr('connection.connecting')}</>
            ) : (
              <><Play className="h-4 w-4" />{tr('connection.connect')}</>
            )}</Button>
        </form>
        {hasMeshInvite(quickInput) && <p id="address-room" className="text-xs text-vd-muted">{tr('connection.meshNotice')}</p>}
        <LiveNotice id={manualSaveNotice?.error ? undefined : 'address-result'} isError={manualSaveNotice?.isError}>
          {manualSaveNotice?.error ? undefined : manualSaveNotice?.text}
        </LiveNotice>
        <ErrorBanner id="address-result" error={manualSaveNotice?.error} />
      </Card>

      {shortcutPreview && (
        <Card surfaceClass="border-vd-primary/40 bg-vd-primary/8 text-vd-fg" className="p-3.5">
          <p role="status" className="text-xs font-medium text-vd-primary">{tr('connection.command')}</p>
          <code className="mt-1 block truncate font-mono text-xs text-vd-fg">{shortcutPreview}</code>
        </Card>
      )}

      <ActiveSessionsBar
        sessions={activeSessions}
        fleet={remoteHosts}
        keepWorkbenchOpen={keepWorkbenchOpen}
        savingKeepOpen={savingKeepOpen}
        onToggleKeepOpen={(keep) => void setKeepWorkbenchOpen(keep)}
        onFocus={(id) => void focusStageSession(id)}
        onDisconnect={(id) => void disconnectStageSession(id)}
      />

      <section className="flex flex-col gap-3" aria-labelledby="devices-heading">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-center gap-3">
            <h2 id="devices-heading" className="font-display text-base font-semibold text-vd-fg">{tr('connection.devices')}</h2>
            <button
              type="button"
              aria-haspopup="dialog"
              onClick={() => {
                useWorkbenchStore.setState({ settingsTarget: null });
                setDefaultsOpen(true);
              }}
              className="inline-flex items-center gap-1 rounded-full border border-vd-outline bg-vd-container px-2.5 py-0.5 font-mono text-xs text-vd-muted hover:border-vd-primary hover:text-vd-fg cursor-pointer tabular-nums"
            >
              <SlidersHorizontal className="h-3 w-3" />{tr('connection.defaults')} {formatResolutionShort(streamPreset.resolution)} · {streamPreset.fps ? streamPreset.fps + 'Hz' : tr('stream.followHost')}
            </button>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <Badge tone="emerald">
              <span className="h-1.5 w-1.5 rounded-full bg-vd-secondary" />
              {remoteHosts.filter((d) => d.online !== false).length} {tr('connection.onlineCount')}</Badge>
            <div className="inline-flex items-center rounded-[6px] border border-vd-outline bg-vd-lowest p-0.5 gap-0.5">
              <button
                type="button"
                aria-pressed={fleetViewMode === 'cards'}
                onClick={() => setFleetViewMode('cards')}
                className={cn(
                  'inline-flex items-center gap-1 rounded-[4px] px-2.5 py-1 text-xs font-medium cursor-pointer transition-colors',
                  fleetViewMode === 'cards'
                    ? 'bg-vd-primary text-vd-on-primary'
                    : 'text-vd-muted hover:text-vd-fg',
                )}
              >
                <LayoutList className="h-3.5 w-3.5" />{tr('connection.cards')}</button>
              <button
                type="button"
                aria-pressed={fleetViewMode === 'compact'}
                onClick={() => setFleetViewMode('compact')}
                className={cn(
                  'inline-flex items-center gap-1 rounded-[4px] px-2.5 py-1 text-xs font-medium cursor-pointer transition-colors',
                  fleetViewMode === 'compact'
                    ? 'bg-vd-primary text-vd-on-primary'
                    : 'text-vd-muted hover:text-vd-fg',
                )}
              >
                <LayoutGrid className="h-3.5 w-3.5" />{tr('connection.compact')}</button>
            </div>
          </div>
        </div>

        <FleetGrid
          fleet={remoteHosts}
          activeSessions={activeSessions}
          launches={launches}
          onOpenSubView={openDeviceSubView}
          onSettings={(d) => editControllerSettings(d.ed25519_pubkey_hex)}
          onConnect={(d) => void connectToRemoteDevice(d, 1)}
          onFocusSession={(id) => void focusStageSession(id)}
          onDisconnectSession={(id) => void disconnectStageSession(id)}
          onBuildShortcut={(d) => void buildShortcutCommand(d, 1)}
          onRefresh={() => void bootstrap()}
          onRemoveCustomHost={requestRemoveHost}
          onRequestPinPair={requestPin}
          onRequestKeyPair={requestKey}
        />
      </section>

      {target && (
        <ModalDialog
          open={!keyPairTarget && !pinPairSession}
          title={tr('connection.pairAgain')}
          onClose={closeRejection}
          footer={<>
            <Button variant="outline" size="sm" onClick={closeRejection}>{tr('stream.cancel')}</Button>
            <Button variant={isPhysicalLanDevice(target) ? 'outline' : 'primary'} size="sm"
              onClick={() => { closeRejection(); requestKey(target); }}>{tr('connection.key')}</Button>
            {isPhysicalLanDevice(target) && (
              <Button variant="primary" size="sm"
                onClick={() => { closeRejection(); requestPin(target); }}>{tr('devices.pinPairing')}</Button>
            )}
          </>}>
          <p className="text-sm text-vd-fg">{tr('connection.verifyHost', target.display_name)}</p>
          <p className="mt-2 break-all font-mono text-xs text-vd-muted">{target.endpoint}</p>
        </ModalDialog>
      )}

      <ModalDialog
        open={Boolean(pinPairSession)}
        title={tr('connection.pinTitle', pinPairSession?.device.display_name ?? '')}
        onClose={() => setPinPairSession(null)}
        footer={
          <Button variant="outline" size="sm" onClick={() => setPinPairSession(null)}>{tr('stream.cancel')}</Button>
        }
      >
        <p className="text-xs text-vd-muted">{tr('connection.pinHint')}</p>
        <div className="rounded-[6px] border border-vd-border bg-vd-lowest py-4 text-center font-display text-3xl font-bold tracking-widest text-vd-primary tabular-nums">
          {pinPairSession ? `${pinPairSession.pin.slice(0, 3)} ${pinPairSession.pin.slice(3)}` : ''}
        </div>
        {!pinPairSession?.waiting && pairStatusMsg?.isError && pairStatusMsg.error ? (
          <ErrorBanner error={pairStatusMsg.error} />
        ) : (
          <LiveNotice isError={pairStatusMsg?.isError}>
            {pinPairSession?.waiting ? tr('connection.waiting') : pairStatusMsg?.text}
          </LiveNotice>
        )}
      </ModalDialog>

      <ModalDialog
        open={Boolean(keyPairTarget)}
        title={tr('connection.keyTitle', keyPairTarget?.display_name ?? '')}
        onClose={() => setKeyPairTarget(null)}
        footer={
          <>
            <Button variant="outline" size="sm" onClick={() => setKeyPairTarget(null)}>{tr('stream.cancel')}</Button>
            <Button
              variant="primary"
              size="sm"
              disabled={!pairingKeyInput.trim().startsWith('vsp://')}
              onClick={() => {
                if (!keyPairTarget) return;
                if (hasMeshInvite(pairingKeyInput)) setPairStatusMsg({ text: tr('connection.meshJoining'), isError: false });
                void pair(
                  keyPairTarget.device_id,
                  keyPairTarget.endpoint,
                  pairingKeyInput.trim(),
                  progress => setPairStatusMsg({ text: formatMeshJoinProgress(progress), isError: false }),
                ).then((res) => {
                  if (res.ok) {
                    setManualSaveNotice({ text: res.message, isError: false });
                    setKeyPairTarget(null);
                  } else {
                    const display = fromCommandError(res, 'pair.connectFailed');
                    setPairStatusMsg({ text: display.message, isError: true, error: display });
                  }
                });
              }}
            >{tr('connection.confirm')}</Button>
          </>
        }
      >
        <Input
          aria-label={tr('connection.key')}
          required aria-invalid={pairStatusMsg?.isError}
          aria-describedby={hasMeshInvite(pairingKeyInput) ? 'pair-room pair-result' : 'pair-result'}
          maxLength={8192}
          type="password"
          autoComplete="off"
          value={pairingKeyInput}
          onChange={(e) => { setPairingKeyInput(e.target.value.trim()); setPairStatusMsg(null); }}
          placeholder={tr('connection.pasteKey')}
          textSize="xs"
          className="font-mono"
        />
        {hasMeshInvite(pairingKeyInput) && <p id="pair-room" className="text-xs text-vd-muted">{tr('connection.meshNotice')}</p>}
        {pairStatusMsg?.isError && pairStatusMsg.error ? (
          <ErrorBanner id="pair-result" error={pairStatusMsg.error} />
        ) : (
          <LiveNotice id="pair-result" isError={pairStatusMsg?.isError}>{pairStatusMsg?.text}</LiveNotice>
        )}
      </ModalDialog>

      <ModalDialog
        open={defaultsOpen}
        title={tr('settings.tabStreaming')}
        maxWidthClass="max-w-3xl"
        onClose={() => setDefaultsOpen(false)}
        footer={
          <Button variant="primary" size="sm" onClick={() => setDefaultsOpen(false)}>
            {tr('connection.close')}
          </Button>
        }
      >
        <Suspense fallback={<p role="status">{tr('common.loading')}</p>}>
          <ControllerSettingsCard />
        </Suspense>
      </ModalDialog>

      {removeTarget && (
        <RemovalDialog
          title={tr('devices.removeConfirmTitle')}
          message={tr(removeTarget.paired ? 'devices.removePairedBody' : 'devices.removeUnpairedBody', removeTarget.display_name)}
          detail={removeTarget.endpoint}
          action={tr('devices.removeConfirmAction')}
          error={tr('devices.removeFailed')}
          onClose={() => requestRemoveHost(null)}
          onConfirm={async () => {
            // A discovery refresh must not swap the identity behind an open confirmation.
            const current = useWorkbenchStore.getState().fleet.find(d => d.device_id === removeTarget.device_id);
            if (!current || current.is_self_host || current.paired !== removeTarget.paired ||
                current.ed25519_pubkey_hex.toLowerCase() !== removeTarget.ed25519_pubkey_hex.toLowerCase()) {
              throw new Error('Device changed');
            }
            await removeRemoteHost(removeTarget.device_id);
          }}
        />
      )}
    </div>
  );
}
