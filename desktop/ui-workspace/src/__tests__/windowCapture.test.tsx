import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import { getVibepolloDesktopSettingsCatalog } from '@/features/host/vibepolloSettingsCatalog';
import { changeLanguage } from '@/i18n';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

describe('Single-window WGC capture host settings', () => {
  beforeEach(async () => {
    await changeLanguage('en');
    await useWorkbenchStore.getState().bootstrap();
  });

  afterEach(() => {
    cleanup();
    useWorkbenchStore.getState().resetDirtyConfig();
  });

  it('exposes single-window capture fields in the display settings catalog', () => {
    const catalog = getVibepolloDesktopSettingsCatalog();
    const display = catalog.find((c) => c.id === 'display');
    expect(display).toBeDefined();
    const windowGroup = display?.groups.find((g) => g.id === 'sec-display-window');
    expect(windowGroup).toBeDefined();
    const keys = windowGroup?.fields.map((f) => f.key) ?? [];
    expect(keys).toEqual(['capture_target_mode', 'capture_window_hwnd', 'capture_window_title']);
  });

  it('loads capturable windows via host_list_windows and persists window target config', async () => {
    render(<HostAdvancedCatalogPanel />);

    const modeSelect = screen.getByLabelText('Capture target') as HTMLSelectElement;
    fireEvent.change(modeSelect, { target: { value: 'window' } });

    // Wait for host_list_windows mock response to populate the window selector.
    await waitFor(() => {
      expect(screen.getByText(/Visual Studio Code \(Code\.exe\)/)).toBeInTheDocument();
    });

    const windowSelect = screen.getByLabelText('Select active window') as HTMLSelectElement;
    fireEvent.change(windowSelect, { target: { value: '4660' } });

    expect(useWorkbenchStore.getState().dirtyConfigPatch).toMatchObject({
      capture_target_mode: 'window',
      capture_window_hwnd: 4660,
      capture_window_title: 'Visual Studio Code',
    });

    fireEvent.click(screen.getByRole('button', { name: /save/i }));

    await waitFor(() => {
      expect(useWorkbenchStore.getState().dirtyConfigPatch).toEqual({});
      expect(useWorkbenchStore.getState().hostConfig).toMatchObject({
        capture_target_mode: 'window',
        capture_window_hwnd: 4660,
        capture_window_title: 'Visual Studio Code',
      });
    });
  });
});
