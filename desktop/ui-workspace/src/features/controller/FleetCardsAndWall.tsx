import { tr } from '@/i18n';
import {
  Eye,
  FolderSync,
  SlidersHorizontal,
  KeyRound,
  Laptop,
  LayoutGrid,
  Link2,
  Monitor,
  Power,
  QrCode,
  RefreshCw,
  Server,
  Trash2,
} from 'lucide-react';
import { Badge, Button, Card } from '@/components/ui/Primitives';
import { type FleetDeviceCard, type FleetRouteBadge, type StageSessionEntry, hasTauriInternals } from '@/lib/tauriBridge';
import { cn } from '@/lib/utils';

export function isPhysicalLanDevice(device: FleetDeviceCard): boolean {
  if (device.route_badge !== 'lan_direct') return false;
  const host = device.endpoint.trim().replace(/^\[/, '').split(/[\]:]/)[0] ?? '';
  if (host.startsWith('10.144.') || host.startsWith('198.18.') || host.startsWith('198.19.')) {
    return false;
  }
  const m = /^(\d+)\.(\d+)\./.exec(host);
  if (m) {
    const a = Number(m[1]);
    const b = Number(m[2]);
    if (a === 100 && b >= 64 && b <= 127) return false;
    return (a === 192 && b === 168) || a === 10 || (a === 172 && b >= 16 && b <= 31);
  }
  return host.startsWith('fe80:') || host.endsWith('.local');
}

export function formatResolutionShort(res: string): string {
  if (res.startsWith('3840')) return '4K';
  if (res.startsWith('3456') || res.startsWith('3024')) return '3K';
  if (res.startsWith('2560')) return '2K';
  if (res === 'host') return tr('stream.followHost');
  if (res.startsWith('1280')) return '720p';
  if (res === 'native') return tr('devices.local');
  return '1080p';
}

export function formatEncoderShort(raw: string): string {
  if (!raw || raw === '待握手探测' || raw === 'Awaiting handshake') return tr('devices.pending');
  if (raw === '硬件编码' || raw === 'Hardware encoder') return tr('devices.hardwareEncoder');
  if (raw === '异地组网' || raw === 'Mesh') return tr('devices.mesh');
  if (raw.includes('NVENC')) return 'NVENC AV1';
  if (raw.includes('VideoToolbox')) return 'VT HEVC';
  if (raw.includes('VAAPI')) return 'VAAPI AV1';
  return raw;
}

function formatPrimaryAppTitle(host: FleetDeviceCard): string {
  const first = host.apps[0];
  if (!first) return tr('devices.livePreview');
  if (first.app_id === 1 || first.title === '完整桌面' || first.title === 'Full desktop') {
    return tr('applications.desktop');
  }
  return first.title;
}

function routeLabel(route: FleetRouteBadge, paired = false) {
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

function renderRouteBadge(route: FleetRouteBadge, paired = false) {
  const tone = route === 'lan_direct' || route === 'self_local_host' ? 'emerald'
    : route === 'relay_pending_auth' ? 'amber' : 'sky';
  return <Badge tone={tone}>{routeLabel(route, paired)}</Badge>;
}

function DeviceOsIcon({ device }: { device: FleetDeviceCard }) {
  if (device.os_family === 'macos') {
    return (
      <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-[6px] border border-vd-primary/35 bg-vd-primary/12 text-vd-primary">
        <Laptop className="h-5 w-5" />
      </div>
    );
  }
  if (device.route_badge === 'relay_pending_auth' || device.os_family === 'linux') {
    return (
      <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-[6px] border border-vd-tertiary/35 bg-vd-tertiary/12 text-vd-tertiary">
        <Server className="h-5 w-5" />
      </div>
    );
  }
  return (
    <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-[6px] border border-vd-secondary/35 bg-vd-secondary/12 text-vd-secondary">
      <Monitor className="h-5 w-5" />
    </div>
  );
}

export function FleetCardsGrid({
  fleet,
  activeSessions = [],
  onOpenSubView,
  onSettings,
  onConnect,
  onFocusSession,
  onDisconnectSession,
  onBuildShortcut,
  onRefresh,
  onRequestPinPair,
  onRequestKeyPair,
  onRemoveCustomHost,
}: {
  fleet: FleetDeviceCard[];
  activeSessions?: StageSessionEntry[];
  onSettings: (device: FleetDeviceCard) => void;
  onOpenSubView: (deviceId: string, mode: 'apps' | 'transfer') => void;
  onConnect: (device: FleetDeviceCard) => void;
  onFocusSession?: (sessionId: string) => void;
  onDisconnectSession?: (sessionId: string) => void;
  onBuildShortcut: (device: FleetDeviceCard) => void;
  onRefresh?: () => void;
  onRequestPinPair: (device: FleetDeviceCard) => void;
  onRequestKeyPair: (device: FleetDeviceCard) => void;
  onRemoveCustomHost?: (deviceId: string) => void;
}) {
  const remoteOnly = fleet.filter((d) => !d.is_self_host);
  const findActiveSession = (device: FleetDeviceCard) => activeSessions.find(
    (s) => (device.ed25519_pubkey_hex && s.host_pubkey_hex.toLowerCase() === device.ed25519_pubkey_hex.toLowerCase())
      || s.target_endpoint === device.endpoint,
  );
  if (remoteOnly.length === 0) {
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

  return (
    <div className="grid grid-cols-1 gap-4 md:grid-cols-2 2xl:grid-cols-3 items-stretch">
      {remoteOnly.map((device) => {
        const activeSession = findActiveSession(device);
        return (
        <Card
          key={device.device_id}
          role="article" aria-label={device.display_name}
          className={cn(
            'h-full p-4 flex flex-col justify-between gap-3.5',
            activeSession ? 'border-vd-primary/60' : device.paired ? 'hover:border-vd-primary/50' : 'hover:border-vd-tertiary/50',
          )}
        >
          <div className="flex flex-col gap-3">
            <div className="flex items-start justify-between gap-2">
              <div className="flex items-center gap-3 min-w-0">
                <DeviceOsIcon device={device} />
                <div className="min-w-0">
                  <h3 className="truncate font-display text-sm font-semibold text-vd-fg">
                    {device.display_name}
                  </h3>
                  <p className="truncate font-mono text-xs text-vd-muted tabular-nums">
                    {device.endpoint}
                  </p>
                </div>
              </div>
              <div className="flex items-center gap-1.5">
                {activeSession && <Badge tone="emerald">{tr('connection.streaming')}</Badge>}
                {renderRouteBadge(device.route_badge, device.paired)}
              </div>
            </div>

            <div className="grid grid-cols-3 gap-2 rounded-[6px] border border-vd-border/70 bg-vd-container p-3">
              <div>
                <span className="block text-xs text-vd-muted">{tr('devices.latency')}</span>
                <span
                  className={cn(
                    'font-mono text-xs font-medium tabular-nums',
                    device.route_badge === 'lan_direct'
                      ? 'text-vd-secondary'
                      : device.route_badge === 'p2p_hole_punched'
                        ? 'text-vd-primary'
                        : 'text-vd-tertiary',
                  )}
                >
                  {device.rtt_ms > 0 ? `${device.rtt_ms} ms` : tr('devices.pending')}
                </span>
              </div>
              <div className="min-w-0">
                <span className="block text-xs text-vd-muted">{tr('devices.hardwareEncoder')}</span>
                <span className="block truncate font-mono text-xs font-medium text-vd-fg">
                  {formatEncoderShort(device.gpu_encoder)}
                </span>
              </div>
              <div>
                <span className="block text-xs text-vd-muted">{tr('devices.maxMode')}</span>
                <span className="font-mono text-xs font-medium text-vd-fg tabular-nums">
                  {formatResolutionShort(device.max_resolution)} · {device.max_fps}Hz
                </span>
              </div>
            </div>
          </div>

          {device.paired ? (
            <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
              <span className="text-xs text-vd-muted">
                {device.hdr10_capable ? tr('devices.hdrPaired') : tr('devices.paired')}
              </span>
              <div className="flex flex-wrap items-center gap-1.5">
                <Button variant="outline" size="icon" aria-label={tr('devices.settingsFor', device.display_name)}
                  title={tr('stream.devicePreferences')} onClick={() => onSettings(device)}>
                  <SlidersHorizontal className="h-3.5 w-3.5" />
                </Button>
                <button
                  type="button"
                  aria-label={tr('devices.filesFor', device.display_name)}
                  title={tr('nav.files')}
                  onClick={() => onOpenSubView(device.device_id, 'transfer')}
                  className="group inline-flex h-8 items-center justify-center rounded-[6px] border border-vd-outline bg-vd-high px-2 text-xs font-medium text-vd-fg transition-colors duration-120 hover:bg-vd-highest cursor-pointer"
                >
                  <FolderSync className="h-3.5 w-3.5 shrink-0" />
                  <span className="max-w-0 overflow-hidden whitespace-nowrap opacity-0 transition-[max-width,opacity,margin] duration-120 ease-out group-hover:ml-1.5 group-hover:max-w-24 group-hover:opacity-100 group-focus-visible:ml-1.5 group-focus-visible:max-w-24 group-focus-visible:opacity-100">{tr('nav.files')}</span>
                </button>
                <button
                  type="button"
                  aria-label={tr('devices.appsFor', device.display_name)}
                  title={tr('nav.applications')}
                  onClick={() => onOpenSubView(device.device_id, 'apps')}
                  className="group inline-flex h-8 items-center justify-center rounded-[6px] border border-vd-outline bg-vd-high px-2 text-xs font-medium text-vd-fg transition-colors duration-120 hover:bg-vd-highest cursor-pointer"
                >
                  <LayoutGrid className="h-3.5 w-3.5 shrink-0" />
                  <span className="max-w-0 overflow-hidden whitespace-nowrap opacity-0 transition-[max-width,opacity,margin] duration-120 ease-out group-hover:ml-1.5 group-hover:max-w-20 group-hover:opacity-100 group-focus-visible:ml-1.5 group-focus-visible:max-w-20 group-focus-visible:opacity-100">{tr('nav.applications')}</span>
                </button>
                {(device.device_id.startsWith('custom-') ||
                  device.device_id.startsWith('paired-') ||
                  device.device_id.startsWith('unpaired-')) &&
                  onRemoveCustomHost && (
                    <button
                      type="button"
                      aria-label={tr('devices.removeCustom', device.display_name)}
                      title={tr('devices.removeSaved')}
                      onClick={() => onRemoveCustomHost(device.device_id)}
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
                {activeSession && onFocusSession && onDisconnectSession ? (
                  <>
                    <Button variant="secondary" size="sm" onClick={() => onFocusSession(activeSession.session_id)}>
                      <Eye className="h-3.5 w-3.5" />{tr('connection.focusSession')}</Button>
                    <Button variant="danger" size="sm" onClick={() => onDisconnectSession(activeSession.session_id)}>
                      <Power className="h-3.5 w-3.5" />{tr('connection.disconnectSession')}</Button>
                  </>
                ) : (
                  <Button variant="primary" size="sm" disabled={!device.connectable || device.online === false} onClick={() => onConnect(device)}>
                    <Monitor className="h-3.5 w-3.5" />{tr('nav.openDesktop')}</Button>
                )}
              </div>
            </div>
          ) : (
            <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
              <span className="font-mono text-xs text-vd-tertiary">{tr('devices.unpaired')}</span>
              <div className="flex items-center gap-1.5">
                {device.device_id.startsWith('unpaired-') && onRemoveCustomHost && (
                  <button
                    type="button"
                    aria-label={tr('devices.removeUnpaired', device.display_name)}
                    title={tr('devices.remove')}
                    onClick={() => onRemoveCustomHost(device.device_id)}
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
            </div>
          )}
        </Card>
        );
      })}
    </div>
  );
}

export function FleetScreenWallGrid({
  hosts,
  onOpenApps,
  onConnect,
}: {
  hosts: FleetDeviceCard[];
  onOpenApps: (deviceId: string) => void;
  onConnect: (host: FleetDeviceCard) => void;
}) {
  if (hosts.length === 0) {
    return (
      <Card className="p-8 text-center text-xs text-vd-muted">{tr('devices.noneOnline')}</Card>
    );
  }
  const wallTag = hasTauriInternals() ? tr('devices.online') : tr('devices.previewRate');
  return (
    <div className="grid grid-cols-1 gap-4 md:grid-cols-2 2xl:grid-cols-3 items-stretch">
      {hosts.map((host) => {
        const isLan = host.route_badge === 'lan_direct';
        const isRelay = host.route_badge === 'relay_pending_auth';
        const dotColor = isLan ? 'bg-vd-secondary' : isRelay ? 'bg-vd-tertiary' : 'bg-vd-primary';
        const textColor = isLan ? 'text-vd-secondary' : isRelay ? 'text-vd-tertiary' : 'text-vd-primary';
        return (
          <Card key={host.device_id} role="article" aria-label={host.display_name}
            className="p-3.5 flex flex-col justify-between gap-3">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2 min-w-0">
                <span role="img" aria-label={routeLabel(host.route_badge, host.paired)}
                  className={cn('h-2 w-2 shrink-0 rounded-full', dotColor)} />
                <h3 className="truncate font-display text-sm font-semibold text-vd-fg">
                  {host.display_name}
                </h3>
              </div>
              <span className={cn('font-mono text-xs tabular-nums', textColor)}>
                {host.route_badge === 'socks5' ? 'SOCKS5' : `${host.rtt_ms} ms`} · {formatResolutionShort(host.max_resolution)} {host.max_fps}Hz
              </span>
            </div>
            <div className="aspect-video w-full rounded-[6px] border border-vd-border bg-vd-lowest p-3.5 flex flex-col justify-between">
              <span className="font-mono text-xs text-vd-muted">
                {formatPrimaryAppTitle(host)}
              </span>
              <div
                className={cn(
                  'flex items-center justify-between font-mono text-xs tabular-nums',
                  textColor,
                )}
              >
                <span>{formatEncoderShort(host.gpu_encoder)}</span>
                <span>{wallTag}</span>
              </div>
            </div>
            <div className="flex items-center justify-end gap-2">
              <Button variant="outline" size="xs" aria-description={host.display_name}
                onClick={() => onOpenApps(host.device_id)}>{tr('nav.applications')}</Button>
              <Button variant="primary" size="sm" aria-description={host.display_name} onClick={() => onConnect(host)}>
                <Monitor className="h-3.5 w-3.5" />{tr('devices.takeControl')}</Button>
            </div>
          </Card>
        );
      })}
    </div>
  );
}
