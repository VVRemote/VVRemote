import { onBeforeUnmount, toValue, watch, type MaybeRefOrGetter, type Ref } from 'vue';

export type LegacyScrollPaddingEdge = 'top' | 'bottom';

export interface UseLegacyScrollPaddingOverlayOptions {
  edge: LegacyScrollPaddingEdge;
  active?: MaybeRefOrGetter<boolean>;
  stack?: boolean;
}

interface LegacyOverlayEntry {
  edge: LegacyScrollPaddingEdge;
  height: number;
  stack: boolean;
}

const LEGACY_TOP_VAR = '--legacy-scroll-pad-top';
const LEGACY_BOTTOM_VAR = '--legacy-scroll-pad-bottom';
const FOCUS_RING_BUFFER_PX = 8;

const entries = new Map<symbol, LegacyOverlayEntry>();
const resizeCallbacks = new Set<() => void>();
let resizeListenerAttached = false;

function computeEdgeOcclusion(edge: LegacyScrollPaddingEdge): number {
  let stackedSum = 0;
  let maxSingle = 0;

  for (const entry of entries.values()) {
    if (entry.edge !== edge || entry.height <= 0) continue;
    if (entry.stack) {
      stackedSum += entry.height;
    } else if (entry.height > maxSingle) {
      maxSingle = entry.height;
    }
  }

  return Math.max(stackedSum, maxSingle);
}

function syncDocumentScrollPadding(): void {
  if (typeof document === 'undefined') return;
  const style = document.documentElement.style;

  const topHeight = computeEdgeOcclusion('top');
  if (topHeight > 0) {
    style.setProperty(LEGACY_TOP_VAR, `${Math.ceil(topHeight) + FOCUS_RING_BUFFER_PX}px`);
  } else {
    style.removeProperty(LEGACY_TOP_VAR);
  }

  const bottomHeight = computeEdgeOcclusion('bottom');
  if (bottomHeight > 0) {
    style.setProperty(LEGACY_BOTTOM_VAR, `${Math.ceil(bottomHeight) + FOCUS_RING_BUFFER_PX}px`);
  } else {
    style.removeProperty(LEGACY_BOTTOM_VAR);
  }
}

function measureOverlayOcclusion(
  element: HTMLElement | null | undefined,
  edge: LegacyScrollPaddingEdge,
): number {
  if (!element || !element.isConnected) return 0;
  if (typeof window === 'undefined' || typeof window.getComputedStyle !== 'function') return 0;

  const computedStyle = window.getComputedStyle(element);
  if (computedStyle.display === 'none' || computedStyle.visibility === 'hidden') return 0;
  if (computedStyle.position !== 'fixed' && computedStyle.position !== 'sticky') return 0;

  const rect = element.getBoundingClientRect();
  if (rect.height <= 0 || element.getClientRects().length === 0) return 0;

  const rawInset = edge === 'top' ? computedStyle.top : computedStyle.bottom;
  const parsedInset = rawInset && rawInset !== 'auto' ? Number.parseFloat(rawInset) : 0;
  const insetPx = Number.isFinite(parsedInset) && parsedInset > 0 ? parsedInset : 0;

  return rect.height + insetPx;
}

function handleWindowResize(): void {
  for (const callback of resizeCallbacks) {
    callback();
  }
}

function addResizeCallback(callback: () => void): void {
  resizeCallbacks.add(callback);
  if (!resizeListenerAttached && typeof window !== 'undefined') {
    window.addEventListener('resize', handleWindowResize, { passive: true });
    resizeListenerAttached = true;
  }
}

function removeResizeCallback(callback: () => void): void {
  resizeCallbacks.delete(callback);
  if (resizeCallbacks.size === 0 && resizeListenerAttached && typeof window !== 'undefined') {
    window.removeEventListener('resize', handleWindowResize);
    resizeListenerAttached = false;
  }
}

/**
 * Observes a fixed or sticky overlay element in web-legacy and keeps root
 * `--legacy-scroll-pad-top` / `--legacy-scroll-pad-bottom` custom properties synchronized.
 */
export function useLegacyScrollPaddingOverlay(
  targetRef: Ref<HTMLElement | null>,
  options: UseLegacyScrollPaddingOverlayOptions,
): void {
  const id = Symbol(`legacy-scroll-padding-${options.edge}`);
  const stack = options.stack === true;
  let observer: ResizeObserver | null = null;

  function update(): void {
    const isActive = options.active === undefined ? true : Boolean(toValue(options.active));
    const element = targetRef.value;
    if (!isActive || !element) {
      if (entries.delete(id)) {
        syncDocumentScrollPadding();
      }
      return;
    }

    const height = measureOverlayOcclusion(element, options.edge);
    if (height > 0) {
      entries.set(id, { edge: options.edge, height, stack });
      syncDocumentScrollPadding();
    } else if (entries.delete(id)) {
      syncDocumentScrollPadding();
    }
  }

  function disconnectObserver(): void {
    if (observer) {
      observer.disconnect();
      observer = null;
    }
  }

  function bindElement(element: HTMLElement | null, isActive: boolean): void {
    disconnectObserver();
    if (!isActive || !element) {
      removeResizeCallback(update);
      if (entries.delete(id)) {
        syncDocumentScrollPadding();
      }
      return;
    }

    addResizeCallback(update);
    if (typeof ResizeObserver !== 'undefined') {
      observer = new ResizeObserver(() => {
        update();
      });
      observer.observe(element);
    }
    update();
  }

  watch(
    () =>
      [
        targetRef.value,
        options.active === undefined ? true : Boolean(toValue(options.active)),
      ] as const,
    ([element, isActive]) => {
      bindElement(element, isActive);
    },
    { immediate: true, flush: 'post' },
  );

  onBeforeUnmount(() => {
    disconnectObserver();
    removeResizeCallback(update);
    if (entries.delete(id)) {
      syncDocumentScrollPadding();
    }
  });
}
