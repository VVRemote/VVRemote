import { describe, expect, it } from 'vitest';
import {
  invokeDesktopCommand,
  type DesktopCommandArgs,
  type EasyTierUriValidationReport,
  type WakeOnLanDispatchResult,
} from '@/lib/tauriBridge';
import { invokeMockDesktopCommand } from '@/lib/tauriMockHandlers';

describe('DesktopCommandArgs camelCase IPC contract', () => {
  it('routes canonical camelCase payloads through invokeDesktopCommand and mock handlers', async () => {
    const uris = await invokeDesktopCommand<EasyTierUriValidationReport>('validate_easytier_uris', {
      rawUris: 'udp://203.0.113.10:11010',
    });
    expect(uris.valid_uris).toEqual(['udp://203.0.113.10:11010']);

    const shortcut = await invokeDesktopCommand<string>('generate_direct_shortcut', {
      targetEndpoint: '192.0.2.10:47999',
      pinnedServerEd25519Hex: 'a'.repeat(64),
      appId: 42,
    });
    expect(shortcut).toContain('--connect 192.0.2.10:47999');
    expect(shortcut).toContain(`--pin ${'a'.repeat(64)}`);
    expect(shortcut).toContain('--app 42');

    const wol = await invokeDesktopCommand<WakeOnLanDispatchResult>('send_wake_on_lan', {
      macAddress: 'aa-bb-cc-dd-ee-ff',
    });
    expect(wol.ok).toBe(true);
    expect(wol.normalized_mac).toBe('AA:BB:CC:DD:EE:FF');

    const dir = await invokeDesktopCommand<{ ok: boolean; cancelled: boolean; path: string }>(
      'pick_transfer_directory',
      { currentDir: '/tmp/vv-downloads' },
    );
    expect(dir.path).toBe('/tmp/vv-downloads');
  });

  it('ignores snake_case-only arguments in mock handlers once dual-case fallbacks are removed', () => {
    const uris = invokeMockDesktopCommand<EasyTierUriValidationReport>('validate_easytier_uris', {
      raw_uris: 'udp://203.0.113.10:11010',
    });
    expect(uris.valid_uris).toEqual([]);

    const wol = invokeMockDesktopCommand<WakeOnLanDispatchResult>('send_wake_on_lan', {
      mac_address: 'aa:bb:cc:dd:ee:ff',
    });
    expect(wol.ok).toBe(false);
  });

  it('rejects redundant snake_case keys and invalid commands at compile time', () => {
    const typeChecksOnly = async () => {
      // @ts-expect-error redundant snake_case key must be rejected
      await invokeDesktopCommand('validate_easytier_uris', { rawUris: '', raw_uris: '' });
      // @ts-expect-error snake_case-only key must be rejected
      await invokeDesktopCommand('remove_remote_host', { device_id: 'dev-1' });
      // @ts-expect-error redundant snake_case key on optional-arg command must be rejected
      await invokeDesktopCommand('get_host_runtime_poll', { includeDiagnostics: true, include_diagnostics: true });
      // @ts-expect-error redundant snake_case key on multi-arg command must be rejected
      await invokeDesktopCommand('host_rename_client', { ed25519PubkeyHex: 'a'.repeat(64), ed25519_pubkey_hex: 'a'.repeat(64), deviceName: 'PC' });
      // @ts-expect-error missing required argument must be rejected
      await invokeDesktopCommand('refresh_device_apps');
      const job = { deviceId: 'dev-1', transferId: 'test' };
      await invokeDesktopCommand('download_remote_file', { ...job, path: 'example', directory: false });
      await invokeDesktopCommand('cancel_remote_file_transfer', job);
      // @ts-expect-error a download and its cancellation must refer to the same job
      await invokeDesktopCommand('download_remote_file', { deviceId: 'dev-1', path: 'example', directory: false });
      // @ts-expect-error cancellation needs both device and transfer IDs
      await invokeDesktopCommand('cancel_remote_file_transfer', { deviceId: 'dev-1' });
      // @ts-expect-error unknown command name must be rejected
      await invokeDesktopCommand('nonexistent_desktop_command');
    };
    const sampleArgs: DesktopCommandArgs['probe_mesh_nodes'] = { deviceId: null };
    expect(sampleArgs.deviceId).toBeNull();
    expect(typeof typeChecksOnly).toBe('function');
  });
});
