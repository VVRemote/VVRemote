export type ScrollPaddingEdge = 'top' | 'bottom';

export interface ScrollPaddingOverlayEntry {
  edge: ScrollPaddingEdge;
  height: number;
  stack: boolean;
}

export interface ScrollPaddingCssConfig {
  topVar: string;
  bottomVar: string;
  bufferCss: string;
}

export const WEB_SCROLL_PADDING_CONFIG: ScrollPaddingCssConfig = {
  topVar: '--vs-scroll-pad-top',
  bottomVar: '--vs-scroll-pad-bottom',
  bufferCss: 'var(--vs-space-8, 8px)',
};

export const LEGACY_SCROLL_PADDING_CONFIG: ScrollPaddingCssConfig = {
  topVar: '--legacy-scroll-pad-top',
  bottomVar: '--legacy-scroll-pad-bottom',
  bufferCss: '8px',
};

export interface StyleTarget {
  setProperty(property: string, value: string): void;
  removeProperty(property: string): void;
}

/**
 * Computes the effective occluded height for a given edge across all active overlays.
 * Overlays with `stack: true` are summed (for visually stacked bars such as stacked sticky headers),
 * while overlays with `stack: false` compete via `Math.max` on the same edge.
 */
export function computeEdgeOcclusion(
  entries: Iterable<ScrollPaddingOverlayEntry>,
  edge: ScrollPaddingEdge,
): number {
  let stackedSum = 0;
  let maxSingle = 0;

  for (const entry of entries) {
    if (entry.edge !== edge) continue;
    const height = Number.isFinite(entry.height) && entry.height > 0 ? entry.height : 0;
    if (height <= 0) continue;
    if (entry.stack) {
      stackedSum += height;
    } else if (height > maxSingle) {
      maxSingle = height;
    }
  }

  return Math.max(stackedSum, maxSingle);
}

/**
 * Formats a CSS custom property value with the configured focus-ring buffer,
 * or returns `null` when no occlusion is active (allowing CSS baseline fallback to apply).
 */
export function formatScrollPaddingValue(occlusionPx: number, bufferCss: string): string | null {
  if (!Number.isFinite(occlusionPx) || occlusionPx <= 0) {
    return null;
  }
  const roundedPx = Math.ceil(occlusionPx);
  return `calc(${roundedPx}px + ${bufferCss})`;
}

/**
 * Measures the live viewport-edge occlusion contributed by a fixed or sticky overlay element,
 * including any non-zero `top` or `bottom` inset (such as floating desktop save bars).
 */
export function measureOverlayOcclusion(
  element: HTMLElement | null | undefined,
  edge: ScrollPaddingEdge,
): number {
  if (!element || !element.isConnected) return 0;
  if (typeof window === 'undefined' || typeof window.getComputedStyle !== 'function') return 0;

  const style = window.getComputedStyle(element);
  if (style.display === 'none' || style.visibility === 'hidden') return 0;
  if (style.position !== 'fixed' && style.position !== 'sticky') return 0;

  const rect = element.getBoundingClientRect();
  if (rect.height <= 0 || element.getClientRects().length === 0) return 0;

  const rawInset = edge === 'top' ? style.top : style.bottom;
  const parsedInset = rawInset && rawInset !== 'auto' ? Number.parseFloat(rawInset) : 0;
  const insetPx = Number.isFinite(parsedInset) && parsedInset > 0 ? parsedInset : 0;

  return rect.height + insetPx;
}

export interface ScrollPaddingRegistry {
  set(id: symbol, entry: ScrollPaddingOverlayEntry): void;
  delete(id: symbol): void;
  sync(): void;
  size(): number;
}

export function createScrollPaddingRegistry(
  config: ScrollPaddingCssConfig,
  getTarget: () => StyleTarget | null = () =>
    typeof document !== 'undefined' ? document.documentElement.style : null,
): ScrollPaddingRegistry {
  const entries = new Map<symbol, ScrollPaddingOverlayEntry>();

  function sync(): void {
    const target = getTarget();
    if (!target) return;

    const topValue = formatScrollPaddingValue(
      computeEdgeOcclusion(entries.values(), 'top'),
      config.bufferCss,
    );
    const bottomValue = formatScrollPaddingValue(
      computeEdgeOcclusion(entries.values(), 'bottom'),
      config.bufferCss,
    );

    if (topValue) {
      target.setProperty(config.topVar, topValue);
    } else {
      target.removeProperty(config.topVar);
    }

    if (bottomValue) {
      target.setProperty(config.bottomVar, bottomValue);
    } else {
      target.removeProperty(config.bottomVar);
    }
  }

  return {
    set(id, entry) {
      entries.set(id, entry);
      sync();
    },
    delete(id) {
      if (entries.delete(id)) {
        sync();
      }
    },
    sync,
    size() {
      return entries.size;
    },
  };
}

export const webScrollPaddingRegistry = createScrollPaddingRegistry(WEB_SCROLL_PADDING_CONFIG);
