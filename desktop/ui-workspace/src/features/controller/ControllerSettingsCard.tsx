import { tr } from '@/i18n';
import { useEffect, useId, useState, type KeyboardEvent } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ControllerExperiments } from './ControllerExperiments';
import { DeviceDefaultsDialog } from './DeviceDefaultsDialog';
import { Badge, Button, Card, Input, ModalDialog, SelectField, Switch } from '@/components/ui/Primitives';
import { ErrorBanner } from '@/components/ui/ErrorBanner';
import { useWorkbenchStore, type StreamPresetState } from '@/store/useWorkbenchStore';
import type { DeviceSetting, TierFpsChoice, TierResolutionChoice } from '@/store/workbenchTypes';

type Flag = { [K in keyof StreamPresetState]: StreamPresetState[K] extends boolean ? K : never }[keyof StreamPresetState];
type RouteTierTab = 'lan' | 'p2p' | 'relay';

function moveSelection(event: KeyboardEvent<HTMLDivElement>) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.nativeEvent.isComposing) return;
  const radio = event.currentTarget.getAttribute('role') === 'radiogroup';
  const choices = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>(
    radio ? 'button[role=radio]:enabled' : 'button[role=tab]:enabled',
  ));
  const index = choices.indexOf(event.target as HTMLButtonElement);
  if (index < 0) return;
  const { key } = event;
  let next = index;
  if (key === 'Home') next = 0;
  else if (key === 'End') next = choices.length - 1;
  else if (key === 'ArrowLeft' || (radio && key === 'ArrowUp')) next--;
  else if (key === 'ArrowRight' || (radio && key === 'ArrowDown')) next++;
  else return;
  event.preventDefault();
  const item = choices[(next + choices.length) % choices.length];
  if (item === choices[index]) return;
  item.focus();
  item.click();
}

function BitrateInput({ id, kbps, inherited, save }: {
  id: string; kbps: number; inherited: boolean; save: (kbps: number) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  function commit() {
    if (draft === null) return;
    const value = Number(draft);
    const next = Number.isFinite(value) && value > 0
      ? Math.min(250000, Math.max(1500, Math.round(value * 1000))) : kbps;
    setDraft(null);
    if (next !== kbps) save(next);
  }
  return (
    <Input id={id} type="number" min={1.5} max={250} step={0.5}
      surfaceClass={inherited ? 'bg-vd-high text-vd-muted' : undefined}
      value={draft ?? kbps / 1000} onChange={e => setDraft(e.currentTarget.value)}
      onKeyDown={e => { if (e.key === 'Enter' && !e.nativeEvent.isComposing) commit(); }}
      onBlur={commit} />
  );
}

export function ControllerSettingsCard({ inDialog = false }: { inDialog?: boolean }) {
  const {
    fleet, localOs, streamPreset, devicePresets, deviceOverrides, deviceCapabilities, settingsTarget: pageTarget, settingsError,
    editControllerSettings, updateStreamPreset: updateProfile, resetStreamPresetDefaults: resetProfile,
  } = useWorkbenchStore(useShallow(s => ({
    fleet: s.fleet, localOs: s.hostStatus?.os_family, streamPreset: s.streamPreset, devicePresets: s.devicePresets,
    deviceOverrides: s.deviceOverrides, deviceCapabilities: s.deviceCapabilities,
    settingsTarget: s.settingsTarget, settingsError: s.settingsError,
    editControllerSettings: s.editControllerSettings, updateStreamPreset: s.updateStreamPreset,
    resetStreamPresetDefaults: s.resetStreamPresetDefaults,
  })));
  const [confirm, setConfirm] = useState(false);
  const [routeTab, setRouteTab] = useState<RouteTierTab>('lan');
  const [dialogTarget, setDialogTarget] = useState<string | null>(null);
  const id = useId();
  const hosts = fleet.filter((pc) => !pc.is_self_host && pc.paired && devicePresets[pc.ed25519_pubkey_hex.toLowerCase()]);
  const settingsTarget = inDialog ? dialogTarget : pageTarget;
  const selected = hosts.find((pc) => pc.ed25519_pubkey_hex.toLowerCase() === settingsTarget);
  useEffect(() => {
    if (inDialog && dialogTarget && !selected) setDialogTarget(null);
  }, [inDialog, dialogTarget, selected]);
  const current = settingsTarget ? devicePresets[settingsTarget] : streamPreset;
  if (!current || (inDialog && dialogTarget && !selected)) return null;
  // A blur or confirmation must save the profile that rendered the control.
  const updateStreamPreset = (patch: Partial<Pick<StreamPresetState, DeviceSetting>>) => updateProfile(patch, settingsTarget);
  const resetStreamPresetDefaults = (fields?: DeviceSetting[]) => resetProfile(fields, settingsTarget);
  const mac = selected?.os_family?.toLowerCase() === 'macos';
  const macSdr = mac || localOs === 'macos';
  const hdrDisabled = macSdr || current.codec === 'h264';
  const canRequest444 = current.codec === 'h264' || (current.codec === 'auto' && !current.enableHdr10);
  const limited = mac || selected?.os_family?.toLowerCase() === 'linux';
  const resetText = tr('stream.resetDefaults');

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
      <div className="flex items-center justify-between gap-3 border-t border-vd-border/60 py-3">
        <div>
          <span className="block text-[0.8125rem] font-medium text-vd-fg">{label}</span>
          <span id={`${id}-${field}`} className="text-xs text-vd-muted">{detail}</span>
        </div>
        <Switch ariaLabel={label} aria-describedby={`${id}-${field}`} tone="primary" checked={checked} disabled={disabled}
          onCheckedChange={(value) => updateStreamPreset({ [field]: value })} />
      </div>
    );
  }

  const tierTabs: Array<{ id: RouteTierTab; label: string; custom: boolean; activeCls: string }> = [
    { id: 'lan', label: tr('stream.routeLan'), custom: false, activeCls: 'border-vd-secondary bg-vd-secondary-box text-vd-on-secondary-box font-semibold' },
    { id: 'p2p', label: tr('stream.routeP2p'), custom: Boolean(p2pCustom), activeCls: 'border-vd-primary bg-vd-primary-box text-vd-on-primary-box font-semibold' },
    { id: 'relay', label: tr('stream.routeRelay'), custom: Boolean(relayCustom), activeCls: 'border-vd-tertiary bg-vd-tertiary-box text-vd-on-tertiary-box font-semibold' },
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
            onChange={(key) => {
              setConfirm(false);
              if (inDialog) setDialogTarget(key || null);
              else editControllerSettings(key || null);
            }}
            options={[{ value: '', label: tr('stream.globalDefaults') }, ...hosts.map((pc) => ({
              value: pc.ed25519_pubkey_hex.toLowerCase(), label: pc.display_name,
            }))]} />
          {settingsTarget ? (
            <DeviceDefaultsDialog key={settingsTarget} name={selected?.display_name ?? tr('stream.thisComputer')}
              fields={deviceOverrides[settingsTarget] ?? []} follow={resetStreamPresetDefaults} />
          ) : <Button variant="outline" size="sm" onClick={() => setConfirm(true)}>{resetText}</Button>}
        </div>
      </div>
      <ErrorBanner error={settingsError?.hostKey === undefined || settingsError.hostKey === settingsTarget ? settingsError : null} />

      <div role="tablist" aria-label={tr('stream.routeSettings')} onKeyDown={moveSelection}
        className="inline-flex flex-wrap items-center gap-1.5 rounded-lg border border-vd-border bg-vd-surface p-1 self-start">
        {tierTabs.map((t) => {
          const isSelected = routeTab === t.id;
          const isDeviceRoute = deviceLiveTier === t.id;
          return (
            <button key={t.id} type="button" role="tab" aria-selected={isSelected}
              aria-description={t.custom ? tr('stream.customRoute') : undefined}
              tabIndex={isSelected ? 0 : -1} id={`${id}-tab-${t.id}`} aria-controls={`${id}-panel-${t.id}`}
              onClick={() => setRouteTab(t.id)}
              className={`inline-flex items-center gap-1.5 rounded-md border px-3 py-1 text-xs transition ${
                isSelected ? t.activeCls : 'border-transparent text-vd-muted hover:bg-vd-high hover:text-vd-fg'
              }`}>
              <span>{t.label}{t.custom && <span aria-hidden> •</span>}</span>
              {isDeviceRoute && (
                <span className="rounded bg-vd-high px-1.5 py-0.5 text-xs font-medium text-vd-fg">
                  {tr('stream.activeRoute')}
                </span>
              )}
            </button>
          );
        })}
      </div>

      {tierTabs.map(t => t.id !== routeTab && (
        <div key={t.id} role="tabpanel" hidden id={`${id}-panel-${t.id}`} aria-labelledby={`${id}-tab-${t.id}`} />
      ))}
      <div role="tabpanel" id={`${id}-panel-${routeTab}`} aria-labelledby={`${id}-tab-${routeTab}`}
        className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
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
            <label htmlFor={`${id}-bitrate`}>{tr('stream.bitrateRange')}</label>
            {routeTab !== 'lan' && (
              <button type="button" aria-pressed={followsLanBitrate}
                onClick={() => saveTierBitrate(followsLanBitrate ? current.bitrateKbps : 0)}
                className={`rounded border px-1.5 py-0.5 text-xs font-medium transition ${
                  followsLanBitrate
                    ? 'border-vd-outline bg-vd-high text-vd-muted'
                    : routeTab === 'p2p'
                      ? 'border-vd-primary bg-vd-primary-box text-vd-on-primary-box'
                      : 'border-vd-tertiary bg-vd-tertiary-box text-vd-on-tertiary-box'
                }`}>
                {followsLanBitrate ? `${tr('stream.followLanBitrate')} (${lanMbps}M)` : tr('stream.independentBitrate')}
              </button>
            )}
          </div>
          <BitrateInput key={`${settingsTarget}:${routeTab}`} id={`${id}-bitrate`}
            kbps={displayBitrateKbps} inherited={followsLanBitrate} save={saveTierBitrate} />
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
          <span id={`${id}-audio`} className="text-xs text-vd-muted">
            {current.privacyScreen ? tr('stream.privacyAudioNote') : tr('stream.audioHint')}
          </span>
        </div>
        <div role="radiogroup" aria-label={tr('stream.audio')} aria-describedby={`${id}-audio`}
          onKeyDown={moveSelection} className="inline-flex rounded-lg border border-vd-border bg-vd-surface p-0.5">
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
                tabIndex={active ? 0 : -1}
                onClick={() => { if (!active) updateStreamPreset({ audioOutputMode: val }); }}
                className={`rounded-md px-2.5 py-1 text-xs font-medium transition ${
                  active ? 'bg-vd-primary text-vd-on-primary' : 'text-vd-muted hover:bg-vd-high hover:text-vd-fg'
                } ${locked ? 'cursor-not-allowed opacity-45' : ''}`}>
                {label}
              </button>
            );
          })}
        </div>
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-vd-border/60 pt-3">
        <div>
          <span className="block text-[0.8125rem] font-medium text-vd-fg">{tr('stream.viewportMode')}</span>
          <span className="text-xs text-vd-muted">{tr('stream.viewportModeHint')}</span>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <SelectField
            ariaLabel={tr('stream.viewportMode')}
            value={current.viewportMode}
            onChange={(mode) => updateStreamPreset({ viewportMode: mode as StreamPresetState['viewportMode'] })}
            options={[
              { value: 'auto', label: tr('stream.viewportAuto') },
              { value: 'fit', label: tr('stream.viewportFit') },
              { value: 'actual', label: tr('stream.viewportActual') },
              { value: 'stretch', label: tr('stream.viewportStretch') },
              { value: 'custom', label: tr('stream.viewportCustom') },
            ]}
          />
          {current.viewportMode === 'custom' && (
            <label className="inline-flex items-center gap-2 text-xs text-vd-muted font-mono tabular-nums">
              <input type="range" className="accent-vd-primary" min={50} max={200} step={5} aria-label={tr('stream.viewportZoom')}
                value={current.viewportZoomPercent}
                onChange={e => updateStreamPreset({ viewportZoomPercent: Number(e.currentTarget.value) })} />
              <span>{current.viewportZoomPercent}%</span>
            </label>
          )}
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
          hdrDisabled, hdrDisabled ? false : undefined)}
        {toggle('requestYuv444', tr('stream.yuv444'), tr(canRequest444 ? 'stream.yuv444Description' : 'stream.yuv444RequiresSdr'),
          !canRequest444, canRequest444 ? undefined : false)}
        {toggle('enableDuplexMic', tr('stream.microphone'), tr('stream.microphoneDescription'))}
        {toggle('dragDropTransfer', tr('stream.dragFiles'), tr('stream.dragFilesDescription'))}
      </div>
      <ControllerExperiments current={current} global={settingsTarget ? streamPreset.experimentRequests : undefined}
        capabilities={settingsTarget ? deviceCapabilities[settingsTarget] : undefined}
        save={(experimentRequests) => updateStreamPreset({ experimentRequests })} />
      <ModalDialog open={confirm && !settingsTarget} title={resetText} onClose={() => setConfirm(false)} footer={
        <><Button variant="outline" size="sm" onClick={() => setConfirm(false)}>{tr('stream.cancel')}</Button>
          <Button variant="primary" size="sm" onClick={() => { resetStreamPresetDefaults(); setConfirm(false); }}>
            {resetText}
          </Button></>}>
        <p className="text-sm text-vd-muted">{tr('stream.resetConfirmation')}</p>
      </ModalDialog>
    </Card>
  );
}
