import { tr } from '@/i18n';
import {
  useEffect,
  useRef,
  type ButtonHTMLAttributes,
  type HTMLAttributes,
  type InputHTMLAttributes,
  type ReactNode,
  type TextareaHTMLAttributes,
} from 'react';
import { X } from 'lucide-react';
import { cn } from '@/lib/utils';

type ButtonVariant = 'primary' | 'secondary' | 'outline' | 'ghost' | 'danger' | 'amber';
type ButtonSize = 'xs' | 'sm' | 'md' | 'lg' | 'icon';

export function Button({
  variant = 'secondary',
  size = 'md',
  className,
  children,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: ButtonVariant; size?: ButtonSize }) {
  const variants: Record<ButtonVariant, string> = {
    primary:
      'bg-vd-primary text-vd-on-primary hover:brightness-108 active:brightness-95 border border-vd-primary/50 font-medium',
    secondary:
      'bg-vd-high text-vd-fg hover:bg-vd-highest border border-vd-border font-medium',
    outline:
      'bg-vd-container text-vd-fg hover:bg-vd-high border border-vd-border font-medium',
    ghost:
      'bg-transparent text-vd-muted hover:bg-vd-high hover:text-vd-fg border border-transparent',
    danger:
      'bg-vd-error/15 text-vd-error hover:bg-vd-error hover:text-vd-on-error border border-vd-error/40 font-medium',
    amber:
      'bg-vd-tertiary/15 text-vd-tertiary hover:bg-vd-tertiary hover:text-vd-on-tertiary border border-vd-tertiary/45 font-medium',
  };
  const sizes: Record<ButtonSize, string> = {
    xs: 'h-7 px-2.5 text-xs rounded-[6px] gap-1',
    sm: 'h-8 px-3 text-xs rounded-[6px] gap-1.5',
    md: 'h-9 px-3.5 text-[0.8125rem] rounded-[6px] gap-1.5',
    lg: 'h-10 px-4 text-sm rounded-[8px] gap-2',
    icon: 'h-9 w-9 rounded-[6px] shrink-0',
  };
  return (
    <button
      type="button"
      className={cn(
        'inline-flex items-center justify-center transition-all duration-120 ease-out cursor-pointer disabled:opacity-45 disabled:pointer-events-none select-none whitespace-nowrap',
        variants[variant],
        sizes[size],
        className,
      )}
      {...props}
    >
      {children}
    </button>
  );
}

export type BadgeTone =
  | 'neutral'
  | 'primary'
  | 'secondary'
  | 'tertiary'
  | 'error'
  | 'sky'
  | 'emerald'
  | 'amber'
  | 'rose';

export function Badge({
  tone = 'neutral',
  className,
  children,
}: {
  tone?: BadgeTone;
  className?: string;
  children: ReactNode;
}) {
  const tones: Record<BadgeTone, string> = {
    neutral: 'bg-vd-high text-vd-muted border-vd-border',
    primary: 'bg-vd-primary/15 text-vd-primary border-vd-primary/40',
    sky: 'bg-vd-primary/15 text-vd-primary border-vd-primary/40',
    secondary: 'bg-vd-secondary/15 text-vd-secondary border-vd-secondary/40',
    emerald: 'bg-vd-secondary/15 text-vd-secondary border-vd-secondary/40',
    tertiary: 'bg-vd-tertiary/15 text-vd-tertiary border-vd-tertiary/45',
    amber: 'bg-vd-tertiary/15 text-vd-tertiary border-vd-tertiary/45',
    error: 'bg-vd-error/15 text-vd-error border-vd-error/40',
    rose: 'bg-vd-error/15 text-vd-error border-vd-error/40',
  };
  return (
    <span
      className={cn(
        'inline-flex items-center gap-1 rounded-full border px-2.5 py-0.5 text-xs font-medium whitespace-nowrap tabular-nums',
        tones[tone],
        className,
      )}
    >
      {children}
    </span>
  );
}

export function Card({ className, children, ...props }: HTMLAttributes<HTMLDivElement>) {
  return (
    <div
      className={cn(
        'rounded-[8px] border border-vd-border bg-vd-low text-vd-fg transition-colors duration-120',
        className,
      )}
      {...props}
    >
      {children}
    </div>
  );
}

export function Input({ className, ...props }: InputHTMLAttributes<HTMLInputElement>) {
  return (
    <input
      className={cn(
        'h-9 w-full min-w-0 rounded-[6px] border border-vd-border bg-vd-lowest px-3 text-[0.8125rem] text-vd-fg placeholder:text-vd-muted/75 transition-colors duration-120 focus:border-vd-primary focus:ring-1 focus:ring-vd-primary focus:outline-none',
        className,
      )}
      {...props}
    />
  );
}

export function Textarea({ className, ...props }: TextareaHTMLAttributes<HTMLTextAreaElement>) {
  return (
    <textarea
      className={cn(
        'min-h-[4.5rem] w-full min-w-0 rounded-[6px] border border-vd-border bg-vd-lowest p-3 text-[0.8125rem] text-vd-fg placeholder:text-vd-muted/75 transition-colors duration-120 focus:border-vd-primary focus:ring-1 focus:ring-vd-primary focus:outline-none',
        className,
      )}
      {...props}
    />
  );
}

export function Switch({
  checked,
  onCheckedChange,
  disabled,
  ariaLabel,
  tone = 'secondary',
}: {
  checked: boolean;
  onCheckedChange: (next: boolean) => void;
  disabled?: boolean;
  ariaLabel?: string;
  tone?: 'primary' | 'secondary';
}) {
  const activeTrack =
    tone === 'primary'
      ? 'border-vd-primary/50 bg-vd-primary'
      : 'border-vd-secondary/50 bg-vd-secondary';
  const activeKnob = tone === 'primary' ? 'bg-vd-on-primary' : 'bg-vd-on-secondary';

  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      onClick={() => onCheckedChange(!checked)}
      className={cn(
        'relative inline-flex h-6 w-11 shrink-0 cursor-pointer items-center rounded-full border transition-colors duration-120 ease-out disabled:opacity-45',
        checked ? activeTrack : 'border-vd-border bg-vd-highest',
      )}
    >
      <span
        className={cn(
          'inline-block h-4 w-4 transform rounded-full transition-transform duration-120 ease-out',
          checked ? cn('translate-x-5.5', activeKnob) : 'translate-x-1 bg-vd-muted',
        )}
      />
    </button>
  );
}

export function SelectField({
  value,
  options,
  onChange,
  ariaLabel,
  className,
}: {
  value: string;
  options: Array<{ value: string; label: string }>;
  onChange: (next: string) => void;
  ariaLabel?: string;
  className?: string;
}) {
  return (
    <select
      aria-label={ariaLabel}
      value={value}
      onChange={(e) => onChange(e.target.value)}
      className={cn(
        'h-9 min-w-0 rounded-[6px] border border-vd-border bg-vd-lowest px-3 text-[0.8125rem] text-vd-fg transition-colors duration-120 focus:border-vd-primary focus:ring-1 focus:ring-vd-primary focus:outline-none cursor-pointer',
        className,
      )}
    >
      {options.map((opt) => (
        <option key={opt.value} value={opt.value} className="bg-vd-low text-vd-fg">
          {opt.label}
        </option>
      ))}
    </select>
  );
}

export function ModalDialog({
  open,
  title,
  onClose,
  children,
  footer,
  maxWidthClass = 'max-w-md',
}: {
  open: boolean;
  title: string;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  maxWidthClass?: string;
}) {
  const panelRef = useRef<HTMLDivElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!open || typeof window === 'undefined') return;
    const prevActive = document.activeElement instanceof HTMLElement ? document.activeElement : null;

    const firstInput = panelRef.current?.querySelector<HTMLElement>(
      'input:not([disabled]), textarea:not([disabled]), select:not([disabled])',
    );
    if (firstInput) {
      firstInput.focus();
    } else {
      panelRef.current?.focus();
    }

    const handleKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        ev.stopPropagation();
        onCloseRef.current();
        return;
      }
      if (ev.key === 'Tab' && panelRef.current) {
        const focusables = Array.from(
          panelRef.current.querySelectorAll<HTMLElement>(
            'button:not([disabled]), input:not([disabled]), textarea:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])',
          ),
        );
        if (focusables.length === 0) {
          ev.preventDefault();
          return;
        }
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        const active = document.activeElement;
        if (ev.shiftKey && (active === first || !panelRef.current.contains(active))) {
          ev.preventDefault();
          last.focus();
        } else if (!ev.shiftKey && (active === last || !panelRef.current.contains(active))) {
          ev.preventDefault();
          first.focus();
        }
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => {
      window.removeEventListener('keydown', handleKeyDown);
      prevActive?.focus?.();
    };
  }, [open]);

  if (!open) return null;
  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={title}
      className="vd-animate-backdrop fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-[2px]"
      onClick={onClose}
    >
      <div
        ref={panelRef}
        tabIndex={-1}
        className={cn(
          'vd-animate-modal vd-scroll max-h-[88vh] w-full overflow-y-auto rounded-[8px] border border-vd-border bg-vd-low p-4 shadow-xl flex flex-col gap-3 focus:outline-none',
          maxWidthClass,
        )}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between gap-2">
          <h3 className="font-display text-sm font-semibold text-vd-fg">{title}</h3>
          <button
            type="button"
            aria-label={tr('nav.closeDialog')}
            onClick={onClose}
            className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] text-vd-muted transition-colors duration-120 hover:bg-vd-high hover:text-vd-fg cursor-pointer"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
        <div className="flex flex-col gap-3">{children}</div>
        {footer && <div className="flex items-center justify-end gap-2 pt-1">{footer}</div>}
      </div>
    </div>
  );
}
