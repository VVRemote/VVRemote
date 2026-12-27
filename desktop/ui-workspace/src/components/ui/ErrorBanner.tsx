import { tr } from '@/i18n';
import type { DisplayError } from '@/lib/uiErrors';
import { cn } from '@/lib/utils';

export function ErrorBanner({
  id,
  error,
  compact = false,
  announce = true,
  className,
}: {
  id?: string;
  error: DisplayError | null | undefined;
  compact?: boolean;
  announce?: boolean;
  className?: string;
}) {
  if (!error || !error.message) return null;
  const hasDetails = Boolean(error.code || error.technicalDetail);
  return (
    <div
      id={id}
      role={announce ? 'alert' : undefined}
      className={cn(
        'text-xs text-vd-error',
        compact
          ? 'space-y-1'
          : 'rounded-[6px] border border-vd-error/35 bg-vd-error/8 px-3 py-2 space-y-1.5',
        className,
      )}
    >
      <p className="break-words font-medium">{error.message}</p>
      {hasDetails && (
        <details className="text-[0.75rem] text-vd-muted">
          <summary className="cursor-pointer select-none font-medium text-vd-muted hover:text-vd-fg">
            {tr('errors.technicalDetails')}
          </summary>
          <div className="mt-1.5 space-y-1 rounded-[4px] border border-vd-border/70 bg-vd-lowest p-2 font-mono text-[0.7rem] text-vd-fg">
            {error.code && (
              <div className="break-all text-vd-muted">{tr('errors.errorCode', error.code)}</div>
            )}
            {error.technicalDetail && (
              <pre className="m-0 whitespace-pre-wrap break-all font-mono">{error.technicalDetail}</pre>
            )}
          </div>
        </details>
      )}
    </div>
  );
}
