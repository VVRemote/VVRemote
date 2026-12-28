import { tr } from '@/i18n';
import { Laptop, Monitor, Server } from 'lucide-react';
import { Badge, Card } from '@/components/ui/Primitives';
import { type FleetDeviceCard } from '@/lib/tauriBridge';
import { cn } from '@/lib/utils';
import {
  FleetCompactGrid,
  FleetEmptyState,
  PairedDeviceActions,
  renderRouteBadge,
  UnpairedDeviceActions,
} from '@/features/controller/FleetCompactGrid';
import { formatResolutionShort, formatEncoderShort, type FleetGridProps } from './fleetCardDetails';

export { formatResolutionShort, formatEncoderShort, isPhysicalLanDevice, type FleetGridProps } from './fleetCardDetails';
export { FleetCompactGrid };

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
  isLaunching,
  launchingDeviceId,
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
}: FleetGridProps) {
  const remoteOnly = fleet.filter((d) => !d.is_self_host);
  const findActiveSession = (device: FleetDeviceCard) => activeSessions.find(
    (s) => (device.ed25519_pubkey_hex && s.host_pubkey_hex.toLowerCase() === device.ed25519_pubkey_hex.toLowerCase())
      || s.target_endpoint === device.endpoint,
  );
  if (remoteOnly.length === 0) return <FleetEmptyState onRefresh={onRefresh} />;

  return (
    <div className="grid grid-cols-1 gap-4 md:grid-cols-2 2xl:grid-cols-3 items-stretch">
      {remoteOnly.map((device) => {
        const activeSession = findActiveSession(device);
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
                    {device.online === false ? tr('access.offline') : device.rtt_ms > 0 ? `${device.rtt_ms} ms` : tr('devices.pending')}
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
                activeSession={activeSession}
                isLaunching={isLaunching}
                launchingDeviceId={launchingDeviceId}
                onSettings={onSettings}
                onOpenSubView={onOpenSubView}
                onRemoveCustomHost={onRemoveCustomHost}
                onBuildShortcut={onBuildShortcut}
                onConnect={onConnect}
                onFocusSession={onFocusSession}
                onDisconnectSession={onDisconnectSession}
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
        );
      })}
    </div>
  );
}
