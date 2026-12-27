import { tr } from '@/i18n';
import { hasMeshInvite, isEncryptedMeshInvite, isLegacyPlaintextMeshInvite } from '@/lib/meshInvitation';
import { MeshInviteFields } from './MeshInviteFields';
import { useState } from 'react';
import { VSP_ERR_CONNECTION_TIMED_OUT } from '@/generated/vspConstants';
import {
  LayoutGrid,
  LayoutList,
  Play,
  ShieldAlert,
  SlidersHorizontal,
  Zap,
} from 'lucide-react';
import { Badge, Button, Card, Input, LiveNotice, ModalDialog } from '@/components/ui/Primitives';
import {
  FleetCardsGrid,
  isPhysicalLanDevice,
  FleetScreenWallGrid,
  formatResolutionShort,
} from '@/features/controller/FleetCardsAndWall';
import { type FleetDeviceCard } from '@/lib/tauriBridge';
import { cn } from '@/lib/utils';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

function generateRandomPin6(): string {
  const buf = new Uint32Array(1);
  if (typeof crypto !== 'undefined' && crypto.getRandomValues) {
    crypto.getRandomValues(buf);
  } else {
    buf[0] = Math.floor(Math.random() * 1_000_000);
  }
  return String(buf[0] % 1_000_000).padStart(6, '0');
}

function normalizeQuickTarget(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.startsWith('vsp://')) return trimmed;
  if (trimmed.startsWith('[')) return trimmed.includes(']:') ? trimmed : `${trimmed}:47999`;
  return trimmed.includes(':') ? trimmed : `${trimmed}:47999`;
}

type PairNotice = { text: string; isError: boolean };

export function ControllerWorkbenchView() {
  const fleet = useWorkbenchStore(s => s.fleet);
  const fleetViewMode = useWorkbenchStore(s => s.fleetViewMode);
  const streamPreset = useWorkbenchStore(s => s.streamPreset);
  const shortcutPreview = useWorkbenchStore(s => s.shortcutPreview);
  const securityAlert = useWorkbenchStore(s => s.stageStatus?.security_alert_banner);
  const lastExitCode = useWorkbenchStore(s => s.stageStatus?.last_exit_code);
  const rejected = useWorkbenchStore(s => s.stageStatus?.phase === 'security_pin_rejected'
    ? s.stageStatus.pairing_target : null);
  const {
    setFleetViewMode,
    openDeviceSubView,
    editControllerSettings,
    connectToRemoteDevice,
    buildShortcutCommand,
    dismissSecurityBanner,
    setActiveSection,
    pairRemoteDevice,
    registerRemoteHost,
    removeRemoteHost,
    bootstrap,
  } = useWorkbenchStore.getState();

  const [quickInput, setQuickInput] = useState('');
  const [quickPassphrase, setQuickPassphrase] = useState('');
  const [quickLegacyConfirmed, setQuickLegacyConfirmed] = useState(false);
  const [keyPairTarget, setKeyPairTarget] = useState<FleetDeviceCard | null>(null);
  const [pairingKeyInput, setPairingKeyInput] = useState('');
  const [keyPassphrase, setKeyPassphrase] = useState('');
  const [keyLegacyConfirmed, setKeyLegacyConfirmed] = useState(false);
  const [pinPairSession, setPinPairSession] = useState<{
    device: FleetDeviceCard;
    pin: string;
    waiting: boolean;
  } | null>(null);
  const [pairStatusMsg, setPairStatusMsg] = useState<PairNotice | null>(null);
  const [manualSaveNotice, setManualSaveNotice] = useState<PairNotice | null>(null);

  const sameKey = (d: FleetDeviceCard) => Boolean(rejected?.ed25519_pubkey_hex)
    && d.ed25519_pubkey_hex.toLowerCase() === rejected?.ed25519_pubkey_hex.toLowerCase();
  const target = rejected && (fleet.find(sameKey) ?? rejected);
  const remoteHosts = fleet.filter(d => !d.is_self_host && (d.paired || d.online !== false || sameKey(d)))
    .map(d => sameKey(d) ? { ...d, paired: false, connectable: false, apps: [] } : d);
  const pairedWallHosts = remoteHosts.filter((d) => d.paired && d.online !== false);

  // Native failures can include the submitted URL. Keep invitations out of live regions.
  const pair = (
    deviceId: string,
    endpoint: string,
    input: string,
    options?: { passphrase?: string; allowLegacyPlaintext?: boolean },
  ) =>
    pairRemoteDevice(deviceId, endpoint, input, options).catch(() => ({ ok: false, message: tr('connection.failed') }));
  const requestPin = (device: FleetDeviceCard) => {
    const pin = generateRandomPin6();
    setPairStatusMsg(null);
    setPinPairSession({ device, pin, waiting: true });
    void pair(device.device_id, device.endpoint, pin).then(res => {
      if (res.ok) setManualSaveNotice({ text: res.message, isError: false });
      else setPairStatusMsg({ text: res.message, isError: true });
      setPinPairSession(cur => cur?.pin === pin ? (res.ok ? null : { ...cur, waiting: false }) : cur);
    });
  };
  const requestKey = (device: FleetDeviceCard) => {
    setKeyPairTarget(device);
    setPairingKeyInput('');
    setKeyPassphrase('');
    setKeyLegacyConfirmed(false);
    setPairStatusMsg(null);
  };
  const closeRejection = () => { void dismissSecurityBanner(); };

  return (
    <div className="flex flex-col gap-6">
      {securityAlert && !target && (
        <Card className="border-vd-error/45 bg-vd-error-box/40 p-4">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="flex items-start gap-2.5 min-w-0 flex-1">
              <ShieldAlert className="mt-0.5 h-5 w-5 shrink-0 text-vd-error" />
              <div role="alert" className="min-w-0">
                <p className="text-sm font-semibold text-vd-fg">
                  {lastExitCode === VSP_ERR_CONNECTION_TIMED_OUT ? tr('connection.disconnected') : tr('connection.failed')}
                </p>
                <p className="mt-0.5 text-xs text-vd-muted">{securityAlert}</p>
              </div>
            </div>
            <Button variant="danger" size="xs" onClick={() => void dismissSecurityBanner()}>{tr('connection.close')}</Button>
          </div>
        </Card>
      )}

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
            if (!target) return;
            if (target.startsWith('vsp://')) {
              if (hasMeshInvite(target)) setManualSaveNotice({ text: tr('connection.meshJoining'), isError: false });
              const res = await pair('', target, target, {
                passphrase: quickPassphrase.trim() || undefined,
                allowLegacyPlaintext: quickLegacyConfirmed,
              });
              setManualSaveNotice({ text: res.message, isError: !res.ok });
              if (res.ok) {
                setQuickInput('');
                setQuickPassphrase('');
                setQuickLegacyConfirmed(false);
              }
              return;
            }
            const existing = remoteHosts.find((d) => d.endpoint === target);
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
              setManualSaveNotice({ text: err instanceof Error ? err.message : String(err), isError: true });
            }
          }}
        >
          <Input
            aria-label={tr('connection.addressOrKey')}
            required aria-invalid={manualSaveNotice?.isError}
            aria-describedby={hasMeshInvite(quickInput) ? 'address-room address-result' : 'address-result'}
            value={quickInput}
            type={hasMeshInvite(quickInput) ? 'password' : 'text'}
            autoComplete="off"
            onChange={(e) => {
              setQuickInput(e.target.value);
              setQuickLegacyConfirmed(false);
              setManualSaveNotice(null);
            }}
            placeholder={tr('connection.addressHint')}
            className="font-mono text-xs flex-1 min-w-[240px]"
          />
          <Button
            type="submit"
            variant="primary"
            disabled={
              !quickInput.trim()
              || (isEncryptedMeshInvite(quickInput) && !quickPassphrase.trim())
              || (isLegacyPlaintextMeshInvite(quickInput) && !quickLegacyConfirmed)
            }
          >
            <Play className="h-4 w-4" />{tr('connection.connect')}</Button>
        </form>
        <MeshInviteFields
          raw={quickInput}
          idPrefix="address"
          passphrase={quickPassphrase}
          onPassphraseChange={setQuickPassphrase}
          legacyConfirmed={quickLegacyConfirmed}
          onLegacyConfirmedChange={setQuickLegacyConfirmed}
        />
        <LiveNotice id="address-result" isError={manualSaveNotice?.isError}>{manualSaveNotice?.text}</LiveNotice>
      </Card>

      {shortcutPreview && (
        <Card className="border-vd-primary/40 bg-vd-primary/8 p-3.5">
          <p role="status" className="text-xs font-medium text-vd-primary">{tr('connection.command')}</p>
          <code className="mt-1 block truncate font-mono text-xs text-vd-fg">{shortcutPreview}</code>
        </Card>
      )}

      <section className="flex flex-col gap-3" aria-labelledby="devices-heading">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-center gap-3">
            <h2 id="devices-heading" className="font-display text-base font-semibold text-vd-fg">{tr('connection.devices')}</h2>
            <button
              type="button"
              onClick={() => setActiveSection('settings')}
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
                aria-pressed={fleetViewMode === 'wall'}
                onClick={() => setFleetViewMode('wall')}
                className={cn(
                  'inline-flex items-center gap-1 rounded-[4px] px-2.5 py-1 text-xs font-medium cursor-pointer transition-colors',
                  fleetViewMode === 'wall'
                    ? 'bg-vd-primary text-vd-on-primary'
                    : 'text-vd-muted hover:text-vd-fg',
                )}
              >
                <LayoutGrid className="h-3.5 w-3.5" />{tr('connection.wall')}</button>
            </div>
          </div>
        </div>

        {fleetViewMode === 'cards' ? (
          <FleetCardsGrid
            fleet={remoteHosts}
            onOpenSubView={openDeviceSubView}
            onSettings={(d) => editControllerSettings(d.ed25519_pubkey_hex)}
            onConnect={(d) => void connectToRemoteDevice(d, 1)}
            onBuildShortcut={(d) => void buildShortcutCommand(d, 1)}
            onRefresh={() => void bootstrap()}
            onRemoveCustomHost={(id) => void removeRemoteHost(id)}
            onRequestPinPair={requestPin}
            onRequestKeyPair={requestKey}
          />
        ) : (
          <FleetScreenWallGrid
            hosts={pairedWallHosts}
            onOpenApps={(id) => openDeviceSubView(id, 'apps')}
            onConnect={(h) => void connectToRemoteDevice(h, 1)}
          />
        )}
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
        <LiveNotice isError={pairStatusMsg?.isError}>
          {pinPairSession?.waiting ? tr('connection.waiting') : pairStatusMsg?.text}
        </LiveNotice>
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
              disabled={
                !pairingKeyInput.trim().startsWith('vsp://')
                || (isEncryptedMeshInvite(pairingKeyInput) && !keyPassphrase.trim())
                || (isLegacyPlaintextMeshInvite(pairingKeyInput) && !keyLegacyConfirmed)
              }
              onClick={() => {
                if (!keyPairTarget) return;
                if (hasMeshInvite(pairingKeyInput)) setPairStatusMsg({ text: tr('connection.meshJoining'), isError: false });
                void pair(
                  keyPairTarget.device_id,
                  keyPairTarget.endpoint,
                  pairingKeyInput.trim(),
                  { passphrase: keyPassphrase.trim() || undefined, allowLegacyPlaintext: keyLegacyConfirmed },
                ).then((res) => {
                  if (res.ok) {
                    setManualSaveNotice({ text: res.message, isError: false });
                    setKeyPairTarget(null);
                  } else setPairStatusMsg({ text: res.message, isError: true });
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
          onChange={(e) => {
            setPairingKeyInput(e.target.value.trim());
            setKeyLegacyConfirmed(false);
            setPairStatusMsg(null);
          }}
          placeholder={tr('connection.pasteKey')}
          className="font-mono text-xs"
        />
        <MeshInviteFields
          raw={pairingKeyInput}
          idPrefix="pair"
          passphrase={keyPassphrase}
          onPassphraseChange={setKeyPassphrase}
          legacyConfirmed={keyLegacyConfirmed}
          onLegacyConfirmedChange={setKeyLegacyConfirmed}
        />
        <LiveNotice id="pair-result" isError={pairStatusMsg?.isError}>{pairStatusMsg?.text}</LiveNotice>
      </ModalDialog>
    </div>
  );
}
