import { act, renderHook } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { useHostPinStatus } from '@/features/host/useHostPinStatus';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

function client(key: string) {
  return { ed25519_pubkey_hex: key.repeat(64), display_name: 'PC', permissions_mask: 1,
    currently_connected: false, last_seen_unix_sec: 0 };
}

describe('Host PIN feedback', () => {
  it('keeps a pairing update that arrives before the submit reply, even when the count is unchanged', async () => {
    const initial = useWorkbenchStore.getState();
    let complete!: (reply: { ok: boolean }) => void;
    const response = new Promise<{ ok: boolean }>(resolve => { complete = resolve; });
    useWorkbenchStore.setState({ pairedClients: [client('a')], submitControllerPin: () => response });
    const { result, unmount } = renderHook(() => useHostPinStatus());
    try {
      act(() => result.current.setControllerPin('123456'));
      let request!: Promise<void>;
      act(() => { request = result.current.submit(); });
      act(() => useWorkbenchStore.setState({ pairedClients: [client('b')] }));
      expect(result.current.pinNotice?.text).toBe('设备配对成功');
      await act(async () => { complete({ ok: true }); await request; });
      expect(result.current.pinNotice?.text).toBe('设备配对成功');
      expect(result.current.controllerPin).toBe('');
    } finally {
      unmount();
      useWorkbenchStore.setState(initial, true);
    }
  });
});
