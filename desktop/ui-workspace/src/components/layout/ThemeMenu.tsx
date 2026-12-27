import { useEffect, useId, useRef, useState } from 'react';
import { Check, Monitor, Moon, Sun } from 'lucide-react';
import { Button } from '@/components/ui/Primitives';
import { tr } from '@/i18n';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import type { ThemeChoice } from '@/store/workbenchTypes';

const modes = ['system', 'light', 'dark'] as const;
const icons = { system: Monitor, light: Sun, dark: Moon };
const label = (mode: ThemeChoice) => tr(`nav.${mode}` as const);

export function ThemeMenu() {
  const mode = useWorkbenchStore((s) => s.theme);
  const setMode = useWorkbenchStore((s) => s.setTheme);
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const id = useId();
  const Icon = icons[mode];

  const close = () => {
    setOpen(false);
    root.current?.querySelector('button')?.focus();
  };

  useEffect(() => {
    if (!open) return;
    root.current?.querySelector<HTMLButtonElement>('[aria-checked=true]')?.focus();
    const outside = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener('pointerdown', outside);
    return () => document.removeEventListener('pointerdown', outside);
  }, [open]);

  return (
    <div
      ref={root}
      className="relative"
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOpen(false);
      }}
      onKeyDown={(e) => {
        if (e.key === 'Escape' && open) {
          e.preventDefault();
          close();
          return;
        }
        if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(e.key)) return;
        e.preventDefault();
        if (!open) {
          setOpen(true);
          return;
        }
        const choices = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[role=menuitemradio]'));
        const index = choices.indexOf(e.target as HTMLButtonElement);
        const next = e.key === 'Home' ? 0 : e.key === 'End' ? choices.length - 1 : (index + (e.key === 'ArrowUp' ? -1 : 1) + choices.length) % choices.length;
        choices[next]?.focus();
      }}
    >
      <Button
        variant="outline"
        size="icon"
        aria-label={tr('nav.toggleTheme')}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        aria-description={label(mode)}
        title={tr('nav.themeDescription', label(mode))}
        data-theme-choice={mode}
        onClick={() => setOpen(!open)}
      >
        <Icon aria-hidden className="h-4 w-4" />
      </Button>
      {open && (
        <div id={id} role="menu" aria-label={tr('nav.toggleTheme')} className="absolute right-0 z-50 mt-1.5 min-w-44 rounded-lg border border-vd-border bg-vd-lowest p-1 shadow-lg">
          {modes.map((choice) => {
            const OptionIcon = icons[choice];
            return (
              <button
                key={choice}
                type="button"
                role="menuitemradio"
                aria-checked={choice === mode}
                tabIndex={-1}
                onClick={() => {
                  setMode(choice);
                  close();
                }}
                className="flex h-9 w-full cursor-pointer items-center gap-2.5 whitespace-nowrap rounded-md px-2.5 text-[0.8125rem] text-vd-fg hover:bg-vd-high focus-visible:bg-vd-high aria-checked:text-vd-primary"
              >
                <OptionIcon aria-hidden className="h-4 w-4" />
                {label(choice)}
                {mode === choice && <Check aria-hidden className="ml-auto h-4 w-4" />}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
