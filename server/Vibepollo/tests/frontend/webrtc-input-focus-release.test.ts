import { afterEach, describe, expect, it, vi } from 'vitest';
import { attachInputCapture } from '@/utils/webrtc/input';
import type { InputMessage } from '@/types/webrtc';

describe('web-legacy webrtc input focus release', () => {
  afterEach(() => {
    document.body.innerHTML = '';
    vi.restoreAllMocks();
  });

  it('forwards Tab and Escape normally, and releases focus on Ctrl+Alt+Shift+Escape without forwarding Escape', () => {
    const viewport = document.createElement('div');
    viewport.tabIndex = 0;
    const controlButton = document.createElement('button');
    controlButton.textContent = 'Fullscreen';
    document.body.append(viewport, controlButton);

    const sent: InputMessage[] = [];
    const onReleaseFocus = vi.fn(() => {
      controlButton.focus();
    });

    const detach = attachInputCapture(
      viewport,
      (payload) => {
        if (typeof payload === 'string') {
          sent.push(JSON.parse(payload) as InputMessage);
        }
      },
      { gamepad: false, onReleaseFocus },
    );

    try {
      viewport.focus();
      expect(document.activeElement).toBe(viewport);

      const tabDown = new KeyboardEvent('keydown', { key: 'Tab', code: 'Tab', cancelable: true });
      window.dispatchEvent(tabDown);
      expect(tabDown.defaultPrevented).toBe(true);
      window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Tab', code: 'Tab', cancelable: true }));

      const escDown = new KeyboardEvent('keydown', {
        key: 'Escape',
        code: 'Escape',
        cancelable: true,
      });
      window.dispatchEvent(escDown);
      expect(escDown.defaultPrevented).toBe(true);
      window.dispatchEvent(
        new KeyboardEvent('keyup', { key: 'Escape', code: 'Escape', cancelable: true }),
      );

      expect(sent.map((m) => `${m.type}:${(m as any).code}`)).toEqual([
        'key_down:Tab',
        'key_up:Tab',
        'key_down:Escape',
        'key_up:Escape',
      ]);

      sent.length = 0;

      window.dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 'Control',
          code: 'ControlLeft',
          ctrlKey: true,
          cancelable: true,
        }),
      );
      window.dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 'Alt',
          code: 'AltLeft',
          ctrlKey: true,
          altKey: true,
          cancelable: true,
        }),
      );
      window.dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 'Shift',
          code: 'ShiftLeft',
          ctrlKey: true,
          altKey: true,
          shiftKey: true,
          cancelable: true,
        }),
      );

      const releaseChord = new KeyboardEvent('keydown', {
        key: 'Escape',
        code: 'Escape',
        ctrlKey: true,
        altKey: true,
        shiftKey: true,
        cancelable: true,
      });
      window.dispatchEvent(releaseChord);
      expect(releaseChord.defaultPrevented).toBe(true);

      const releaseKeyUp = new KeyboardEvent('keyup', {
        key: 'Escape',
        code: 'Escape',
        ctrlKey: true,
        altKey: true,
        shiftKey: true,
        cancelable: true,
      });
      window.dispatchEvent(releaseKeyUp);
      expect(releaseKeyUp.defaultPrevented).toBe(true);

      expect(onReleaseFocus).toHaveBeenCalledTimes(1);
      expect(document.activeElement).toBe(controlButton);
      expect(sent.filter((m) => (m as any).code === 'Escape')).toEqual([]);
      const releasedCodes = sent
        .filter((m) => m.type === 'key_up')
        .map((m) => (m as any).code);
      expect(releasedCodes).toEqual(expect.arrayContaining(['ControlLeft', 'AltLeft', 'ShiftLeft']));
    } finally {
      detach();
    }
  });
});
