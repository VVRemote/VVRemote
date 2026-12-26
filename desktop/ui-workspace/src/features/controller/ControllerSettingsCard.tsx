import { tr } from '@/i18n';
import { useState } from 'react';
import { ControllerExperiments } from './ControllerExperiments';
import { Badge, Button, Card, Input, ModalDialog, SelectField, Switch } from '@/components/ui/Primitives';
import { useWorkbenchStore, type StreamPresetState } from '@/store/useWorkbenchStore';
import type { TierFpsChoice, TierResolutionChoice } from '@/store/workbenchTypes';

type Flag = { [K in keyof StreamPresetState]: StreamPresetState[K] extends boolean ? K : never }[keyof StreamPresetState];
type RouteTierTab = 'lan' | 'p2p' | 'relay';

export function ControllerSettingsCard() {
  const {
    fleet, hostStatus, streamPreset, devicePresets, deviceCapabilities, settingsTarget, settingsError,
    editControllerSettings, updateStreamPreset, resetStreamPresetDefaults,
  } = useWorkbenchStore();
  const [confirm, setConfirm] = useState(false);
  const [routeTab, setRouteTab] = useState<RouteTierTab>('lan');
  const hosts = fleet.filter((pc) => !pc.is_self_host && pc.paired && devicePresets[pc.ed25519_pubkey_hex.toLowerCase()]);
  const current = settingsTarget ? devicePresets[settingsTarget] : streamPreset;
  if (!current) return null;
  const selected = hosts.find((pc) => pc.ed25519_pubkey_hex.toLowerCase() === settingsTarget);
  const mac = selected?.os_family?.toLowerCase() === 'macos';
  const macSdr = mac || hostStatus?.os_family === 'macos';
  const limited = mac || selected?.os_family?.toLowerCase() === 'linux';
  const resetText = settingsTarget ? tr('stream.applyDefaults') : tr('stream.resetDefaults');

  const deviceLiveTier: RouteTierTab | null = !selected
    ? null
    : selected.route_badge === 'relay_pending_auth' || selected.route_badge === 'socks5'
      ? 'relay'
      : selected.route_badge === 'p2p_hole_punched'
        ? 'p2p'
        : 'lan';

  const lanResLabel = current.resolution === 'host'
    ? tr('stream.followHost')
    : current.resolution === 'native'
      ? tr('stream.localDisplay')
      : current.resolution.replace('x', ' × ');
  const lanFpsLabel = current.fps ? `${current.fps} Hz` : tr('stream.followHost');
  const lanMbps = current.bitrateKbps / 1000;

  const p2pCustom = (current.p2pResolution && current.p2pResolution !== 'lan')
    || (current.p2pFps !== undefined && current.p2pFps >= 0)
    || (current.p2pBitrateKbps ?? 0) > 0;
  const relayCustom = (current.relayResolution && current.relayResolution !== 'lan')
    || (current.relayFps !== undefined && current.relayFps >= 0)
    || (current.relayBitrateKbps ?? 0) > 0;

  const activeRes = routeTab === 'lan'
    ? current.resolution
    : routeTab === 'p2p'
      ? (current.p2pResolution ?? 'lan')
      : (current.relayResolution ?? 'lan');
  const activeFps = routeTab === 'lan'
    ? current.fps
    : routeTab === 'p2p'
      ? (current.p2pFps ?? -1)
      : (current.relayFps ?? -1);
  const rawTierBitrate = routeTab === 'lan'
    ? current.bitrateKbps
    : routeTab === 'p2p'
      ? (current.p2pBitrateKbps ?? 0)
      : (current.relayBitrateKbps ?? 0);
  const followsLanBitrate = routeTab !== 'lan' && rawTierBitrate <= 0;
  const displayBitrateKbps = followsLanBitrate ? current.bitrateKbps : rawTierBitrate;

  const baseResOptions = [
    { value: 'host', label: tr('stream.followHost') },
    { value: 'native', label: tr('stream.localDisplay') },
    ...['3840x2160', '2560x1440', '1920x1080', '1280x720'].map((v) => ({ value: v, label: v.replace('x', ' × ') })),
  ];
  const resOptions = routeTab === 'lan'
    ? baseResOptions
    : [{ value: 'lan', label: tr('stream.followLan', lanResLabel) }, ...baseResOptions];

  const baseFpsOptions = [0, 30, 60, 90, 120, 144, 165, 240].map((v) => ({
    value: String(v),
    label: v ? `${v} Hz` : tr('stream.followHost'),
  }));
  const fpsOptions = routeTab === 'lan'
    ? baseFpsOptions
    : [{ value: '-1', label: tr('stream.followLan', lanFpsLabel) }, ...baseFpsOptions];

  function saveTierBitrate(kbps: number) {
    if (routeTab === 'lan') updateStreamPreset({ bitrateKbps: kbps });
    else if (routeTab === 'p2p') updateStreamPreset({ p2pBitrateKbps: kbps });
    else updateStreamPreset({ relayBitrateKbps: kbps });
  }

  function toggle(field: Flag, label: string, detail: string, disabled = false, forcedChecked?: boolean) {
    const checked = forcedChecked ?? Boolean(current?.[field]);
    return (
      <div className={`flex items-center justify-between gap-3 border-t border-vd-border/60 py-3 ${disabled ? 'opacity-60' : ''}`}>
        <div>
          <span className="block text-[0.8125rem] font-medium text-vd-fg">{label}</span>
          <span className="text-xs text-vd-muted">{detail}</span>
        </div>
        <Switch ariaLabel={label} tone="primary" checked={checked} disabled={disabled}
          onCheckedChange={(value) => updateStreamPreset({ [field]: value })} />
      </div>
    );
  }

  const tierTabs: Array<{ id: RouteTierTab; label: string; custom: boolean; activeCls: string }> = [
    { id: 'lan', label: tr('stream.routeLan'), custom: false, activeCls: 'border-vd-secondary/50 bg-vd-secondary/15 text-vd-secondary font-semibold' },
    { id: 'p2p', label: tr('stream.routeP2p'), custom: Boolean(p2pCustom), activeCls: 'border-vd-primary/50 bg-vd-primary/15 text-vd-primary font-semibold' },
    { id: 'relay', label: tr('stream.routeRelay'), custom: Boolean(relayCustom), activeCls: 'border-vd-tertiary/50 bg-vd-tertiary/15 text-vd-tertiary font-semibold' },
  ];

  return (
    <Card className="flex flex-col gap-4 p-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <h2 className="font-display text-sm font-semibold text-vd-fg">
            {settingsTarget ? tr('stream.devicePreferences') : tr('stream.defaultPreferences')}
          </h2>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <SelectField ariaLabel={tr('stream.editTarget')} className="max-w-56" value={settingsTarget ?? ''}
            onChange={(key) => editControllerSettings(key || null)}
            options={[{ value: '', label: tr('stream.globalDefaults') }, ...hosts.map((pc) => ({
              value: pc.ed25519_pubkey_hex.toLowerCase(), label: pc.display_name,
            }))]} />
          <Button variant="outline" size="sm" onClick={() => setConfirm(true)}>{resetText}</Button>
        </div>
      </div>
      {settingsError && <p role="alert" className="text-xs text-vd-error">{tr('stream.saveFailure', settingsError)}</p>}

      <div role="tablist" className="inline-flex flex-wrap items-center gap-1.5 rounded-lg border border-vd-border bg-vd-surface p-1 self-start">
        {tierTabs.map((t) => {
          const isSelected = routeTab === t.id;
          const isDeviceRoute = deviceLiveTier === t.id;
          return (
            <button key={t.id} type="button" role="tab" aria-selected={isSelected}
              onClick={() => setRouteTab(t.id)}
              className={`inline-flex items-center gap-1.5 rounded-md border px-3 py-1 text-xs transition ${
                isSelected ? t.activeCls : 'border-transparent text-vd-muted opacity-75 hover:bg-vd-high hover:text-vd-fg'
              }`}>
              <span>{t.label}{t.custom ? ' •' : ''}</span>
              {isDeviceRoute && (
                <span className="rounded bg-vd-high px-1.5 py-0.5 text-[10px] font-medium text-vd-fg">
                  {tr('stream.activeRoute')}
                </span>
              )}
            </button>
          );
        })}
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <label className="flex flex-col gap-1 text-xs text-vd-muted">{tr('stream.resolution')}
          <SelectField ariaLabel={tr('stream.resolution')} value={activeRes}
            onChange={(v) => {
              if (routeTab === 'lan') updateStreamPreset({ resolution: v as StreamPresetState['resolution'] });
              else if (routeTab === 'p2p') updateStreamPreset({ p2pResolution: v as TierResolutionChoice });
              else updateStreamPreset({ relayResolution: v as TierResolutionChoice });
            }}
            options={resOptions} />
        </label>
        <label className="flex flex-col gap-1 text-xs text-vd-muted">{tr('stream.fpsLimit')}
          <SelectField ariaLabel={tr('stream.fpsLimit')} value={String(activeFps)}
            onChange={(v) => {
              const num = Number(v);
              if (routeTab === 'lan') updateStreamPreset({ fps: num as StreamPresetState['fps'] });
              else if (routeTab === 'p2p') updateStreamPreset({ p2pFps: num as TierFpsChoice });
              else updateStreamPreset({ relayFps: num as TierFpsChoice });
            }}
            options={fpsOptions} />
        </label>
        <div className="flex flex-col gap-1 text-xs text-vd-muted">
          <div className="flex items-center justify-between gap-1">
            <span>{tr('stream.bitrateRange')}</span>
            {routeTab !== 'lan' && (
              <button type="button"
                onClick={() => saveTierBitrate(followsLanBitrate ? current.bitrateKbps : 0)}
                className={`rounded px-1.5 py-0.5 text-[11px] font-medium transition ${
                  followsLanBitrate
                    ? 'bg-vd-high text-vd-muted'
                    : routeTab === 'p2p'
                      ? 'bg-vd-primary/15 text-vd-primary'
                      : 'bg-vd-tertiary/15 text-vd-tertiary'
                }`}>
                {followsLanBitrate ? `${tr('stream.followLanBitrate')} (${lanMbps}M)` : tr('stream.independentBitrate')}
              </button>
            )}
          </div>
          <Input
            key={`${String(settingsTarget)}-${routeTab}-${rawTierBitrate}-${current.bitrateKbps}`}
            type="number" min={1.5} max={250} step={0.5} aria-label={tr('stream.bitrate')}
            className={followsLanBitrate ? 'opacity-70' : ''}
            defaultValue={displayBitrateKbps / 1000}
            onKeyDown={(e) => { if (e.key === 'Enter') e.currentTarget.blur(); }}
            onBlur={(e) => {
              const value = Number(e.currentTarget.value);
              const kbps = Number.isFinite(value) && value > 0
                ? Math.min(250000, Math.max(1500, Math.round(value * 1000))) : displayBitrateKbps;
              e.currentTarget.value = String(kbps / 1000);
              if (routeTab === 'lan') {
                if (kbps !== current.bitrateKbps) saveTierBitrate(kbps);
              } else if (!followsLanBitrate ? kbps !== rawTierBitrate : kbps !== current.bitrateKbps) {
                saveTierBitrate(kbps);
              }
            }} />
        </div>
        <label className="flex flex-col gap-1 text-xs text-vd-muted">{tr('stream.codec')}
          <SelectField ariaLabel={tr('stream.codec')} value={current.codec}
            onChange={(v) => updateStreamPreset({ codec: v as StreamPresetState['codec'] })}
            options={[
              { value: 'auto', label: tr('stream.automatic') }, { value: 'av1', label: 'AV1' },
              { value: 'hevc', label: 'HEVC (H.265)' }, { value: 'h264', label: 'H.264' },
            ]} />
        </label>
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-[0.8125rem] text-vd-fg">{tr('stream.displayMode')}</span>
        {limited ? <Badge tone="sky">{mac ? tr('stream.keepMac') : tr('stream.keepLinux')}</Badge> :
        current.privacyScreen ? <Badge tone="sky">{tr('stream.exclusivePrivacy')}</Badge> : current.asSecondary ? <Badge tone="sky">{tr('stream.secondScreen')}</Badge> : (
          <SelectField ariaLabel={tr('stream.displayMode')} value={current.displayMode}
            onChange={(v) => updateStreamPreset({ displayMode: v as StreamPresetState['displayMode'] })}
            options={[
              { value: 'virtual', label: tr('stream.exclusiveIfNeeded') }, { value: 'physical', label: tr('stream.resizeHost') },
              { value: 'mirror', label: tr('stream.keepHost') },
            ]} />
        )}
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-vd-border/60 pt-3">
        <div>
          <span className="block text-[0.8125rem] font-medium text-vd-fg">{tr('stream.audio')}</span>
          <span className="text-xs text-vd-muted">
            {current.privacyScreen ? tr('stream.privacyAudioNote') : tr('stream.audioHint')}
          </span>
        </div>
        <div role="radiogroup" aria-label={tr('stream.audio')} className="inline-flex rounded-lg border border-vd-border bg-vd-surface p-0.5">
          {([
            ['controller', tr('stream.playHere')],
            ['host', tr('stream.playThere')],
            ['both', tr('stream.playBoth')],
          ] as const).map(([val, label]) => {
            const effective = current.privacyScreen ? 'controller' : (current.audioOutputMode ?? 'controller');
            const active = effective === val;
            const locked = current.privacyScreen && val !== 'controller';
            return (
              <button key={val} type="button" role="radio" aria-checked={active} disabled={locked}
                onClick={() => updateStreamPreset({ audioOutputMode: val })}
                className={`rounded-md px-2.5 py-1 text-xs font-medium transition ${
                  active ? 'bg-vd-primary text-vd-on-primary' : 'text-vd-muted hover:bg-vd-high hover:text-vd-fg'
                } ${locked ? 'cursor-not-allowed opacity-45' : ''}`}>
                {label}
              </button>
            );
          })}
        </div>
      </div>
      <div className="grid gap-x-6 md:grid-cols-2">
        {toggle('privacyScreen', tr('stream.privacy'), limited ? (current.privacyScreen ? tr('stream.privacyNotAllowed') : tr('stream.notSupported')) :
          tr('stream.privacyDescription'), limited && !current.privacyScreen)}
        {toggle(
          'privacyCurtain',
          tr('stream.curtain'),
          limited ? (current.privacyCurtain ? tr('stream.privacyNotAllowed') : tr('stream.notSupported')) :
            current.privacyScreen ? tr('stream.curtainLocked') : tr('stream.curtainDescription'),
          current.privacyScreen || (limited && !current.privacyCurtain),
          current.privacyScreen ? true : undefined,
        )}
        {toggle('asSecondary', tr('stream.secondary'), limited ? tr('stream.notSupported') : current.privacyScreen ? tr('stream.privacyExclusive') : tr('stream.secondaryDescription'),
          limited || current.privacyScreen, limited || current.privacyScreen ? false : undefined)}
        {toggle('stretchToFit', tr('stream.stretch'), tr('stream.stretchDescription'))}
        {toggle('renderCursor', tr('stream.localCursor'), tr('stream.localCursorDescription'))}
        {toggle('directTouch', tr('stream.touch'), tr('stream.touchDescription'))}
        {toggle('gamepadInput', tr('stream.gamepad'), mac ? tr('stream.notSupported') : tr('stream.gamepadDescription'),
          mac, mac ? false : undefined)}
        {toggle('showStats', tr('stream.stats'), tr('stream.statsDescription'))}
        {toggle('streamWarnings', tr('stream.warnings'), tr('stream.warningsDescription'))}
        {toggle('autoSyncClipboard', tr('stream.clipboard'), tr('stream.clipboardDescription'))}
        {toggle('enableHdr10', tr('stream.hdr'), macSdr ? tr('stream.notSupported') : tr('stream.hdrDescription'),
          macSdr || current.codec === 'h264', macSdr ? false : undefined)}
        {toggle('enableDuplexMic', tr('stream.microphone'), tr('stream.microphoneDescription'))}
        {toggle('dragDropTransfer', tr('stream.dragFiles'), tr('stream.dragFilesDescription'))}
      </div>
      <ControllerExperiments current={current} global={settingsTarget ? streamPreset.experimentRequests : undefined}
        capabilities={settingsTarget ? deviceCapabilities[settingsTarget] : undefined}
        save={(experimentRequests) => updateStreamPreset({ experimentRequests })} />
      <ModalDialog open={confirm} title={resetText} onClose={() => setConfirm(false)} footer={
        <><Button variant="outline" size="sm" onClick={() => setConfirm(false)}>{tr('stream.cancel')}</Button>
          <Button variant="primary" size="sm" onClick={() => { resetStreamPresetDefaults(); setConfirm(false); }}>
            {resetText}
          </Button></>}>
        <p className="text-sm text-vd-muted">{settingsTarget
          ? tr('stream.confirmOverwrite', selected?.display_name ?? tr('stream.thisComputer'))
          : tr('stream.resetConfirmation')}</p>
      </ModalDialog>
    </Card>
  );
}
