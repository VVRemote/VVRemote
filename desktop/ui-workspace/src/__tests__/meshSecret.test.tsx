import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { JoinMeshNetworkModal } from '@/features/network/JoinMeshNetworkModal';
import { validateEasyTierUrisLocal } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

const before = useWorkbenchStore.getState();
const props = { initialMeshName: 'room', initialPeers: 'wss://test.invalid:4443', onClose: vi.fn() };
afterEach(() => {
  cleanup();
  useWorkbenchStore.setState(before, true);
});

it('shows the saved secret on demand and discards an unsaved draft on close', () => {
  useWorkbenchStore.setState({ hostConfig: { easytier_network_secret: 'sample+phrase' } });
  const { rerender } = render(<JoinMeshNetworkModal open {...props} />);
  const field = screen.getByLabelText('组网密码（选填）');
  expect(field).toHaveAttribute('type', 'password');
  expect(field).toHaveValue('sample+phrase');
  fireEvent.click(screen.getByRole('button', { name: '显示组网密码' }));
  expect(field).toHaveAttribute('type', 'text');
  fireEvent.change(field, { target: { value: 'typed' } });
  act(() => useWorkbenchStore.setState({ hostConfig: { easytier_network_secret: 'sample+phrase' } }));
  expect(field).toHaveValue('typed');
  fireEvent.click(screen.getByRole('button', { name: '隐藏组网密码' }));
  expect(field).toHaveAttribute('type', 'password');
  fireEvent.click(screen.getByRole('button', { name: '显示组网密码' }));
  rerender(<JoinMeshNetworkModal open={false} {...props} />);
  rerender(<JoinMeshNetworkModal open {...props} />);
  expect(screen.getByLabelText('组网密码（选填）')).toHaveAttribute('type', 'password');
  expect(screen.getByLabelText('组网密码（选填）')).toHaveValue('sample+phrase');
});

it('does not include an untouched secret in the config patch after revealing it', async () => {
  const commit = vi.fn(async (_patch: Record<string, unknown>) => {});
  useWorkbenchStore.setState({
    hostConfig: { easytier_network_secret: 'sample+phrase' },
    validateBootstrapUris: async (raw) => validateEasyTierUrisLocal(raw),
    commitScopedConfigPatch: commit,
  });
  render(<JoinMeshNetworkModal open {...props} />);
  fireEvent.click(screen.getByRole('button', { name: '显示组网密码' }));
  fireEvent.click(screen.getByRole('button', { name: '加入组网' }));
  await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
  expect(commit.mock.calls[0][0]).not.toHaveProperty('easytier_network_secret');
});
