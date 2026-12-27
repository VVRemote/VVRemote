import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '@/App';
import { HostCenterView } from '@/features/host/HostCenterView';
import { HostSettingsCenterView } from '@/features/host/HostSettingsCenterView';
import { syncLanguageFromBackend, tr } from '@/i18n';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { DEFAULT_STREAM_PRESET } from '@/store/workbenchTypes';

async function openSection(name: string | RegExp) {
  fireEvent.click(screen.getByRole('button', { name }));
  await act(() => vi.dynamicImportSettled());
}

describe('unified tabbed settings workspace and defaults modal', () => {
  beforeEach(async () => {
    localStorage.clear();
    await syncLanguageFromBackend('en');
    useWorkbenchStore.setState({
      activeSection: 'controller',
      settingsTab: 'general',
      fleetViewMode: 'cards',
      deviceSubView: { mode: 'none', deviceId: null },
      settingsTarget: null,
      settingsError: null,
      dirtyConfigPatch: {},
      streamPreset: { ...DEFAULT_STREAM_PRESET },
      sidebarCollapsed: false,
    });
  });

  it('uses non-colliding top-level navigation labels in English and Simplified Chinese', async () => {
    render(<App />);
    await screen.findByText('My devices');

    const nav = screen.getByRole('navigation', { name: tr('nav.workspace') });
    const navButtons = within(nav).getAllByRole('button');
    const enLabels = navButtons.map((btn) => btn.textContent?.trim() ?? '');
    expect(enLabels.filter((label) => /settings/i.test(label))).toEqual(['Settings']);
    expect(within(nav).getByRole('button', { name: /^This PC \(Host\)/ })).toBeInTheDocument();

    await openSection(/^This PC \(Host\)/);
    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('This PC (Host)');

    await act(async () => {
      await syncLanguageFromBackend('zh-CN');
    });
    expect(within(nav).getByRole('button', { name: /^本机（被控）/ })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: /^系统设置/ })).toBeInTheDocument();
    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('本机（被控）');
  });

  it('renders three accessible Settings tabs with keyboard navigation and dirty count badge', () => {
    useWorkbenchStore.setState({
      activeSection: 'settings',
      settingsTab: 'general',
      dirtyConfigPatch: { fps: 120, encoder: 'nvenc' },
    });

    render(<HostSettingsCenterView />);

    const tablist = screen.getByRole('tablist', { name: tr('settings.tabsLabel') });
    const tabs = within(tablist).getAllByRole('tab');
    expect(tabs).toHaveLength(3);
    expect(tabs.map((tab) => tab.tabIndex)).toEqual([0, -1, -1]);
    expect(tabs[0]).toHaveAttribute('aria-selected', 'true');
    expect(tabs[0]).toHaveTextContent('General');
    expect(tabs[1]).toHaveTextContent('Streaming defaults');
    expect(tabs[2]).toHaveTextContent('Advanced host');
    expect(tabs[2]).toHaveTextContent('2');

    // Every tab's aria-controls resolves to a matching role="tabpanel" labelled by that tab
    for (const tab of tabs) {
      const panelId = tab.getAttribute('aria-controls');
      expect(panelId).toBeTruthy();
      const panel = document.getElementById(panelId!);
      expect(panel).toHaveAttribute('role', 'tabpanel');
      expect(panel).toHaveAttribute('aria-labelledby', tab.id);
    }

    // General tab shows Language, Incoming files, General & shortcuts, and Quit app, but not ControllerSettingsCard or HostAdvancedCatalogPanel
    expect(screen.getByLabelText('Language')).toBeVisible();
    expect(screen.getByText('Incoming files')).toBeVisible();
    expect(screen.getByText('General & shortcuts')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Quit app' })).toBeVisible();
    expect(screen.queryByText('Default stream settings')).not.toBeInTheDocument();
    expect(screen.queryByRole('textbox', { name: tr('advanced.search') })).not.toBeInTheDocument();

    // Keyboard navigation: ArrowRight -> Streaming defaults
    act(() => tabs[0].focus());
    fireEvent.keyDown(tabs[0], { key: 'ArrowRight' });
    expect(tabs[1]).toHaveFocus();
    expect(tabs[1]).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText('Default stream settings')).toBeVisible();

    // End -> Advanced host
    fireEvent.keyDown(tabs[1], { key: 'End' });
    expect(tabs[2]).toHaveFocus();
    expect(tabs[2]).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('textbox', { name: tr('advanced.search') })).toBeVisible();

    // ArrowRight wraps -> General
    fireEvent.keyDown(tabs[2], { key: 'ArrowRight' });
    expect(tabs[0]).toHaveFocus();
    expect(tabs[0]).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByLabelText('Language')).toBeVisible();

    // ArrowLeft wraps -> Advanced host, Home -> General
    fireEvent.keyDown(tabs[0], { key: 'ArrowLeft' });
    expect(tabs[2]).toHaveFocus();
    fireEvent.keyDown(tabs[2], { key: 'Home' });
    expect(tabs[0]).toHaveFocus();
    expect(tabs[0]).toHaveAttribute('aria-selected', 'true');
  });

  it('renders Start at boot only in HostCenterView with the service_registered badge', () => {
    useWorkbenchStore.setState({
      hostStatus: {
        os_family: 'windows',
        host_name: 'Studio-PC',
        ipc_connected: true,
        host_enabled: true,
        quic_running: true,
        quic_bound_port: 47999,
        host_ed25519_pubkey_hex: 'aa'.repeat(32),
        privacy_curtain_active: false,
        client_connected: false,
      } as never,
      autostartStatus: {
        enabled: true,
        service_registered: true,
      } as never,
    });

    const { unmount } = render(<HostSettingsCenterView />);
    expect(screen.queryByRole('switch', { name: 'Start at boot' })).not.toBeInTheDocument();
    expect(screen.queryByRole('switch', { name: 'Start at sign-in' })).not.toBeInTheDocument();
    unmount();

    render(<HostCenterView />);
    const startupSwitch = screen.getByRole('switch', { name: 'Start at boot' });
    expect(startupSwitch).toBeChecked();
    expect(screen.getByText('Service installed')).toBeVisible();
  });

  it('opens global stream defaults in a ModalDialog from the Defaults pill without leaving Remote control', async () => {
    render(<App />);
    const defaultsPill = await screen.findByRole('button', { name: /Defaults/ });

    expect(useWorkbenchStore.getState().activeSection).toBe('controller');
    fireEvent.click(defaultsPill);

    const dialog = await screen.findByRole('dialog', { name: 'Streaming defaults' });
    expect(dialog).toBeInTheDocument();
    expect(useWorkbenchStore.getState().activeSection).toBe('controller');
    expect(useWorkbenchStore.getState().settingsTarget).toBeNull();
    expect(await within(dialog).findByText('Default stream settings')).toBeVisible();

    const closeBtn = within(dialog).getByRole('button', { name: 'Close' });
    fireEvent.click(closeBtn);
    await waitFor(() => {
      expect(screen.queryByRole('dialog', { name: 'Streaming defaults' })).not.toBeInTheDocument();
    });
    expect(useWorkbenchStore.getState().activeSection).toBe('controller');
  });
});
