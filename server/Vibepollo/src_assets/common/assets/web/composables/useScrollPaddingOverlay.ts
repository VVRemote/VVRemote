import {
  onBeforeUnmount,
  toValue,
  watch,
  type MaybeRefOrGetter,
  type Ref,
} from 'vue';
import {
  measureOverlayOcclusion,
  webScrollPaddingRegistry,
  type ScrollPaddingEdge,
} from '@/utils/scrollPaddingRegistry';

export interface UseScrollPaddingOverlayOptions {
  edge: ScrollPaddingEdge;
  active?: MaybeRefOrGetter<boolean>;
  stack?: boolean;
}

const resizeCallbacks = new Set<() => void>();
let resizeListenerAttached = false;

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
 * Observes a fixed or sticky overlay element with ResizeObserver (plus viewport resize)
 * and keeps root `--vs-scroll-pad-top` / `--vs-scroll-pad-bottom` custom properties in sync.
 */
export function useScrollPaddingOverlay(
  targetRef: Ref<HTMLElement | null>,
  options: UseScrollPaddingOverlayOptions,
): void {
  const id = Symbol(`scroll-padding-${options.edge}`);
  const stack = options.stack === true;
  let observer: ResizeObserver | null = null;

  function update(): void {
    const isActive = options.active === undefined ? true : Boolean(toValue(options.active));
    const element = targetRef.value;
    if (!isActive || !element) {
      webScrollPaddingRegistry.delete(id);
      return;
    }

    const height = measureOverlayOcclusion(element, options.edge);
    if (height > 0) {
      webScrollPaddingRegistry.set(id, {
        edge: options.edge,
        height,
        stack,
      });
    } else {
      webScrollPaddingRegistry.delete(id);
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
      webScrollPaddingRegistry.delete(id);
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
    () => [targetRef.value, options.active === undefined ? true : Boolean(toValue(options.active))] as const,
    ([element, isActive]) => {
      bindElement(element, isActive);
    },
    { immediate: true, flush: 'post' },
  );

  onBeforeUnmount(() => {
    disconnectObserver();
    removeResizeCallback(update);
    webScrollPaddingRegistry.delete(id);
  });
}
