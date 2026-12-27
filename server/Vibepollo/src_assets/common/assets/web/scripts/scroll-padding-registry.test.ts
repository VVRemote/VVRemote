import assert from 'node:assert/strict';
import test from 'node:test';
import {
  computeEdgeOcclusion,
  createScrollPaddingRegistry,
  formatScrollPaddingValue,
  LEGACY_SCROLL_PADDING_CONFIG,
  WEB_SCROLL_PADDING_CONFIG,
  type StyleTarget,
} from '../utils/scrollPaddingRegistry.ts';

function createMockStyleTarget(): { target: StyleTarget; values: Map<string, string> } {
  const values = new Map<string, string>();
  return {
    values,
    target: {
      setProperty(property: string, value: string) {
        values.set(property, value);
      },
      removeProperty(property: string) {
        values.delete(property);
      },
    },
  };
}

test('computeEdgeOcclusion takes max for non-stacked overlays on the same edge', () => {
  const height = computeEdgeOcclusion(
    [
      { edge: 'bottom', height: 64, stack: false },
      { edge: 'bottom', height: 92, stack: false },
      { edge: 'top', height: 60, stack: false },
    ],
    'bottom',
  );
  assert.equal(height, 92);
});

test('computeEdgeOcclusion sums stacked overlays visually on the same edge', () => {
  const height = computeEdgeOcclusion(
    [
      { edge: 'top', height: 56, stack: true },
      { edge: 'top', height: 74, stack: true },
    ],
    'top',
  );
  assert.equal(height, 130);
});

test('formatScrollPaddingValue rounds up and appends focus-ring buffer', () => {
  assert.equal(
    formatScrollPaddingValue(60.2, WEB_SCROLL_PADDING_CONFIG.bufferCss),
    'calc(61px + var(--vs-space-8, 8px))',
  );
  assert.equal(formatScrollPaddingValue(0, WEB_SCROLL_PADDING_CONFIG.bufferCss), null);
  assert.equal(formatScrollPaddingValue(-10, LEGACY_SCROLL_PADDING_CONFIG.bufferCss), null);
});

test('scrollPaddingRegistry sets and removes root CSS properties cleanly on mount/unmount', () => {
  const { target, values } = createMockStyleTarget();
  const registry = createScrollPaddingRegistry(WEB_SCROLL_PADDING_CONFIG, () => target);

  const mobileBar = Symbol('mobile-bar');
  const saveBar = Symbol('save-bar');

  registry.set(mobileBar, { edge: 'top', height: 60, stack: false });
  assert.equal(values.get('--vs-scroll-pad-top'), 'calc(60px + var(--vs-space-8, 8px))');
  assert.equal(values.has('--vs-scroll-pad-bottom'), false);

  registry.set(saveBar, { edge: 'bottom', height: 92, stack: false });
  assert.equal(values.get('--vs-scroll-pad-bottom'), 'calc(92px + var(--vs-space-8, 8px))');

  // Unmounting save-bar removes inline bottom override so CSS baseline (0px) applies.
  registry.delete(saveBar);
  assert.equal(values.has('--vs-scroll-pad-bottom'), false);
  assert.equal(values.get('--vs-scroll-pad-top'), 'calc(60px + var(--vs-space-8, 8px))');

  // Unmounting mobile-bar restores baseline top fallback.
  registry.delete(mobileBar);
  assert.equal(values.has('--vs-scroll-pad-top'), false);
  assert.equal(registry.size(), 0);
});
