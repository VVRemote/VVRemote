import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { RemoteFilePicker, validFolderName } from '@/features/controller/RemoteFilePicker';
import { tr } from '@/i18n';
import * as bridge from '@/lib/tauriBridge';
import { initialMockBootstrap as fixture } from '@/lib/tauriMockFixture';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('create a folder on a paired host', () => {
  const device = fixture.fleet[0];
  const path = '/Volumes/Project files';
  const name = '照片 1';
  const listing = { ok: true, path, entries: [] };
  const button = (label: string) => screen.getByRole('button', { name: label });

  async function open() {
    vi.spyOn(bridge, 'hasTauriInternals').mockReturnValue(true);
    const invoke = vi
      .spyOn(bridge, 'invokeDesktopCommand')
      .mockResolvedValueOnce({
        ok: true,
        drives: [
          { label: 'Test', path, free_bytes: 0, total_bytes: 1024 ** 4 },
          { label: 'Unavailable', path: '/Volumes/Other', free_bytes: 0, total_bytes: 0 },
        ],
      })
      .mockResolvedValueOnce(listing);
    render(<RemoteFilePicker device={device} />);
    fireEvent.click(button(tr('files.getFiles')));
    const disk = await screen.findByRole('button', { name: /^Test / });
    expect(disk).toHaveTextContent(tr('files.availableSpace', '0 B', '1.0 TB'));
    expect(screen.getByRole('button', { name: /^Unavailable / })).not.toHaveTextContent('0 B');
    expect(screen.queryByRole('button', { name: tr('files.newFolder') })).toBeNull();
    fireEvent.click(disk);
    fireEvent.click(await screen.findByRole('button', { name: tr('files.newFolder') }));
    fireEvent.change(screen.getByRole('textbox'), { target: { value: name } });
    return invoke;
  }

  it('sends only the single child and current directory, then refreshes', async () => {
    const invoke = await open();
    invoke.mockResolvedValueOnce(undefined).mockResolvedValueOnce({ ...listing, entries: [{ name, is_dir: true, size: 0 }] });
    fireEvent.click(button(tr('files.create')));
    expect(await screen.findByRole('button', { name })).toBeVisible();
    expect(invoke.mock.calls.slice(2)).toEqual([
      ['create_remote_folder', { deviceId: device.device_id, path, name }],
      ['list_remote_files', { deviceId: device.device_id, path }],
    ]);
    expect(screen.getByText(tr('files.created', name))).toBeVisible();
    fireEvent.click(button(tr('files.newFolder')));
    fireEvent.change(screen.getByRole('textbox'), { target: { value: name } });
    fireEvent.click(button(tr('files.create')));
    expect(screen.getByRole('alert')).toHaveTextContent(tr('files.alreadyExists', name));
    expect(invoke).toHaveBeenCalledTimes(4);
  });

  it('cancels only the pending download and waits for its result', async () => {
    const invoke = await open();
    invoke.mockResolvedValueOnce(undefined).mockResolvedValueOnce({ ...listing, entries: [{ name, is_dir: true, size: 0 }] });
    fireEvent.click(button(tr('files.create')));
    const receive = await screen.findByRole('button', { name: tr('files.receiveItem', name) });
    let finish!: () => void;
    invoke
      .mockReturnValueOnce(
        new Promise((resolve) => {
          finish = () => resolve({ cancelled: true });
        }),
      )
      .mockResolvedValueOnce(true);
    fireEvent.click(receive);
    const { transferId } = invoke.mock.calls[4][1] as { transferId: string };
    expect(transferId).toBeTruthy();
    fireEvent.click(button(tr('files.cancelDownload')));
    expect(invoke).toHaveBeenLastCalledWith('cancel_remote_file_transfer', { deviceId: device.device_id, transferId });
    expect(receive).toBeDisabled();
    finish();
    expect(await screen.findByText(tr('files.cancelled'))).toBeVisible();
    expect(receive).toBeEnabled();
  });

  it('never submits paths and keeps the draft after a denied write', async () => {
    const invoke = await open();
    for (const unsafe of ['', ' ', '.', '..', '.vsp_part_tmp', 'a/b', 'a\\b', 'D:', 'x\0y', 'a\n']) {
      expect(validFolderName(unsafe)).toBe(false);
    }
    fireEvent.change(screen.getByRole('textbox'), { target: { value: '../x' } });
    expect(button(tr('files.create'))).toBeDisabled();
    expect(invoke).toHaveBeenCalledTimes(2);
    invoke.mockRejectedValueOnce(new Error('Denied'));
    fireEvent.change(screen.getByRole('textbox'), { target: { value: name } });
    fireEvent.click(button(tr('files.create')));
    expect(await screen.findByRole('alert')).toHaveTextContent('Denied');
    expect(screen.getByRole('textbox')).toHaveValue(name);
    fireEvent.click(button(tr('files.cancel')));
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(invoke).toHaveBeenCalledTimes(3);
  });
});
