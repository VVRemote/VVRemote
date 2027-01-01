import { tr } from '@/i18n';
import type { StageLaunchTarget } from '@/store/workbenchTypes';
import type { FleetDeviceCard, StageSessionEntry } from '@/lib/tauriBridge';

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

export interface FleetGridProps {
  fleet: FleetDeviceCard[];
  activeSessions?: StageSessionEntry[];
  launches?: StageLaunchTarget[];
  onSettings: (device: FleetDeviceCard) => void;
  onOpenSubView: (deviceId: string, mode: 'apps' | 'transfer' | 'terminal') => void;
  onConnect: (device: FleetDeviceCard) => void;
  onFocusSession?: (sessionId: string) => void;
  onDisconnectSession?: (sessionId: string) => void;
  onBuildShortcut: (device: FleetDeviceCard) => void;
  onRefresh?: () => void;
  onRequestPinPair: (device: FleetDeviceCard) => void;
  onRequestKeyPair: (device: FleetDeviceCard) => void;
  onRemoveCustomHost?: (device: FleetDeviceCard) => void;
}
