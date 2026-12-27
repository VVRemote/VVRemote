import '@xterm/xterm/css/xterm.css';
import { FitAddon } from '@xterm/addon-fit';
import { Terminal as XTerm } from '@xterm/xterm';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { Eraser, PowerOff, RefreshCw, Terminal as TerminalIcon } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Badge, Button, Card } from '@/components/ui/Primitives';
import { tr } from '@/i18n';
import { hasTauriInternals, invokeDesktopCommand } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

export const TERMINAL_DATA_EVENT = 'vvremote://terminal-data';
export const TERMINAL_EXIT_EVENT = 'vvremote://terminal-exit';

interface TerminalDataPayload {
  session_id: string;
  device_id: string;
  data: number[];
}

interface TerminalExitPayload {
  session_id: string;
  device_id: string;
  exit_code?: number | null;
  error?: string | null;
}

type TerminalStatus = 'connecting' | 'connected' | 'disconnected' | 'error';

function resolveTerminalTheme() {
  const isDark =
    typeof document !== 'undefined' && document.documentElement.classList.contains('dark');
  if (isDark) {
    return {
      background: '#0d1117',
      foreground: '#e6edf3',
      cursor: '#58a6ff',
      selectionBackground: 'rgba(88, 166, 255, 0.3)',
    };
  }
  return {
    background: '#f8fafc',
    foreground: '#0f172a',
    cursor: '#2563eb',
    selectionBackground: 'rgba(37, 99, 235, 0.2)',
  };
}

export function DeviceTerminalView() {
  const device = useWorkbenchStore(
    (s) =>
      s.fleet.find((d) => d.device_id === s.deviceSubView.deviceId) ??
      s.fleet.find((d) => d.paired && !d.is_self_host) ??
      null,
  );
  const theme = useWorkbenchStore((s) => s.theme);

  const containerRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<XTerm | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const sessionIdRef = useRef<string | null>(null);

  const [status, setStatus] = useState<TerminalStatus>('connecting');
  const [exitCode, setExitCode] = useState<number | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [dims, setDims] = useState<{ cols: number; rows: number }>({ cols: 80, rows: 24 });
  const [reconnectSeq, setReconnectSeq] = useState(0);

  const deviceId = device?.device_id ?? null;
  const deviceName = device?.display_name ?? '';

  const closeCurrentSession = useCallback(async () => {
    const sid = sessionIdRef.current;
    sessionIdRef.current = null;
    if (sid && hasTauriInternals()) {
      await invokeDesktopCommand('close_remote_terminal', {
        sessionId: sid,
        session_id: sid,
      }).catch(() => {});
    }
  }, []);

  // Update xterm color palette when theme toggles.
  useEffect(() => {
    if (termRef.current) {
      termRef.current.options.theme = resolveTerminalTheme();
    }
  }, [theme]);

  useEffect(() => {
    if (!deviceId || !containerRef.current) return;

    let cancelled = false;
    const unlisteners: UnlistenFn[] = [];
    const term = new XTerm({
      cursorBlink: true,
      fontFamily: 'ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace',
      fontSize: 13,
      lineHeight: 1.25,
      scrollback: 5000,
      theme: resolveTerminalTheme(),
    });
    const fitAddon = new FitAddon();
    term.loadAddon(fitAddon);
    term.open(containerRef.current);
    try {
      fitAddon.fit();
    } catch {
      // jsdom / hidden container fallback
    }
    termRef.current = term;
    fitRef.current = fitAddon;
    const initCols = term.cols || 80;
    const initRows = term.rows || 24;
    setDims({ cols: initCols, rows: initRows });
    setStatus('connecting');
    setExitCode(null);
    setErrorText(null);

    const dataDisposable = term.onData((data) => {
      const sid = sessionIdRef.current;
      if (sid && hasTauriInternals()) {
        void invokeDesktopCommand('write_remote_terminal', {
          sessionId: sid,
          session_id: sid,
          data,
        }).catch(() => {});
      } else if (!hasTauriInternals()) {
        if (data === '\r') {
          term.write('\r\n$ ');
        } else if (data === '\u0003') {
          term.write('^C\r\n$ ');
        } else if (data === '\u007f') {
          term.write('\b \b');
        } else {
          term.write(data);
        }
      }
    });

    const syncResize = () => {
      try {
        fitAddon.fit();
      } catch {
        return;
      }
      const nextCols = term.cols || 80;
      const nextRows = term.rows || 24;
      setDims({ cols: nextCols, rows: nextRows });
      const sid = sessionIdRef.current;
      if (sid && hasTauriInternals()) {
        void invokeDesktopCommand('resize_remote_terminal', {
          sessionId: sid,
          session_id: sid,
          cols: nextCols,
          rows: nextRows,
        }).catch(() => {});
      }
    };

    let observer: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      observer = new ResizeObserver(() => syncResize());
      observer.observe(containerRef.current);
    }

    const startSession = async () => {
      if (!hasTauriInternals()) {
        if (cancelled) return;
        setStatus('connected');
        term.writeln(`\x1b[36m${tr('terminal.demoBanner', deviceName)}\x1b[0m`);
        term.write('$ ');
        term.focus();
        return;
      }

      const unData = await listen<TerminalDataPayload>(TERMINAL_DATA_EVENT, (ev) => {
        if (cancelled || ev.payload.session_id !== sessionIdRef.current) return;
        if (ev.payload.data?.length) {
          term.write(new Uint8Array(ev.payload.data));
        }
      });
      if (cancelled) {
        unData();
        return;
      }
      unlisteners.push(unData);

      const unExit = await listen<TerminalExitPayload>(TERMINAL_EXIT_EVENT, (ev) => {
        if (cancelled || ev.payload.session_id !== sessionIdRef.current) return;
        sessionIdRef.current = null;
        if (ev.payload.error) {
          setErrorText(ev.payload.error);
          setStatus('error');
          term.writeln(`\r\n\x1b[31m[${ev.payload.error}]\x1b[0m`);
        } else {
          const code = ev.payload.exit_code ?? 0;
          setExitCode(code);
          setStatus('disconnected');
          term.writeln(`\r\n\x1b[33m[${tr('terminal.exited', String(code))}]\x1b[0m`);
        }
      });
      if (cancelled) {
        unExit();
        return;
      }
      unlisteners.push(unExit);

      try {
        const res = await invokeDesktopCommand<{ ok?: boolean; session_id: string }>(
          'open_remote_terminal',
          {
            deviceId,
            device_id: deviceId,
            cols: initCols,
            rows: initRows,
          },
        );
        if (cancelled) {
          if (res?.session_id) {
            void invokeDesktopCommand('close_remote_terminal', {
              sessionId: res.session_id,
              session_id: res.session_id,
            }).catch(() => {});
          }
          return;
        }
        sessionIdRef.current = res.session_id;
        setStatus('connected');
        term.focus();
      } catch (err) {
        if (cancelled) return;
        const msg = err instanceof Error ? err.message : String(err);
        setErrorText(msg);
        setStatus('error');
        term.writeln(`\x1b[31m${msg}\x1b[0m`);
      }
    };

    void startSession();

    return () => {
      cancelled = true;
      observer?.disconnect();
      dataDisposable.dispose();
      for (const un of unlisteners) un();
      void closeCurrentSession();
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
  }, [deviceId, deviceName, reconnectSeq, closeCurrentSession]);

  if (!device) {
    return (
      <Card className="p-8 text-center text-xs text-vd-muted">
        {tr('terminal.noDevice')}
      </Card>
    );
  }

  const badgeTone =
    status === 'connected' ? 'emerald' : status === 'connecting' ? 'sky' : status === 'error' ? 'error' : 'amber';
  const statusLabel =
    status === 'connected'
      ? tr('terminal.connected')
      : status === 'connecting'
        ? tr('terminal.connecting')
        : status === 'error'
          ? tr('terminal.error')
          : exitCode !== null
            ? tr('terminal.exited', String(exitCode))
            : tr('terminal.disconnected');

  return (
    <Card className="flex flex-col overflow-hidden">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-vd-border bg-vd-low px-4 py-2.5">
        <div className="flex min-w-0 items-center gap-2.5">
          <TerminalIcon className="h-4 w-4 shrink-0 text-vd-primary" />
          <span className="truncate font-mono text-xs font-medium text-vd-fg">
            {device.display_name}
          </span>
          <Badge tone={badgeTone}>{statusLabel}</Badge>
          <span className="font-mono text-xs text-vd-muted tabular-nums">
            {dims.cols}×{dims.rows}
          </span>
        </div>
        <div className="flex items-center gap-1.5">
          <Button
            variant="outline"
            size="xs"
            onClick={() => termRef.current?.clear()}
          >
            <Eraser className="h-3.5 w-3.5" />
            {tr('terminal.clear')}
          </Button>
          {status === 'connected' ? (
            <Button
              variant="outline"
              size="xs"
              onClick={() => {
                void closeCurrentSession().then(() => setStatus('disconnected'));
              }}
            >
              <PowerOff className="h-3.5 w-3.5" />
              {tr('terminal.disconnect')}
            </Button>
          ) : (
            <Button
              variant="primary"
              size="xs"
              onClick={() => setReconnectSeq((n) => n + 1)}
            >
              <RefreshCw className="h-3.5 w-3.5" />
              {tr('terminal.reconnect')}
            </Button>
          )}
        </div>
      </div>

      {errorText && (
        <div
          role="alert"
          className="border-b border-vd-error/30 bg-vd-error-box/40 px-4 py-2 text-xs text-vd-error"
        >
          {errorText}
        </div>
      )}

      <div
        ref={containerRef}
        data-testid="remote-terminal-viewport"
        className="h-[68vh] min-h-[380px] w-full p-2"
      />
    </Card>
  );
}
