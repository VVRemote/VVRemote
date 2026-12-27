import { version as appVersion } from '../../package.json';
import { tr } from '@/i18n';
import {
  EASYTIER_LISTENER_PORT_MAX,
  VDD_GRACE_MAX_SEC,
  VSP_CONNECT_ERR_SECURITY_PIN_REJECTED,
  VSP_CONNECT_ERR_SELF_LOOPBACK,
  VSP_PERM_ALL_DEFAULT,
  VSP_PORT_MIN,
  VSP_QUIC_PORT_MAX,
} from '@/generated/vspConstants';
import type {
  FleetDeviceCard, HostAppEntry, MeshNodeProbeMetric, StageLaunchRequest, WorkbenchBootstrapPayload,
} from '@/lib/tauriBridge';
import { validateEasyTierUrisLocal } from '@/lib/tauriBridge';
import { initialMockBootstrap, LOCAL_MOCK_HOST_FP } from '@/lib/tauriMockFixture';
import { defaultNetworkPreferences, type NetworkPreferences, type NetworkSnapshot } from '@/lib/networkPreferences';

let previewNetwork: NetworkSnapshot = {
  preferences: defaultNetworkPreferences,
  adapters: [
    { name: 'Wi-Fi', index: 1, virtual_adapter: false },
    { name: 'EasyTier', index: 2, virtual_adapter: true },
  ],
  can_disable_web_proxy: true,
  web_restart: false,
};

const mockMemory: WorkbenchBootstrapPayload & { remote_clipboard?: string } =
  structuredClone(initialMockBootstrap);

function deriveNodeProbeMetric(card: FleetDeviceCard): MeshNodeProbeMetric {
  const isLan = card.route_badge === 'lan_direct' || card.route_badge === 'self_local_host';
  const isP2p = card.route_badge === 'p2p_hole_punched';
  const jitter = isLan
    ? 0.2
    : isP2p
      ? Math.round(Math.min(3.2, Math.max(0.4, card.rtt_ms * 0.08)) * 10) / 10
      : Math.round(Math.min(6.5, Math.max(1.5, card.rtt_ms * 0.11)) * 10) / 10;
  return {
    device_id: card.device_id,
    display_name: card.display_name,
    endpoint: card.endpoint,
    rtt_ms: card.rtt_ms,
    jitter_ms: jitter,
    loss_pct: isLan || isP2p ? 0.0 : 0.1,
  };
}

export function invokeMockDesktopCommand<T>(
  cmd: string,
  args: Record<string, unknown> = {},
): T {
  switch (cmd) {
    case 'list_remote_files':
      return (args.path ? { ok: true, path: args.path, parent: '', entries: [] } :
        { ok: true, quick_dirs: [tr('demo.desktopFolder'), tr('demo.downloads'), tr('demo.documents')].map(label => ({ label, path: '/' + label })) }) as T;
    case 'get_controller_network':
      return structuredClone(previewNetwork) as T;
    case 'save_controller_network': {
      const preferences = structuredClone(args.preferences) as NetworkPreferences;
      previewNetwork = { ...previewNetwork, preferences, web_restart: preferences.web.mode !== 'system' };
      return structuredClone(previewNetwork) as T;
    }
    case 'test_controller_network':
      return tr('demo.preview') as T;
    case 'ensure_local_host_daemon':
      mockMemory.host_status.ipc_connected = true;
      return { online: true, host_status: structuredClone(mockMemory.host_status) } as T;
    case 'save_controller_settings': {
      const dir = (args.settings as Record<string, unknown> | undefined)?.downloadDir;
      if (typeof dir === 'string') mockMemory.default_download_dir = dir.trim();
      return undefined as T;
    }
    case 'get_workbench_bootstrap':
      return structuredClone(mockMemory) as T;
    case 'register_remote_host': {
      const ep = String(args.endpoint ?? '').trim();
      const fp = String(args.ed25519PubkeyHex ?? args.ed25519_pubkey_hex ?? '')
        .trim()
        .toLowerCase();
      const rawName = String(args.displayName ?? args.display_name ?? '').trim();
      if (!ep) throw new Error(tr('errors.address'));
      const hasPin = /^[0-9a-f]{64}$/.test(fp);
      if (fp && !hasPin) {
        throw new Error(tr('errors.invalidKey'));
      }
      const isSelf = hasPin && fp === LOCAL_MOCK_HOST_FP.toLowerCase();
      const card: FleetDeviceCard = {
        device_id: hasPin ? `custom-${fp.slice(0, 12)}` : `unpaired-${ep.replace(/[:.[\]]/g, '-')}`,
        display_name: rawName || ep,
        os_family: 'unknown',
        endpoint: ep,
        ed25519_pubkey_hex: fp,
        route_badge: isSelf ? 'self_local_host' : hasPin ? 'p2p_hole_punched' : 'relay_pending_auth',
        rtt_ms: isSelf ? 1 : 8,
        gpu_encoder: tr('devices.hardwareEncoder'),
        max_resolution: '3840x2160',
        max_fps: 240,
        hdr10_capable: true,
        paired: hasPin,
        is_self_host: isSelf,
        connectable: hasPin && !isSelf,
        apps: [
          {
            app_id: 1,
            title: tr('applications.desktop'),
            category: 'desktop',
            supports_hdr10: true,
          },
        ],
      };
      const idx = mockMemory.fleet.findIndex(
        (c) => c.ed25519_pubkey_hex.toLowerCase() === fp || c.device_id === card.device_id,
      );
      if (idx >= 0) mockMemory.fleet[idx] = card;
      else mockMemory.fleet.unshift(card);
      return structuredClone(card) as T;
    }
    case 'remove_remote_host': {
      const id = String(args.deviceId ?? args.device_id ?? '');
      mockMemory.fleet = mockMemory.fleet.filter((c) => c.device_id !== id);
      return { removed: true } as T;
    }
    case 'save_device_wol_mac': {
      const id = String(args.deviceId ?? args.device_id ?? '');
      const mac = String(args.macAddress ?? args.mac_address ?? '').trim();
      mockMemory.wol_macs = { ...(mockMemory.wol_macs ?? {}), [id]: mac };
      return { ok: true, device_id: id, mac_address: mac } as T;
    }
    case 'send_wake_on_lan': {
      const raw = String(args.macAddress ?? args.mac_address ?? '').trim();
      const ok = /^([0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}$/.test(raw);
      const norm = ok ? raw.replace(/-/g, ':').toUpperCase() : '';
      return {
        ok,
        normalized_mac: norm,
        bytes_sent: ok ? 102 : 0,
        broadcast_target: '255.255.255.255:9',
        message: ok
          ? tr('errors.wake', norm)
          : tr('errors.invalidMac', raw),
      } as T;
    }
    case 'host_set_enabled': {
      const en = Boolean(args.enabled);
      mockMemory.host_status.host_enabled = en;
      mockMemory.host_status.quic_running = en;
      mockMemory.host_config.vsp_quic_enabled = en;
      return structuredClone(mockMemory.host_status) as T;
    }
    case 'host_save_config': {
      const patch = (args.patch ?? {}) as Record<string, unknown>;
      Object.assign(mockMemory.host_config, patch);
      if (typeof mockMemory.host_config.vsp_quic_port === 'number') {
        mockMemory.host_config.vsp_quic_port = Math.min(
          VSP_QUIC_PORT_MAX,
          Math.max(VSP_PORT_MIN, Math.trunc(mockMemory.host_config.vsp_quic_port)),
        );
      }
      if (typeof mockMemory.host_config.easytier_listener_port === 'number') {
        mockMemory.host_config.easytier_listener_port = Math.min(
          EASYTIER_LISTENER_PORT_MAX,
          Math.max(VSP_PORT_MIN, Math.trunc(mockMemory.host_config.easytier_listener_port)),
        );
      }
      if (typeof mockMemory.host_config.vsp_vdd_disconnect_grace_sec === 'number') {
        mockMemory.host_config.vsp_vdd_disconnect_grace_sec = Math.min(
          VDD_GRACE_MAX_SEC,
          Math.max(0, Math.trunc(mockMemory.host_config.vsp_vdd_disconnect_grace_sec)),
        );
      }
      return structuredClone(mockMemory.host_config) as T;
    }
    case 'host_arm_pairing':
      return {
        invitation_id: String(Date.now()),
        short_pin: '628491',
        enrollment_uri: `vsp://pair?host=192.168.1.50:47999&fp=${LOCAL_MOCK_HOST_FP}&token=9f8e7d6c5b4a39281706f5e4d3c2b1a0`,
        host_ed25519_pubkey_hex: LOCAL_MOCK_HOST_FP,
        ttl_seconds: 300,
      } as T;
    case 'host_submit_controller_pin': {
      const ok = /^[0-9]{6}$/.test(String(args.pin ?? ''));
      return { ok, attempt_id: ok ? 'demo' : undefined, error: ok ? undefined : tr('errors.pin') } as T;
    }
    case 'host_rename_client': {
      const target = mockMemory.paired_clients.find(c => c.ed25519_pubkey_hex === args.ed25519PubkeyHex);
      if (!target) return { ok: false } as T;
      target.display_name = String(args.deviceName);
      return { ok: true } as T;
    }
    case 'host_update_client_permissions': {
      const fp = String(args.ed25519PubkeyHex ?? args.ed25519_pubkey_hex ?? '');
      const mask = Number(args.permissionsMask ?? args.permissions_mask ?? VSP_PERM_ALL_DEFAULT) & VSP_PERM_ALL_DEFAULT;
      const target = mockMemory.paired_clients.find((c) => c.ed25519_pubkey_hex === fp);
      if (target) target.permissions_mask = mask;
      return { updated: true, permissions_mask: mask } as T;
    }
    case 'host_revoke_client': {
      const fp = String(args.ed25519PubkeyHex ?? args.ed25519_pubkey_hex ?? '');
      mockMemory.paired_clients = mockMemory.paired_clients.filter(
        (c) => c.ed25519_pubkey_hex !== fp,
      );
      return { revoked: true, ed25519_pubkey_hex: fp } as T;
    }
    case 'host_kick_active_session':
      mockMemory.host_status.client_connected = false;
      mockMemory.host_status.input_paused = false;
      return { kicked: true } as T;
    case 'host_set_pause_input':
      mockMemory.host_status.input_paused = Boolean(args.paused);
      return { paused: mockMemory.host_status.input_paused } as T;
    case 'host_set_privacy_curtain':
      mockMemory.host_status.privacy_curtain_active = Boolean(args.enabled);
      mockMemory.host_config.vsp_privacy_curtain_enabled = Boolean(args.enabled);
      return { enabled: mockMemory.host_status.privacy_curtain_active } as T;
    case 'host_save_app': {
      const entry = (args.appEntry ?? args.app_entry) as HostAppEntry;
      const idx = mockMemory.host_apps.findIndex((a) => a.id === entry.id);
      if (idx >= 0) mockMemory.host_apps[idx] = entry;
      else mockMemory.host_apps.push({ ...entry, id: entry.id || `app-${Date.now()}` });
      return structuredClone(entry) as T;
    }
    case 'host_delete_app':
      mockMemory.host_apps = mockMemory.host_apps.filter((a) => a.id !== String(args.id ?? ''));
      return { deleted: true } as T;
    case 'host_recover_virtual_display':
      mockMemory.host_status.vdd_phase = 1;
      return { ok: true, mode: String(args.mode ?? 'golden_snapshot') } as T;
    case 'host_capture_preview':
      return {
        ok: true,
        width: 320,
        height: 180,
        backend: 'mock_preview',
        data_uri: '',
      } as T;
    case 'validate_easytier_uris':
      return validateEasyTierUrisLocal(String(args.rawUris ?? args.raw_uris ?? '')) as T;
    case 'generate_direct_shortcut':
      return `"vv-remote" --connect ${String(args.targetEndpoint ?? args.target_endpoint)} --pin ${String(args.pinnedServerEd25519Hex ?? args.pinned_server_ed25519_hex)} --app ${Number(args.appId ?? args.app_id ?? 1)}` as T;
    case 'launch_controller_stage': {
      const req = args.request as StageLaunchRequest;
      if (req.pinned_server_ed25519_hex.toLowerCase() === LOCAL_MOCK_HOST_FP.toLowerCase()) {
        mockMemory.stage_status = {
          phase: 'self_loopback_blocked',
          active_worker_pid: null,
          last_exit_code: VSP_CONNECT_ERR_SELF_LOOPBACK,
          security_alert_banner: tr('errors.loopback'),
          webview_destroyed_for_zero_ram: false,
        };
      } else if (req.pinned_server_ed25519_hex.length !== 64) {
        mockMemory.stage_status = {
          phase: 'security_pin_rejected',
          active_worker_pid: null,
          last_exit_code: VSP_CONNECT_ERR_SECURITY_PIN_REJECTED,
          security_alert_banner: tr('errors.pairingRequired'),
          webview_destroyed_for_zero_ram: false,
        };
      } else {
        mockMemory.stage_status = {
          phase: 'exited_cleanly',
          active_worker_pid: null,
          last_exit_code: 0,
          security_alert_banner: null,
          webview_destroyed_for_zero_ram: true,
        };
      }
      return structuredClone(mockMemory.stage_status) as T;
    }
    case 'pair_remote_host': {
      const ep = String(args.endpoint ?? '').trim();
      const pin = String(args.pinCode ?? args.pin_code ?? '').trim();
      const isUri = pin.startsWith('vsp://pair') || ep.startsWith('vsp://pair');
      const validPin = isUri || /^\d{6}$/.test(pin);
      const target = mockMemory.fleet.find(
        (f) => f.endpoint === ep || f.device_id === (args.deviceId ?? args.device_id),
      );
      if (validPin && target) {
        target.paired = true;
        target.connectable = !target.is_self_host;
        if (target.route_badge === 'relay_pending_auth') {
          target.route_badge = 'p2p_hole_punched';
        }
      }
      return {
        ok: validPin,
        endpoint: ep,
        message: validPin
          ? tr('errors.paired', ep)
          : tr('errors.invalidPin'),
      } as T;
    }
    case 'push_remote_clipboard': {
      const text = String(args.text ?? '');
      mockMemory.remote_clipboard = text;
      return { ok: true, text } as T;
    }
    case 'pull_remote_clipboard': {
      const ep = String(args.endpoint ?? 'remote');
      const text = mockMemory.remote_clipboard ?? `vsp1://${ep}/clipboard/synced-snippet`;
      return { ok: true, text } as T;
    }
    case 'register_remote_custom_app': {
      const appId = Number(args.appId ?? args.app_id ?? 101);
      const target = mockMemory.fleet.find(f => f.device_id === String(args.deviceId ?? args.device_id ?? '') || f.endpoint === String(args.endpoint ?? ''));
      const cmdText = String(args.cmd ?? '').trim();
      if (target && !target.apps.some(a => a.app_id === appId)) {
        target.apps.push({ app_id: appId, title: String(args.title ?? ''), category: 'custom', supports_hdr10: false, ...(cmdText ? { cmd: cmdText } : {}) });
      }
      return { ok: true, app_id: appId } as T;
    }
    case 'send_remote_utf8_text': {
      const text = String(args.text ?? '');
      return {
        ok: text.trim().length > 0,
        bytes_committed: new TextEncoder().encode(text).length,
      } as T;
    }
    case 'queue_remote_file_transfer': {
      const fileName = String(args.fileName ?? args.file_name ?? 'transfer.bin');
      const targetDir = String(args.targetDir ?? args.target_dir ?? '');
      return {
        ok: true,
        transfer_id: `tx-${Date.now()}`,
        file_name: fileName,
        target_dir: targetDir,
        throughput_mb_s: 96.4,
      } as T;
    }
    case 'pick_transfer_files':
      return [] as T;
    case 'pick_transfer_folder':
      return null as T;
    case 'host_push_files_to_controller':
      return { ok: true, offer_id: 1 } as T;
    case 'probe_mesh_nodes': {
      const targetId = String(args.deviceId ?? args.device_id ?? '').trim();
      const nodes = mockMemory.fleet
        .filter((c) => !c.is_self_host && (!targetId || c.device_id === targetId))
        .map(deriveNodeProbeMetric);
      return {
        ok: true,
        probed_count: nodes.length,
        nodes,
      } as T;
    }
    case 'pick_transfer_directory': {
      const current = String(args.currentDir ?? args.current_dir ?? '').trim();
      const path = current || 'C:\\Users\\Studio\\Downloads\\VVRemote';
      return { ok: true, cancelled: false, path } as T;
    }
    case 'dismiss_stage_security_banner':
      mockMemory.stage_status.security_alert_banner = null;
      mockMemory.stage_status.phase = 'idle';
      return structuredClone(mockMemory.stage_status) as T;
    case 'hide_workbench_to_zero_ram_tray':
      mockMemory.stage_status.webview_destroyed_for_zero_ram = true;
      return { ok: true } as T;
    case 'get_autostart_status': {
      const en = Boolean(mockMemory.host_config.vsp_autostart_enabled ?? true);
      return { enabled: en, service_registered: en, user_logon_registered: en } as T;
    }
    case 'set_autostart_enabled': {
      const en = Boolean(args.enabled);
      mockMemory.host_config.vsp_autostart_enabled = en;
      return { enabled: en, service_registered: en, user_logon_registered: en } as T;
    }
    case 'get_host_audio_driver_status':
      return structuredClone(mockMemory.host_audio_driver ?? { supported_os: true, physical_render_count: 1, virtual_sink_installed: false, virtual_sink_name: '' }) as T;
    case 'install_host_virtual_audio_driver': {
      if (!args.confirmed) throw new Error(tr('errors.consent'));
      const next = { supported_os: true, physical_render_count: mockMemory.host_audio_driver?.physical_render_count ?? 1, virtual_sink_installed: true, virtual_sink_name: 'Steam Streaming Speakers' };
      mockMemory.host_audio_driver = next;
      return { ok: true, status: structuredClone(next), message: tr('errors.audioInstalled') } as T;
    }
    default:
      if (cmd === 'check_app_update') return { current_build: 0, latest_build: 0, preview: false, current_version: appVersion, latest_version: appVersion, has_update: false, release_notes: '', published_at: '', release_url: 'https://github.com/VVRemote/VVRemote/releases/latest', asset_name: '', asset_url: '', asset_size_bytes: 0, sha256_url: '', expected_sha256: '', can_in_app_install: false } as T;
      if (cmd === 'download_and_install_app_update') return { ok: true, verified_sha256: '0'.repeat(64), installer_path: '', message: '' } as T;
      if (cmd === 'start_app_update_download' || cmd === 'get_app_update_download_status' || cmd === 'cancel_app_update_download') return { active: false, phase: 'idle', version: appVersion, build: 0, asset_name: '', downloaded_bytes: 0, total_bytes: 0, percent: 0, message: '', is_error: false } as T;
      if (cmd === 'open_release_download_page' || cmd === 'sync_updater_preferences') return true as T;
      throw new Error(`Unregistered desktop command in mock bridge: ${cmd}`);
  }
}
