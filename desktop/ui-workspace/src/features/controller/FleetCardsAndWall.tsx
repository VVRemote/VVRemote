import { tr } from '@/i18n';
import { Laptop, Monitor, Server } from 'lucide-react';
import { Card } from '@/components/ui/Primitives';
import { type FleetDeviceCard } from '@/lib/tauriBridge';
import { cn } from '@/lib/utils';
import {
  FleetCompactGrid,
  FleetEmptyState,
  PairedDeviceActions,
  renderRouteBadge,
  UnpairedDeviceActions,
} from '@/features/controller/FleetCompactGrid';

export { FleetCompactGrid };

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

export interface FleetGridProps {
  fleet: FleetDeviceCard[];
  onSettings: (device: FleetDeviceCard) => void;
  onOpenSubView: (deviceId: string, mode: 'apps' | 'transfer') => void;
  onConnect: (device: FleetDeviceCard) => void;
  onBuildShortcut: (device: FleetDeviceCard) => void;
  onRefresh?: () => void;
  onRequestPinPair: (device: FleetDeviceCard) => void;
  onRequestKeyPair: (device: FleetDeviceCard) => void;
  onRemoveCustomHost?: (deviceId: string) => void;
}

export function FleetCardsGrid({
  fleet,
  onOpenSubView,
  onSettings,
  onConnect,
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
      {remoteOnly.map((device) => (
        <Card
          key={device.device_id}
          role="article"
          aria-label={device.display_name}
          className={cn(
            'h-full p-4 flex flex-col justify-between gap-3.5',
            device.paired ? 'hover:border-vd-primary/50' : 'hover:border-vd-tertiary/50',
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
              {renderRouteBadge(device.route_badge, device.paired)}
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
            <PairedDeviceActions
              device={device}
              onSettings={onSettings}
              onOpenSubView={onOpenSubView}
              onRemoveCustomHost={onRemoveCustomHost}
              onBuildShortcut={onBuildShortcut}
              onConnect={onConnect}
            />
          ) : (
            <UnpairedDeviceActions
              device={device}
              onRemoveCustomHost={onRemoveCustomHost}
              onRequestPinPair={onRequestPinPair}
              onRequestKeyPair={onRequestKeyPair}
            />
          )}
        </Card>
      ))}
    </div>
  );
}
