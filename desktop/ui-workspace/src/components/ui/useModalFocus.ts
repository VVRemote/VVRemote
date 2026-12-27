import { useLayoutEffect, useRef } from 'react';

// The exit request can open over an existing dialog, including a server editor.
const layers: HTMLDialogElement[] = [];

const fields = 'input, select, textarea';
const candidates = fields + ', button, a[href], summary, [contenteditable=true], [tabindex]';

function isTabStop(el: HTMLElement) {
  if (el.tabIndex < 0 || el.matches(':disabled, input[type=hidden]') ||
      el.closest('[hidden], [inert], [aria-hidden=true]')) return false;
  if (typeof el.checkVisibility === 'function') return el.checkVisibility({ checkVisibilityCSS: true });
  if (getComputedStyle(el).visibility !== 'visible') return false;
  for (let node: HTMLElement | null = el; node; node = node.parentElement) {
    if (getComputedStyle(node).display === 'none') return false;
  }
  return true;
}

// Large remote directories can contain thousands of rows. Inspect only the
// edge needed for wrapping and let the browser handle intermediate Tab stops.
function edge(items: NodeListOf<HTMLElement>, last = false) {
  for (let i = last ? items.length - 1 : 0; i >= 0 && i < items.length; i += last ? -1 : 1) {
    if (isTabStop(items[i])) return items[i];
  }
}

function focusInside(dialog: HTMLDialogElement) {
  const first = edge(dialog.querySelectorAll<HTMLElement>(fields))
    ?? edge(dialog.querySelectorAll<HTMLElement>(candidates))
    ?? dialog.querySelector<HTMLElement>('[tabindex="-1"]');
  first?.focus();
}

export function useModalFocus(open: boolean, dismiss: () => void) {
  const ref = useRef<HTMLDialogElement>(null);
  const onDismiss = useRef(dismiss);
  onDismiss.current = dismiss;

  useLayoutEffect(() => {
    const dialog = ref.current;
    if (!open || !dialog) return;
    const opener = document.activeElement;
    const isTop = () => layers.at(-1) === dialog;
    const previous = layers.at(-1);
    layers.push(dialog);
    // Native modality also excludes the background from assistive technology.
    if (dialog.showModal) dialog.showModal();
    else dialog.setAttribute('open', '');
    focusInside(dialog);
    previous?.setAttribute('aria-hidden', 'true');

    const containFocus = (event: FocusEvent) => {
      if (isTop() && !dialog.contains(event.target as Node)) focusInside(dialog);
    };
    const handleKeys = (event: KeyboardEvent) => {
      if (!isTop() || event.defaultPrevented || event.isComposing) return;
      if (event.key === 'Escape') {
        event.preventDefault();
        onDismiss.current();
      } else if (event.key === 'Tab') {
        const items = dialog.querySelectorAll<HTMLElement>(candidates);
        const active = document.activeElement;
        if (!(active instanceof HTMLElement) || !dialog.contains(active) ||
            !isTabStop(active) || active === edge(items, !event.shiftKey)) {
          event.preventDefault();
          const next = edge(items, event.shiftKey);
          if (next) next.focus();
          else focusInside(dialog);
        }
      }
    };
    document.addEventListener('focusin', containFocus);
    window.addEventListener('keydown', handleKeys);
    return () => {
      window.removeEventListener('keydown', handleKeys);
      document.removeEventListener('focusin', containFocus);
      const restore = isTop();
      layers.splice(layers.indexOf(dialog), 1);
      if (restore) layers.at(-1)?.removeAttribute('aria-hidden');
      dialog.close?.();
      if (!restore) return;
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
      const parent = layers.at(-1);
      if (parent && !parent.contains(document.activeElement)) focusInside(parent);
      if (!parent && (!opener?.isConnected || opener === document.body || opener.matches(':disabled'))) {
        document.querySelector('main')?.focus();
      }
    };
  }, [open]);

  // A pending operation may disable or remove the focused control.
  useLayoutEffect(() => {
    const dialog = ref.current;
    if (dialog && dialog === layers.at(-1) &&
        (!dialog.contains(document.activeElement) || document.activeElement?.matches(':disabled'))) {
      focusInside(dialog);
    }
  });
  return ref;
}
