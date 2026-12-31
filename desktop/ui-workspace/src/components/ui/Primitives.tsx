import { tr } from '@/i18n';
import {
  useId,
  type ComponentProps,
  type HTMLAttributes,
  type ReactNode,
  type TextareaHTMLAttributes,
} from 'react';
import { createPortal } from 'react-dom';
import { useModalFocus } from './useModalFocus';
import { X } from 'lucide-react';
import { cn } from '@/lib/utils';

type ButtonVariant = 'primary' | 'secondary' | 'outline' | 'outlineDanger' | 'ghost' | 'danger' | 'amber';
type ButtonSize = 'xs' | 'sm' | 'md' | 'lg' | 'icon' | 'compactIcon';

export function Button({
  variant = 'secondary',
  size = 'md',
  className,
  children,
  ...props
}: ComponentProps<'button'> & { variant?: ButtonVariant; size?: ButtonSize }) {
  const variants: Record<ButtonVariant, string> = {
    primary:
      'bg-vd-primary text-vd-on-primary hover:brightness-108 active:brightness-95 border border-vd-primary font-medium',
    secondary:
      'bg-vd-high text-vd-fg hover:bg-vd-highest border border-vd-outline font-medium',
    outline:
      'bg-vd-container text-vd-fg hover:bg-vd-high border border-vd-outline font-medium',
    outlineDanger:
      'bg-vd-container text-vd-error hover:bg-vd-high border border-vd-outline font-medium',
    ghost:
      'bg-transparent text-vd-muted hover:bg-vd-high hover:text-vd-fg border border-transparent',
    danger:
      'bg-vd-error-box text-vd-on-error-box hover:bg-vd-error hover:text-vd-on-error border border-vd-error font-medium',
    amber:
      'bg-vd-tertiary-box text-vd-on-tertiary-box hover:bg-vd-tertiary hover:text-vd-on-tertiary border border-vd-tertiary font-medium',
  };
  const sizes: Record<ButtonSize, string> = {
    xs: 'h-7 px-2.5 text-xs rounded-[6px] gap-1',
    sm: 'h-8 px-3 text-xs rounded-[6px] gap-1.5',
    md: 'h-9 px-3.5 text-[0.8125rem] rounded-[6px] gap-1.5',
    lg: 'h-10 px-4 text-sm rounded-[8px] gap-2',
    icon: 'h-9 w-9 rounded-[6px]',
    compactIcon: 'h-8 w-8 rounded-[6px]',
  };
  return (
    <button
      type="button"
      className={cn(
        'inline-flex items-center justify-center transition-all duration-120 ease-out cursor-pointer disabled:opacity-45 disabled:pointer-events-none select-none whitespace-nowrap',
        !className?.split(/\s+/).includes('shrink') && 'shrink-0',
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
  size = 'default',
  className,
  children,
}: {
  tone?: BadgeTone;
  size?: 'default' | 'compact';
  className?: string;
  children: ReactNode;
}) {
  const tones: Record<BadgeTone, string> = {
    neutral: 'bg-vd-high text-vd-muted border-vd-border',
    primary: 'bg-vd-primary-box text-vd-on-primary-box border-vd-primary/40',
    sky: 'bg-vd-primary-box text-vd-on-primary-box border-vd-primary/40',
    secondary: 'bg-vd-secondary-box text-vd-on-secondary-box border-vd-secondary/40',
    emerald: 'bg-vd-secondary-box text-vd-on-secondary-box border-vd-secondary/40',
    tertiary: 'bg-vd-tertiary-box text-vd-on-tertiary-box border-vd-tertiary/45',
    amber: 'bg-vd-tertiary-box text-vd-on-tertiary-box border-vd-tertiary/45',
    error: 'bg-vd-error-box text-vd-on-error-box border-vd-error/40',
    rose: 'bg-vd-error-box text-vd-on-error-box border-vd-error/40',
  };
  const paddings = { default: 'px-2.5 py-0.5', compact: 'px-2 py-0' } as const;
  return (
    <span
      className={cn(
        'inline-flex items-center gap-1 rounded-full border text-xs font-medium whitespace-nowrap tabular-nums',
        paddings[size],
        tones[tone],
        className,
      )}
    >
      {children}
    </span>
  );
}

export function Card({
  surfaceClass = 'border-vd-border bg-vd-low text-vd-fg',
  className,
  children,
  ...props
}: HTMLAttributes<HTMLDivElement> & { surfaceClass?: string }) {
  return (
    <div
      className={cn(
        'rounded-[8px] border transition-colors duration-120',
        surfaceClass,
        className,
      )}
      {...props}
    >
      {children}
    </div>
  );
}

// A polite region must exist before a result arrives. Mount urgent failures
// separately so the change is announced even when a modal stays open.
export function LiveNotice({ id, isError, tone = 'secondary', children, className }: {
  id?: string;
  isError?: boolean;
  tone?: 'secondary' | 'muted' | 'primary';
  children?: string;
  className?: string;
}) {
  const tones = {
    secondary: 'text-vd-secondary',
    muted: 'text-vd-muted',
    primary: 'text-vd-primary',
  } as const;
  return (
    <>
      <p id={isError ? undefined : id} role="status"
        className={cn('empty:sr-only break-words text-xs', tones[tone], className)}>
        {!isError && children}
      </p>
      {isError && children && <p id={id} role="alert" className="break-words text-xs text-vd-error">{children}</p>}
    </>
  );
}

export function Input({
  size = 'md',
  textSize,
  surfaceClass = 'bg-vd-lowest text-vd-fg',
  widthClass = 'w-full min-w-[24px]',
  className,
  ...props
}: Omit<ComponentProps<'input'>, 'size'> & {
  size?: 'md' | 'sm';
  textSize?: 'xs' | 'default' | 'sm';
  surfaceClass?: string;
  widthClass?: string;
}) {
  const heights = { md: 'h-9', sm: 'h-8' } as const;
  const textSizes = { xs: 'text-xs', default: 'text-[0.8125rem]', sm: 'text-sm' } as const;
  const resolvedTextSize = textSize ?? (size === 'sm' ? 'xs' : 'default');
  const invalid = Boolean(props['aria-invalid']) && props['aria-invalid'] !== 'false';
  return (
    <input
      className={cn(
        'rounded-[6px] border px-3 placeholder:text-vd-muted placeholder:opacity-100 transition-colors duration-120 focus:ring-1',
        heights[size],
        textSizes[resolvedTextSize],
        widthClass,
        surfaceClass,
        invalid
          ? 'border-vd-error focus:border-vd-error focus:ring-vd-error'
          : 'border-vd-outline focus:border-vd-primary focus:ring-vd-primary',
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
        'min-h-[4.5rem] w-full min-w-[24px] rounded-[6px] border border-vd-outline bg-vd-lowest p-3 text-[0.8125rem] text-vd-fg placeholder:text-vd-muted placeholder:opacity-100 transition-colors duration-120 focus:border-vd-primary focus:ring-1 focus:ring-vd-primary',
        className,
      )}
      {...props}
    />
  );
}

type SwitchNameProps =
  | { ariaLabel: string; 'aria-labelledby'?: never }
  | { ariaLabel?: never; 'aria-labelledby': string };

export function Switch({
  checked,
  onCheckedChange,
  disabled,
  ariaLabel,
  tone = 'secondary',
  ...attrs
}: {
  checked: boolean;
  onCheckedChange: (next: boolean) => void;
  disabled?: boolean;
  tone?: 'primary' | 'secondary';
} & SwitchNameProps &
  Pick<HTMLAttributes<HTMLButtonElement>, 'id' | 'aria-describedby' | 'aria-description'>) {
  const activeTrack =
    tone === 'primary'
      ? 'border-vd-primary bg-vd-primary'
      : 'border-vd-secondary bg-vd-secondary';
  const activeKnob = tone === 'primary' ? 'bg-vd-on-primary' : 'bg-vd-on-secondary';

  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      {...attrs}
      disabled={disabled}
      onClick={() => onCheckedChange(!checked)}
      className={cn(
        'relative inline-flex h-6 w-11 shrink-0 cursor-pointer items-center rounded-full border transition-colors duration-120 ease-out disabled:opacity-45',
        checked ? activeTrack : 'border-vd-outline bg-vd-highest',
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
  size = 'md',
  className,
  ...field
}: {
  value: string;
  options: Array<{ value: string; label: string; disabled?: boolean }>;
  disabled?: boolean;
  onChange: (next: string) => void;
  ariaLabel: string;
  size?: 'md' | 'sm';
  className?: string;
} & Pick<HTMLAttributes<HTMLSelectElement>, 'id' | 'aria-describedby' | 'aria-invalid'>) {
  const sizes = { md: 'h-9 text-[0.8125rem]', sm: 'h-8 text-xs' } as const;
  return (
    <select
      {...field}
      aria-label={ariaLabel}
      value={value}
      title={options.find(opt => opt.value === value)?.label}
      onChange={(e) => onChange(e.target.value)}
      className={cn(
        'min-w-[24px] rounded-[6px] border border-vd-outline bg-vd-lowest px-3 text-vd-fg transition-colors duration-120 focus:border-vd-primary focus:ring-1 focus:ring-vd-primary cursor-pointer',
        sizes[size],
        className,
      )}
    >
      {options.map((opt) => (
        <option key={opt.value} value={opt.value} disabled={opt.disabled} className="bg-vd-low text-vd-fg disabled:text-vd-muted">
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
  descriptionId,
  closeDisabled = false,
  maxWidthClass = 'max-w-md',
}: {
  open: boolean;
  title: string;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  descriptionId?: string;
  closeDisabled?: boolean;
  maxWidthClass?: string;
}) {
  const titleId = useId();
  const dismiss = () => { if (!closeDisabled) onClose(); };
  const dialogRef = useModalFocus(open, dismiss);
  if (!open) return null;
  return createPortal(
    <dialog
      ref={dialogRef}
      aria-modal="true"
      aria-labelledby={titleId}
      aria-describedby={descriptionId}
      className="vd-animate-backdrop fixed inset-0 z-50 m-0 h-full max-h-none w-full max-w-none items-center justify-center bg-black/50 p-4 text-vd-fg backdrop-blur-[2px] open:flex backdrop:bg-transparent"
      onClick={e => { if (e.target === e.currentTarget) dismiss(); }}
      onCancel={e => {
        if (e.target !== e.currentTarget) return;
        e.preventDefault();
        dismiss();
      }}
    >
      <div
        tabIndex={-1}
        className={cn(
          'vd-animate-modal max-h-[88vh] w-full overflow-hidden rounded-[8px] border border-vd-border bg-vd-low p-4 shadow-xl flex flex-col gap-3',
          maxWidthClass,
        )}
      >
        <div className="flex shrink-0 items-center justify-between gap-2">
          <h2 id={titleId} className="font-display text-sm font-semibold text-vd-fg">{title}</h2>
          <button
            type="button"
            aria-label={tr('nav.closeDialog')}
            disabled={closeDisabled}
            onClick={dismiss}
            className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[6px] text-vd-muted transition-colors duration-120 hover:bg-vd-high hover:text-vd-fg cursor-pointer disabled:opacity-45"
          >
            <X aria-hidden className="h-4 w-4" />
          </button>
        </div>
        <div className="vd-scroll min-h-0 flex-1 overflow-y-auto flex flex-col gap-3">{children}</div>
        {footer && <div className="flex shrink-0 flex-wrap items-center justify-end gap-2 pt-1">{footer}</div>}
      </div>
    </dialog>,
    document.body,
  );
}
