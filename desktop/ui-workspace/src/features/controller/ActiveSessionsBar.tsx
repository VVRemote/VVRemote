import { tr } from '@/i18n';
import { matchesDevice } from '@/store/stageSessions';
import { Eye, Layers, Power } from 'lucide-react';
import { Badge, Button, Card, Switch } from '@/components/ui/Primitives';
import type { FleetDeviceCard, StageSessionEntry } from '@/lib/tauriBridge';

export function ActiveSessionsBar({
  sessions,
  fleet,
  keepWorkbenchOpen,
  savingKeepOpen,
  onToggleKeepOpen,
  onFocus,
  onDisconnect,
}: {
  sessions: StageSessionEntry[];
  fleet: FleetDeviceCard[];
  keepWorkbenchOpen: boolean;
  savingKeepOpen: boolean;
  onToggleKeepOpen: (keep: boolean) => void;
  onFocus: (sessionId: string) => void;
  onDisconnect: (sessionId: string) => void;
}) {
  const resolveLabel = (session: StageSessionEntry) => {
    const host = fleet.find(d => matchesDevice(d, session.host_pubkey_hex));
    return host?.display_name || session.target_endpoint;
  };
  return (
    <Card className="p-3.5 flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2 min-w-0">
          <Layers className="h-4 w-4 shrink-0 text-vd-primary" />
          <div className="min-w-0">
            <span className="block text-xs font-semibold text-vd-fg">
              {tr('connection.keepWorkbenchOpen')}
            </span>
            <span className="block text-xs text-vd-muted">
              {tr('connection.keepWorkbenchOpenHint')}
            </span>
          </div>
        </div>
        <div className="flex items-center gap-3">
          {sessions.length > 0 && (
            <Badge tone="emerald">
              <span className="h-1.5 w-1.5 rounded-full bg-vd-secondary" />
              {tr('connection.activeSessions', sessions.length)}
            </Badge>
          )}
          <Switch
            ariaLabel={tr('connection.keepWorkbenchOpen')}
            tone="primary"
            checked={keepWorkbenchOpen}
            disabled={savingKeepOpen}
            onCheckedChange={onToggleKeepOpen}
          />
        </div>
      </div>

      {sessions.length > 0 && (
        <div className="flex flex-wrap items-center gap-2 border-t border-vd-border/60 pt-2.5">
          {sessions.map((session) => {
            const label = resolveLabel(session);
            return (
              <div
                key={session.session_id}
                data-testid={`active-session-${session.session_id}`}
                className="inline-flex max-w-full flex-wrap items-center gap-2 rounded-[6px] border border-vd-primary/35 bg-vd-container px-2.5 py-1.5 text-xs"
              >
                <span className="h-2 w-2 rounded-full bg-vd-secondary" />
                <span className="truncate font-medium text-vd-fg">{label}</span>
                {session.target_endpoint !== label && <span className="truncate font-mono text-vd-muted tabular-nums">{session.target_endpoint}</span>}
                <Button
                  variant="outline"
                  size="xs"
                  aria-label={`${tr('connection.focusSession')} · ${label}`}
                  onClick={() => onFocus(session.session_id)}
                >
                  <Eye className="h-3 w-3" />
                  {tr('connection.focusSession')}
                </Button>
                <Button
                  variant="danger"
                  size="xs"
                  aria-label={`${tr('connection.disconnectSession')} · ${label}`}
                  onClick={() => onDisconnect(session.session_id)}
                >
                  <Power className="h-3 w-3" />
                  {tr('connection.disconnectSession')}
                </Button>
              </div>
            );
          })}
        </div>
      )}
    </Card>
  );
}
