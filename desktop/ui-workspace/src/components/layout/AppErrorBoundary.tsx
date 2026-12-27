import { Component, type ErrorInfo, type ReactNode } from 'react';
import { AlertTriangle, RotateCw } from 'lucide-react';
import { tr } from '@/i18n';
import { Button } from '@/components/ui/Primitives';

interface AppErrorBoundaryProps {
  children: ReactNode;
  onReload?: () => void;
}

interface AppErrorBoundaryState {
  error: Error | null;
}

export class AppErrorBoundary extends Component<AppErrorBoundaryProps, AppErrorBoundaryState> {
  state: AppErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: unknown): AppErrorBoundaryState {
    return {
      error: error instanceof Error ? error : new Error(String(error ?? 'Unknown error')),
    };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error('VV Remote UI error boundary caught an exception:', error, info.componentStack);
  }

  private handleReload = () => {
    if (this.props.onReload) {
      this.props.onReload();
      return;
    }
    window.location.reload();
  };

  render() {
    const { error } = this.state;
    if (!error) {
      return this.props.children;
    }

    const detail = error.message?.trim();

    return (
      <div className="flex min-h-screen w-screen items-center justify-center bg-vd-surface p-6 text-vd-fg">
        <div
          role="alert"
          className="w-full max-w-lg rounded-[10px] border border-vd-error/45 bg-vd-low p-6 shadow-md"
        >
          <div className="flex items-start gap-3">
            <span className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-[8px] border border-vd-error/40 bg-vd-error-box text-vd-on-error-box">
              <AlertTriangle className="h-5 w-5" aria-hidden="true" />
            </span>
            <div className="min-w-0 flex-1 space-y-2">
              <h1 className="text-base font-semibold text-vd-fg">{tr('errorBoundary.title')}</h1>
              <p className="text-sm text-vd-muted">{tr('errorBoundary.description')}</p>
            </div>
          </div>

          {detail && (
            <details className="mt-4 rounded-[6px] border border-vd-border bg-vd-high px-3 py-2 text-xs text-vd-muted">
              <summary className="cursor-pointer font-medium text-vd-fg select-none">
                {tr('errorBoundary.diagnosticDetail')}
              </summary>
              <pre className="mt-2 overflow-x-auto whitespace-pre-wrap break-words font-mono text-xs text-vd-muted">
                {detail}
              </pre>
            </details>
          )}

          <div className="mt-5 flex justify-end">
            <Button variant="primary" size="md" onClick={this.handleReload}>
              <RotateCw className="h-4 w-4" aria-hidden="true" />
              {tr('errorBoundary.reload')}
            </Button>
          </div>
        </div>
      </div>
    );
  }
}
