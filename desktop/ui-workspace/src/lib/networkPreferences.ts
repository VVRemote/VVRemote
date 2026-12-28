import { tr } from '@/i18n';
export type EasyTierTransportPolicy = 'auto' | 'strict_p2p' | 'force_relay';
export type EasyTierRelayTransportMode = 'auto' | 'tcp_ws_only';

export function isTcpOrWsPeerUri(uri: string): boolean {
  return /^(?:tcp|ws|wss):\/\//i.test(uri.trim());
}

export type StreamRoute =
  | { mode: 'system' }
  | { mode: 'direct'; interface_index: number }
  | { mode: 'socks5'; server: string; bypass_private: boolean };

export type WebRoute =
  | { mode: 'system' | 'direct' }
  | { mode: 'http' | 'socks5'; server: string };

export interface NetworkPreferences {
  stream: StreamRoute;
  web: WebRoute;
  background_checks: boolean;
  allow_overlay_adapters?: boolean;
}

export interface NetworkSnapshot {
  preferences: NetworkPreferences;
  adapters: { name: string; index: number; virtual_adapter: boolean; overlay_adapter?: boolean }[];
  web_restart: boolean;
  can_disable_web_proxy: boolean;
}

export const defaultNetworkPreferences: NetworkPreferences = {
  stream: { mode: 'system' },
  web: { mode: 'system' },
  background_checks: false,
  allow_overlay_adapters: false,
};

export const proxyExample = '127.0.0.1:7890';

export function normalizeProxyAddress(raw: string): string {
  const match = /^(\[[0-9a-f:]+\]|\d{1,3}(?:\.\d{1,3}){3}):(\d{1,5})$/i.exec(raw.trim());
  if (match && Number(match[2]) > 0 && Number(match[2]) <= 65535) {
    try {
      const host = new URL(`http://${match[1]}/`).hostname;
      if (
        (match[1].startsWith('[') || host === match[1]) &&
        !['[::]', '0.0.0.0', '255.255.255.255'].includes(host)
      ) return `${host}:${Number(match[2])}`;
    } catch {
      // Invalid IPv4 octets or malformed IPv6.
    }
  }
  throw new Error(tr('routing.invalidProxy'));
}

export function streamLabel(snapshot: NetworkSnapshot) {
  const route = snapshot.preferences.stream;
  if (route.mode === 'socks5') return tr('routing.socks');
  if (route.mode === 'direct') {
    const allowOverlay = Boolean(snapshot.preferences.allow_overlay_adapters);
    const device = snapshot.adapters.find(
      (adapter) =>
        adapter.index === route.interface_index &&
        (!adapter.virtual_adapter || (allowOverlay && Boolean(adapter.overlay_adapter))),
    );
    return device ? tr('routing.direct', device.name) : tr('network.unavailable');
  }
  return tr('network.systemRoute');
}

export const webLabels: Record<WebRoute['mode'], string> = {
  get system() { return tr('routing.system'); },
  get direct() { return tr('routing.none'); },
  get http() { return tr('routing.http'); },
  get socks5() { return tr('devices.proxy'); },
};
