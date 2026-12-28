import { nextTick, onBeforeUnmount, onMounted, toValue, watch, type MaybeRefOrGetter, type Ref } from 'vue';

export type DialogCloseReason = 'escape' | 'backdrop';

export interface UseDialogFocusOptions {
  dialogRef: Ref<HTMLDialogElement | null>;
  panelRef?: Ref<HTMLElement | null>;
  open: MaybeRefOrGetter<boolean>;
  busy?: MaybeRefOrGetter<boolean>;
  closeOnBackdrop?: MaybeRefOrGetter<boolean>;
  resolveInitialFocus?: () => HTMLElement | null;
  resolveRestoreFocus?: () => HTMLElement | null;
  onRequestClose?: (reason: DialogCloseReason) => void;
}

const FOCUSABLE_SELECTOR = [
  'a[href]',
  'button:not([disabled])',
  'input:not([disabled])',
  'select:not([disabled])',
  'textarea:not([disabled])',
  '[tabindex]:not([tabindex="-1"])',
].join(',');

function isRestorableFocusTarget(element: HTMLElement | null): element is HTMLElement {
  if (!element || !element.isConnected || element === document.body) return false;
  if ('disabled' in element && Boolean((element as HTMLButtonElement).disabled)) return false;
  if (element.hasAttribute('inert') || element.closest('[inert]')) return false;
  if (element.getAttribute('aria-hidden') === 'true') return false;
  return true;
}

export function useDialogFocus(options: UseDialogFocusOptions) {
  let restoreFocusTo: HTMLElement | null = null;

  function containerElement(): HTMLElement | null {
    return options.panelRef?.value ?? options.dialogRef.value;
  }

  function focusableElements(): HTMLElement[] {
    const container = containerElement();
    if (!container) return [];
    return Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
      (element) =>
        element.getAttribute('aria-hidden') !== 'true' &&
        !element.hasAttribute('inert') &&
        !element.closest('[inert], [aria-hidden="true"]'),
    );
  }

  async function showDialog(): Promise<void> {
    const element = options.dialogRef.value;
    if (!element) return;

    if (!element.open) {
      restoreFocusTo =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
      element.showModal();
    }

    await nextTick();
    if (!toValue(options.open) || !element.open) return;

    const target =
      options.resolveInitialFocus?.() ??
      options.panelRef?.value ??
      focusableElements()[0] ??
      element;
    target?.focus();
  }

  function hideDialog(restoreFocus = true): void {
    const element = options.dialogRef.value;
    if (element?.open) element.close();

    const savedTarget = restoreFocusTo;
    restoreFocusTo = null;

    if (restoreFocus) {
      void nextTick(() => {
        const target = isRestorableFocusTarget(savedTarget)
          ? savedTarget
          : options.resolveRestoreFocus?.() ?? null;
        if (isRestorableFocusTarget(target)) {
          target.focus();
        }
      });
    }
  }

  function requestClose(reason: DialogCloseReason): void {
    if (toValue(options.busy)) return;
    options.onRequestClose?.(reason);
  }

  function onNativeCancel(event: Event): void {
    event.preventDefault();
    requestClose('escape');
  }

  function onDialogClick(event: MouseEvent): void {
    const allowBackdrop = toValue(options.closeOnBackdrop) ?? true;
    if (event.target === options.dialogRef.value && allowBackdrop) {
      requestClose('backdrop');
    }
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape' && toValue(options.busy)) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (event.key !== 'Tab') return;

    const container = containerElement();
    const focusable = focusableElements();
    if (!focusable.length) {
      event.preventDefault();
      container?.focus();
      return;
    }

    const first = focusable[0]!;
    const last = focusable[focusable.length - 1]!;
    const active = document.activeElement;
    if (event.shiftKey) {
      if (active === first || active === container || !container?.contains(active)) {
        event.preventDefault();
        last.focus();
      }
    } else if (active === last || !container?.contains(active)) {
      event.preventDefault();
      first.focus();
    }
  }

  watch(
    () => toValue(options.open),
    (open) => {
      if (open) void showDialog();
      else hideDialog();
    },
    { flush: 'post' },
  );

  onMounted(() => {
    if (toValue(options.open)) void showDialog();
  });

  onBeforeUnmount(() => hideDialog(false));

  return {
    showDialog,
    hideDialog,
    focusableElements,
    onNativeCancel,
    onDialogClick,
    onKeydown,
  };
}
