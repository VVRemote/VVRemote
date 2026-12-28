import { tr } from '@/i18n';
import { matchesDevice } from '@/store/stageSessions';
import {
  Eye,
  FolderSync,
  KeyRound,
  LayoutGrid,
  Link2,
  Loader2,
  Monitor,
  Power,
  QrCode,
  RefreshCw,
  SlidersHorizontal,
  Terminal,
  Trash2,
} from 'lucide-react';
import { Badge, Button, Card } from '@/components/ui/Primitives';
import { type FleetDeviceCard, type FleetRouteBadge, type StageSessionEntry } from '@/lib/tauriBridge';
import { cn } from '@/lib/utils';
import {
  formatEncoderShort,
  formatResolutionShort,
  isPhysicalLanDevice,
  type FleetGridProps,
} from './fleetCardDetails';

export function routeLabel(route: FleetRouteBadge, paired = false) {
  switch (route) {
    case 'lan_direct':
      return tr('devices.lan');
    case 'p2p_hole_punched':
      return tr('devices.p2p');
    case 'mesh_pending':
      return tr('devices.checking');
    case 'socks5':
      return tr('devices.proxy');
    case 'relay_pending_auth':
      return paired ? tr('devices.relay') : tr('devices.unpairedRelay');
    case 'self_local_host':
      return tr('devices.local');
  }
}

export function renderRouteBadge(route: FleetRouteBadge, paired = false) {
  const tone =
    route === 'lan_direct' || route === 'self_local_host'
      ? 'emerald'
      : route === 'relay_pending_auth'
        ? 'amber'
        : 'sky';
  return <Badge tone={tone} className="shrink-0">{routeLabel(route, paired)}</Badge>;
}

export function FleetEmptyState({ onRefresh }: { onRefresh?: () => void }) {
  return (
    <Card className="p-8 flex flex-col items-center justify-center gap-3 text-center">
      <Monitor className="h-6 w-6 text-vd-muted" />
      <p className="text-xs text-vd-muted">{tr('devices.empty')}</p>
      {onRefresh && (
        <Button variant="secondary" size="sm" onClick={onRefresh}>
          <RefreshCw className="h-3.5 w-3.5" />{tr('nav.refresh')}</Button>
      )}
    </Card>
  );
}

export function PairedDeviceActions({
  device,
  compact = false,
  activeSession,
  onSettings,
  onOpenSubView,
  onRemoveCustomHost,
  onBuildShortcut,
  onConnect,
  onFocusSession,
  onDisconnectSession,
  isLaunching,
}: {
  device: FleetDeviceCard;
  compact?: boolean;
  activeSession?: StageSessionEntry;
  onSettings: (device: FleetDeviceCard) => void;
  onOpenSubView: (deviceId: string, mode: 'apps' | 'transfer' | 'terminal') => void;
  onRemoveCustomHost?: (device: FleetDeviceCard) => void;
  onBuildShortcut: (device: FleetDeviceCard) => void;
  onConnect: (device: FleetDeviceCard) => void;
  onFocusSession?: (sessionId: string) => void;
  onDisconnectSession?: (sessionId: string) => void;
  isLaunching?: boolean;
}) {
  const canRemove =
    (device.device_id.startsWith('custom-') ||
      device.device_id.startsWith('paired-') ||
      device.device_id.startsWith('unpaired-')) &&
    Boolean(onRemoveCustomHost);
  const iconBtnCls =
    'inline-flex h-8 w-8 items-center justify-center rounded-[6px] border border-vd-outline bg-vd-high text-vd-fg transition-colors duration-120 hover:bg-vd-highest cursor-pointer';
  const expandBtnCls =
    'group inline-flex h-8 items-center justify-center rounded-[6px] border border-vd-outline bg-vd-high px-2 text-xs font-medium text-vd-fg transition-colors duration-120 hover:bg-vd-highest cursor-pointer';

  const connectButton = activeSession && onFocusSession && onDisconnectSession ? (
    <>
      <Button variant="secondary" size="sm" onClick={() => onFocusSession(activeSession.session_id)}>
        <Eye className="h-3.5 w-3.5" />{tr('connection.focusSession')}</Button>
      <Button variant="danger" size="sm" onClick={() => onDisconnectSession(activeSession.session_id)}>
        <Power className="h-3.5 w-3.5" />{tr('connection.disconnectSession')}</Button>
    </>
  ) : (
    <Button
      variant="primary"
      size="sm"
      aria-description={device.display_name}
      disabled={!device.connectable || device.online === false || isLaunching}
      onClick={() => onConnect(device)}
    >
      {isLaunching ? (
        <><Loader2 className="h-3.5 w-3.5 animate-spin" />{tr('connection.connecting')}</>
      ) : (
        <><Monitor className="h-3.5 w-3.5" />{tr('nav.openDesktop')}</>
      )}
    </Button>
  );
  const tools = (
    <div className="flex flex-wrap items-center gap-1.5">
      <Button
        variant="outline"
        size={compact ? 'compactIcon' : 'icon'}
        aria-label={tr('devices.settingsFor', device.display_name)}
        title={tr('stream.devicePreferences')}
        onClick={() => onSettings(device)}
      >
        <SlidersHorizontal className="h-3.5 w-3.5" />
      </Button>
      <button
        type="button"
        aria-label={tr('devices.filesFor', device.display_name)}
        title={tr('nav.files')}
        onClick={() => onOpenSubView(device.device_id, 'transfer')}
        className={compact ? iconBtnCls : expandBtnCls}
      >
        <FolderSync className="h-3.5 w-3.5 shrink-0" />
        {!compact && (
          <span className="max-w-0 overflow-hidden whitespace-nowrap opacity-0 transition-[max-width,opacity,margin] duration-120 ease-out group-hover:ml-1.5 group-hover:max-w-24 group-hover:opacity-100 group-focus-visible:ml-1.5 group-focus-visible:max-w-24 group-focus-visible:opacity-100">
            {tr('nav.files')}
          </span>
        )}
      </button>
      <button
        type="button"
        aria-label={tr('devices.terminalFor', device.display_name)}
        title={tr('nav.terminal')}
        disabled={!device.connectable || device.online === false}
        onClick={() => onOpenSubView(device.device_id, 'terminal')}
        className={cn(compact ? iconBtnCls : expandBtnCls, 'disabled:pointer-events-none disabled:opacity-45')}
      >
        <Terminal className="h-3.5 w-3.5 shrink-0" />
        {!compact && (
          <span className="max-w-0 overflow-hidden whitespace-nowrap opacity-0 transition-[max-width,opacity,margin] duration-120 ease-out group-hover:ml-1.5 group-hover:max-w-24 group-hover:opacity-100 group-focus-visible:ml-1.5 group-focus-visible:max-w-24 group-focus-visible:opacity-100">
            {tr('nav.terminal')}
          </span>
        )}
      </button>
      <button
        type="button"
        aria-label={tr('devices.appsFor', device.display_name)}
        title={tr('nav.applications')}
        onClick={() => onOpenSubView(device.device_id, 'apps')}
        className={compact ? iconBtnCls : expandBtnCls}
      >
        <LayoutGrid className="h-3.5 w-3.5 shrink-0" />
        {!compact && (
          <span className="max-w-0 overflow-hidden whitespace-nowrap opacity-0 transition-[max-width,opacity,margin] duration-120 ease-out group-hover:ml-1.5 group-hover:max-w-20 group-hover:opacity-100 group-focus-visible:ml-1.5 group-focus-visible:max-w-20 group-focus-visible:opacity-100">
            {tr('nav.applications')}
          </span>
        )}
      </button>
      {canRemove && onRemoveCustomHost && (
        <button
          type="button"
          aria-haspopup="dialog"
          aria-label={tr('devices.removeCustom', device.display_name)}
          title={tr('devices.removeSaved')}
          onClick={() => onRemoveCustomHost(device)}
          className="inline-flex h-8 w-8 items-center justify-center rounded-[6px] border border-vd-outline bg-vd-high text-vd-muted hover:bg-vd-highest hover:text-vd-error cursor-pointer"
        >
          <Trash2 className="h-3.5 w-3.5" />
        </button>
      )}
      <button
        type="button"
        aria-label={tr('devices.shortcutFor', device.display_name)}
        title={tr('devices.createShortcut')}
        onClick={() => onBuildShortcut(device)}
        className="inline-flex h-8 w-8 items-center justify-center rounded-[6px] border border-vd-outline bg-vd-high text-vd-muted hover:bg-vd-highest hover:text-vd-fg cursor-pointer"
      >
        <Link2 className="h-3.5 w-3.5" />
      </button>
      {!compact && connectButton}
    </div>
  );

  if (compact) {
    return (
      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-vd-border/70 pt-2.5">
        {tools}
        {connectButton}
      </div>
    );
  }

  return (
    <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
      <span className="text-xs text-vd-muted">
        {device.hdr10_capable ? tr('devices.hdrPaired') : tr('devices.paired')}
      </span>
      {tools}
    </div>
  );
}

export function UnpairedDeviceActions({
  device,
  compact = false,
  onRemoveCustomHost,
  onRequestPinPair,
  onRequestKeyPair,
}: {
  device: FleetDeviceCard;
  compact?: boolean;
  onRemoveCustomHost?: (device: FleetDeviceCard) => void;
  onRequestPinPair: (device: FleetDeviceCard) => void;
  onRequestKeyPair: (device: FleetDeviceCard) => void;
}) {
  const buttons = (
    <div className="flex flex-wrap items-center gap-1.5">
      {device.device_id.startsWith('unpaired-') && onRemoveCustomHost && (
        <button
          type="button"
          aria-haspopup="dialog"
          aria-label={tr('devices.removeUnpaired', device.display_name)}
          title={tr('devices.remove')}
          onClick={() => onRemoveCustomHost(device)}
          className="inline-flex h-8 w-8 items-center justify-center rounded-[6px] border border-vd-outline bg-vd-high text-vd-muted hover:bg-vd-highest hover:text-vd-error cursor-pointer"
        >
          <Trash2 className="h-3.5 w-3.5" />
        </button>
      )}
      {isPhysicalLanDevice(device) && (
        <Button variant="secondary" size="sm" onClick={() => onRequestPinPair(device)}>
          <KeyRound className="h-3.5 w-3.5" />{tr('devices.pinPairing')}</Button>
      )}
      <Button variant="amber" size="sm" onClick={() => onRequestKeyPair(device)}>
        <QrCode className="h-3.5 w-3.5" />{tr('devices.keyPairing')}</Button>
    </div>
  );

  if (compact) {
    return (
      <div className="flex flex-wrap items-center justify-end gap-1.5 border-t border-vd-border/70 pt-2.5">
        {buttons}
      </div>
    );
  }

  return (
    <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
      <span className="font-mono text-xs text-vd-tertiary">{tr('devices.unpaired')}</span>
      {buttons}
    </div>
  );
}

export function FleetCompactGrid({
  fleet,
  onOpenSubView,
  onSettings,
  onConnect,
  launches = [],
  activeSessions = [],
  onFocusSession,
  onDisconnectSession,
  onBuildShortcut,
  onRefresh,
  onRequestPinPair,
  onRequestKeyPair,
  onRemoveCustomHost,
}: FleetGridProps) {
  const remoteOnly = fleet.filter((d) => !d.is_self_host);
  if (remoteOnly.length === 0) return <FleetEmptyState onRefresh={onRefresh} />;

  return (
    <div className="grid grid-cols-1 gap-4 md:grid-cols-2 2xl:grid-cols-3 items-stretch">
      {remoteOnly.map((device) => {
        const activeSession = activeSessions.find(s => matchesDevice(device, s.host_pubkey_hex));
        const latencyLabel = device.online === false
          ? tr('access.offline')
          : device.rtt_ms > 0
            ? `${device.rtt_ms} ms`
            : device.route_badge === 'socks5' ? '' : tr('devices.pending');
        const statusLabel = device.paired
          ? device.hdr10_capable
            ? tr('devices.hdrPaired')
            : tr('devices.paired')
          : tr('devices.unpaired');

        return (
          <Card
            key={device.device_id}
            role="article"
            aria-label={device.display_name}
            className={cn(
              'h-full p-4 flex flex-col justify-between gap-3.5',
              activeSession ? 'border-vd-primary/60' : device.paired ? 'hover:border-vd-primary/50' : 'hover:border-vd-tertiary/50',
            )}
          >
            <div className="flex flex-col gap-2">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2 min-w-0 max-w-full">
                  <h3 className="truncate font-display text-sm font-semibold text-vd-fg">
                    {device.display_name}
                  </h3>
                  {activeSession && <Badge tone="emerald">{tr('connection.streaming')}</Badge>}
                  {renderRouteBadge(device.route_badge, device.paired)}
                </div>
                <span className="shrink-0 max-w-[45%] truncate font-mono text-xs text-vd-muted tabular-nums">
                  {device.endpoint}
                </span>
              </div>

              <p className="break-words rounded-[6px] border border-vd-border/70 bg-vd-high px-2.5 py-1.5 font-mono text-xs text-vd-muted tabular-nums">
                {latencyLabel && `${latencyLabel} · `}{formatEncoderShort(device.gpu_encoder)} ·{' '}
                {formatResolutionShort(device.max_resolution)} {device.max_fps}Hz · {statusLabel}
              </p>
            </div>

            {device.paired ? (
              <PairedDeviceActions
                device={device}
                compact
                onSettings={onSettings}
                onOpenSubView={onOpenSubView}
                onRemoveCustomHost={onRemoveCustomHost}
                onBuildShortcut={onBuildShortcut}
                isLaunching={launches.some(l => matchesDevice(device, l.pinnedEd25519Hex))}
                activeSession={activeSession}
                onFocusSession={onFocusSession}
                onDisconnectSession={onDisconnectSession}
                onConnect={onConnect}
              />
            ) : (
              <UnpairedDeviceActions
                device={device}
                compact
                onRemoveCustomHost={onRemoveCustomHost}
                onRequestPinPair={onRequestPinPair}
                onRequestKeyPair={onRequestKeyPair}
              />
            )}
          </Card>
        );
      })}
    </div>
  );
}
