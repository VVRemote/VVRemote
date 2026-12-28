import { beforeEach, describe, expect, it } from 'vitest';
import { tr } from '@/i18n';
import { pendingPreferences } from '@/store/controllerPreferences';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { ControllerWorkbenchView } from '@/features/controller/ControllerWorkbenchView';
import { ControllerSettingsCard } from '@/features/controller/ControllerSettingsCard';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

describe('Multi-session workbench and viewport zoom settings', () => {
  beforeEach(async () => {
    cleanup();
    await useWorkbenchStore.getState().bootstrap();
    const active = useWorkbenchStore.getState().stageStatus?.active_sessions ?? [];
    for (const session of active) {
      await useWorkbenchStore.getState().disconnectStageSession(session.session_id);
    }
    await useWorkbenchStore.getState().setKeepWorkbenchOpen(false);
  });

  it('launches concurrent sessions for distinct hosts, deduplicates same host, and disconnects cleanly', async () => {
    const store = useWorkbenchStore.getState();
    const pairedHosts = store.fleet.filter((d) => !d.is_self_host && d.paired && d.connectable);
    expect(pairedHosts.length).toBeGreaterThanOrEqual(2);
    const [hostA, hostB] = pairedHosts;

    await useWorkbenchStore.getState().setKeepWorkbenchOpen(true);
    expect(useWorkbenchStore.getState().keepWorkbenchOpen).toBe(true);

    await useWorkbenchStore.getState().connectToRemoteDevice(hostA, 1);
    await useWorkbenchStore.getState().connectToRemoteDevice(hostB, 1);

    const sessionsAfterTwo = useWorkbenchStore.getState().stageStatus?.active_sessions ?? [];
    expect(sessionsAfterTwo).toHaveLength(2);

    // Re-connecting to hostA should focus/reuse rather than create a third session
    await useWorkbenchStore.getState().connectToRemoteDevice(hostA, 1);
    expect(useWorkbenchStore.getState().stageStatus?.active_sessions ?? []).toHaveLength(2);

    render(<ControllerWorkbenchView />);
    expect(screen.getByTestId(`active-session-${sessionsAfterTwo[0].session_id}`)).toBeTruthy();
    expect(screen.getByTestId(`active-session-${sessionsAfterTwo[1].session_id}`)).toBeTruthy();

    await act(() => useWorkbenchStore.getState().disconnectStageSession(sessionsAfterTwo[0].session_id));
    await waitFor(() => {
      expect(useWorkbenchStore.getState().stageStatus?.active_sessions ?? []).toHaveLength(1);
    });

    await act(() => useWorkbenchStore.getState().disconnectStageSession(sessionsAfterTwo[1].session_id));
    await waitFor(() => {
      expect(useWorkbenchStore.getState().stageStatus?.active_sessions ?? []).toHaveLength(0);
      expect(useWorkbenchStore.getState().stageStatus?.phase).toBe('exited_cleanly');
    });
  });

  it('persists viewport scaling mode and custom zoom percentage in ControllerSettingsCard', async () => {
    useWorkbenchStore.getState().updateStreamPreset({ stretchToFit: true });
    render(<ControllerSettingsCard />);
    const viewportSelect = screen.getByLabelText(tr('stream.viewportMode'));
    fireEvent.change(viewportSelect, { target: { value: 'custom' } });
    expect(useWorkbenchStore.getState().streamPreset.viewportMode).toBe('custom');

    const slider = screen.getByRole('slider', { name: tr('stream.viewportZoom') });
    fireEvent.change(slider, { target: { value: '150' } });
    expect(useWorkbenchStore.getState().streamPreset.viewportZoomPercent).toBe(150);

    fireEvent.change(viewportSelect, { target: { value: 'actual' } });
    await pendingPreferences();
    expect(useWorkbenchStore.getState().streamPreset).toMatchObject({
      viewportMode: 'actual', viewportZoomPercent: 150, stretchToFit: true,
    });
  });
});
