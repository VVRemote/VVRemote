import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ErrorBanner } from '@/components/ui/ErrorBanner';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import { HostClientsAndAppsPanel } from '@/features/host/HostClientsAndAppsPanel';
import { HostVirtualAudioDriverCard } from '@/features/host/HostVirtualAudioDriverCard';
import { ControllerNetworkCard } from '@/features/network/ControllerNetworkCard';
import { MeshServers } from '@/features/network/MeshServers';
import { syncLanguageFromBackend, tr } from '@/i18n';
import { formatUiErrorPayload, fromCommandError, toDisplayError } from '@/lib/uiErrors';
import { type PairRemoteHostResult, invokeDesktopCommand } from '@/lib/tauriBridge';
import { DeviceTransferView } from '@/features/controller/ScreenWallAndToolsView';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const initial = useWorkbenchStore.getState();

describe('Typed UI errors and copy cleanup', () => {
  beforeEach(async () => {
    await syncLanguageFromBackend('en');
  });

  afterEach(async () => {
    cleanup();
    useWorkbenchStore.setState(initial);
    await syncLanguageFromBackend('zh-CN');
  });

  it('formats structured UiErrorPayload into plain copy and hides raw diagnostics in ErrorBanner details', () => {
    const formatted = formatUiErrorPayload({
      code: 'pair.rejected',
      params: [],
      technical_detail: 'PAKE_M2 HMAC mismatch (0x403)',
    });
    expect(formatted.message).toContain('Pairing was declined.');
    expect(formatted.message).not.toContain('HMAC');
    expect(formatted.technicalDetail).toBe('PAKE_M2 HMAC mismatch (0x403)');

    const fallback = toDisplayError(new Error('sqlite IO error: disk full'), 'settings.saveFailed');
    expect(fallback.message).not.toContain('disk full');
    expect(fallback.technicalDetail).toContain('disk full');

    render(<ErrorBanner error={formatted} />);
    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent('Pairing was declined.');
    const details = alert.querySelector('details');
    expect(details).not.toBeNull();
    expect(details?.open).toBe(false);
    expect(alert).toHaveTextContent('Technical details');
    expect(details).toHaveTextContent('PAKE_M2 HMAC mismatch (0x403)');
  });

  it('keeps invitation data out of the message, details and legacy fallback', () => {
    const invitation = 'vsp://pair?token=example&secret=example';
    const structured = fromCommandError({
      message: invitation,
      error: { code: 'pair.invalidAddress', params: [invitation], technical_detail: invitation },
    }, 'pair.connectFailed');
    expect(structured.message).toBe(tr('errors.pairInvalidAddress'));
    expect(structured.technicalDetail).toBeUndefined();
    expect(fromCommandError({ message: invitation }, 'pair.connectFailed').message).toBe(tr('errors.pairConnectFailed'));
    expect(toDisplayError(new Error(invitation), 'pair.connectFailed').technicalDetail).toBeUndefined();
  });

  it('does not echo the submitted invitation after a successful preview pairing', async () => {
    const invitation = 'vsp://pair?token=example';
    const result = await invokeDesktopCommand<PairRemoteHostResult>('pair_remote_host', {
      deviceId: '', endpoint: invitation, pinCode: invitation,
    });
    expect(result.ok).toBe(true);
    expect(result.message).toBe(tr('pair.paired'));
    expect(JSON.stringify(result)).not.toContain(invitation);
  });

  it('shows the actual remote typing failure without announcing the submitted text', async () => {
    useWorkbenchStore.setState({
      fleet: [initialMockBootstrap.fleet[0]],
      sendRemoteUtf8Text: async () => ({
        ok: false, bytes_committed: 0, error: { code: 'ime.untrusted' },
      }),
    });
    render(<DeviceTransferView />);
    fireEvent.click(screen.getByRole('button', { name: tr('transfer.typeRemote') }));
    const input = screen.getByRole('textbox', { name: tr('transfer.typeRemote') });
    fireEvent.change(input, { target: { value: 'Private text' } });
    fireEvent.click(screen.getByRole('button', { name: tr('transfer.confirmSend') }));
    expect(await screen.findByRole('alert')).toHaveTextContent(tr('errors.imeUntrusted'));
    expect(document.body).not.toHaveTextContent('Private text');
  });

  it('uses a complete localized sentence even if the endpoint is not known', async () => {
    for (const language of ['en', 'zh-CN'] as const) {
      await syncLanguageFromBackend(language);
      for (const code of ['ime.timeout', 'transfer.timeout']) {
        expect(formatUiErrorPayload({ code }).message).toBe(tr('errors.connectionTimeout'));
        const endpoint = 'studio.local:47999';
        expect(formatUiErrorPayload({ code, params: [endpoint] }).message).toBe(tr('errors.transferTimeout', endpoint));
      }
      expect(formatUiErrorPayload({ code: 'constructor' }).message).toBe(tr('errors.unknown'));
    }
  });

  it('hides raw config keys by default in HostAdvancedCatalogPanel while keeping key-based search working', () => {
    render(<HostAdvancedCatalogPanel />);
    expect(screen.queryByText('max_bitrate')).toBeNull();

    const search = screen.getByRole('textbox', { name: tr('advanced.search') });
    fireEvent.change(search, { target: { value: 'max_bitrate' } });
    expect(screen.getByText(tr('encoder.maxBitrate'))).toBeInTheDocument();
    expect(screen.queryByText('max_bitrate')).toBeNull();

    const toggle = screen.getByRole('switch', { name: 'Show config keys' });
    expect(toggle).toHaveAttribute('aria-checked', 'false');
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByText('max_bitrate')).toBeInTheDocument();
  });

  it('uses proper singular/plural device counts and parameterized shared apps count', () => {
    const baseClient = {
      ed25519_pubkey_hex: 'aa'.repeat(32),
      display_name: 'Studio Laptop',
      permissions_mask: 1,
      currently_connected: true,
      last_seen_unix_sec: 1700000000,
    };
    useWorkbenchStore.setState({
      pairedClients: [baseClient],
      hostApps: [
        {
          id: 'desktop-main',
          name: 'Desktop',
          cmd: '',
          working_dir: '',
          image_path: 'app',
          allow_virtual_display: true,
          force_hdr10: false,
        },
      ],
    });
    render(<HostClientsAndAppsPanel />);
    expect(screen.getByText('Total 1 device')).toBeInTheDocument();
    expect(screen.getByText('Shared apps (1)')).toBeInTheDocument();

    act(() => useWorkbenchStore.setState({
      pairedClients: [
        baseClient,
        { ...baseClient, ed25519_pubkey_hex: 'bb'.repeat(32), display_name: 'Living Room PC' },
      ],
    }));
    expect(screen.getByText('Total 2 devices')).toBeInTheDocument();
  });

  it('separates autoHint and virtualDetected with a space in ControllerNetworkCard', () => {
    useWorkbenchStore.setState({
      controllerNetwork: {
        preferences: {
          stream: { mode: 'system' },
          web: { mode: 'system' },
          background_checks: true,
        },
        adapters: [
          {
            index: 1,
            name: 'Tailscale Tunnel',
            virtual_adapter: true,
          },
        ],
        web_restart: false,
        can_disable_web_proxy: true,
      },
    });
    render(<ControllerNetworkCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Network settings' }));
    expect(
      screen.getByText('Let the system choose the adapter for QUIC. Virtual adapter detected · Tailscale Tunnel.'),
    ).toBeInTheDocument();
  });

  it('shows non-contradictory status for enabled mesh server when mesh is paused', () => {
    useWorkbenchStore.setState({
      hostDiagnostics: null,
      hostConfig: {},
    });
    render(
      <MeshServers
        servers={[]}
        official={true}
        toggleOfficial={vi.fn()}
        change={vi.fn()}
        edit={vi.fn()}
      />,
    );
    expect(screen.getByText('Default (no relay)')).toBeInTheDocument();
    expect(screen.getByText('Ready (mesh paused)')).toBeInTheDocument();
    expect(screen.queryByText('Mesh off')).toBeNull();
  });

  it('renders consolidated Valve notice without WHQL jargon in HostVirtualAudioDriverCard', () => {
    useWorkbenchStore.setState({
      hostAudioDriver: {
        supported_os: true,
        virtual_sink_installed: false,
        virtual_sink_name: '',
        physical_render_count: 0,
      },
    });
    render(<HostVirtualAudioDriverCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Install audio device' }));
    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveTextContent('cdn.akamai.steamstatic.com');
    expect(dialog).toHaveTextContent('Steam Streaming Speakers');
    expect(dialog).not.toHaveTextContent('WHQL');
  });
});
