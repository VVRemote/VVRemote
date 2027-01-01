import { tr } from '@/i18n';
import { RemovalDialog } from '@/components/ui/RemovalDialog';
import { useState } from 'react';
import { Plus, Trash2 } from 'lucide-react';
import { Button, Card, Input, LiveNotice } from '@/components/ui/Primitives';
import {
  VSP_PERM_CLIPBOARD,
  VSP_PERM_FILE,
  VSP_PERM_INPUT,
  VSP_PERM_MIC_UPLINK,
  VSP_PERM_TERMINAL,
} from '@/generated/vspConstants';
import { type HostAppEntry, type PairedClientRecord } from '@/lib/tauriBridge';
import { cn, formatEd25519Fingerprint } from '@/lib/utils';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { AuthorizedDeviceName, DeviceLastAccess } from './AuthorizedDeviceName';

const PERM_PILLS: Array<{ bit: number; readonly label: string }> = [
  { bit: VSP_PERM_INPUT, get label() { return tr('access.input'); } },
  { bit: VSP_PERM_CLIPBOARD, get label() { return tr('access.clipboard'); } },
  { bit: VSP_PERM_FILE, get label() { return tr('transfer.heading'); } },
  { bit: VSP_PERM_MIC_UPLINK, get label() { return tr('access.voice'); } },
  { bit: VSP_PERM_TERMINAL, get label() { return tr('access.terminal'); } },
];

type PendingHostAction =
  | { kind: 'revokeClient'; client: PairedClientRecord }
  | { kind: 'deleteApp'; app: HostAppEntry };

export function HostClientsAndAppsPanel() {
  const pairedClients = useWorkbenchStore(s => s.pairedClients);
  const waiting = useWorkbenchStore(s => s.hostStatus?.ipc_connected === false || s.hostStatus?.clients_ready === false);
  const hostApps = useWorkbenchStore(s => s.hostApps);
  const linux = useWorkbenchStore(s => s.hostStatus?.os_family === 'linux');
  const hostMutationPending = useWorkbenchStore(s => s.hostMutationPending);
  const {
    updateClientPermissions,
    revokePairedClient,
    saveHostApp,
    deleteHostApp,
  } = useWorkbenchStore.getState();

  const [newAppName, setNewAppName] = useState('');
  const [newAppCmd, setNewAppCmd] = useState('');
  const [showAppsLibrary, setShowAppsLibrary] = useState(false);
  const [clientError, setClientError] = useState<string | null>(null);
  const [appError, setAppError] = useState<string | null>(null);
  const [pendingAction, openPendingAction] = useState<PendingHostAction | null>(null);

  const activeClient = pendingAction?.kind === 'revokeClient'
    ? pairedClients.find((c) => c.ed25519_pubkey_hex === pendingAction.client.ed25519_pubkey_hex) ?? pendingAction.client
    : null;
  const activeApp = pendingAction?.kind === 'deleteApp'
    ? hostApps.find((a) => a.id === pendingAction.app.id) ?? pendingAction.app
    : null;

  return (
    <>
      <Card className="p-4 flex flex-col gap-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('access.devices')}</h2>
            <p className="text-xs text-vd-muted">{tr('access.hint')}</p>
          </div>
          <span className="font-mono text-xs text-vd-muted tabular-nums">
            {waiting ? tr('access.refreshingDevices')
              : pairedClients.length === 1 ? tr('access.deviceTotalOne') : tr('access.deviceTotal', pairedClients.length)}
          </span>
        </div>

        <fieldset disabled={waiting} className="flex min-w-0 flex-col gap-2.5 disabled:opacity-60">
          {pairedClients.map((client) => (
            <div
              key={client.ed25519_pubkey_hex}
              className="rounded-[6px] border border-vd-border bg-vd-container p-3 flex flex-wrap items-center justify-between gap-3"
            >
              <div className="flex items-center gap-3 min-w-0">
                <span
                  aria-hidden
                  className={cn(
                    'h-2.5 w-2.5 shrink-0 rounded-full',
                    !waiting && client.currently_connected ? 'bg-vd-secondary' : 'bg-vd-muted',
                  )}
                />
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <AuthorizedDeviceName device={client} />
                    {!waiting && client.currently_connected ? (
                      <span className="font-mono text-xs text-vd-secondary">{tr('access.online')}</span>
                    ) : !waiting && <span className="sr-only">{tr('access.offline')}</span>}
                  </div>
                  <p className="truncate font-mono text-xs text-vd-muted tabular-nums">{tr('access.id')} {formatEd25519Fingerprint(client.ed25519_pubkey_hex)}
                  </p>
                  <DeviceLastAccess seconds={client.last_seen_unix_sec} />
                </div>
              </div>

              <div className="flex flex-wrap items-center gap-1.5">
                {PERM_PILLS.map(({ bit, label }) => {
                  const enabled = (client.permissions_mask & bit) !== 0;
                  return (
                    <button
                      key={bit}
                      type="button"
                      disabled={Boolean(hostMutationPending[`perm:${client.ed25519_pubkey_hex}`])}
                      aria-label={tr('access.permissionFor', label, client.display_name)}
                      aria-pressed={enabled}
                      onClick={async () => {
                        setClientError(null);
                        const nextMask = enabled
                          ? client.permissions_mask & ~bit
                          : client.permissions_mask | bit;
                        try {
                          await updateClientPermissions(client.ed25519_pubkey_hex, nextMask);
                        } catch {
                          setClientError(
                            useWorkbenchStore.getState().hostMutationError ?? tr('host.serviceStopped'),
                          );
                        }
                      }}
                      className={cn(
                        'inline-flex items-center rounded-full border px-2.5 py-0.5 text-xs font-medium cursor-pointer transition-colors disabled:opacity-50 disabled:cursor-not-allowed',
                        enabled
                          ? 'border-vd-primary bg-vd-primary-box text-vd-on-primary-box'
                          : 'border-vd-outline bg-vd-high text-vd-muted',
                      )}
                    >
                      {label}
                      {!enabled && tr('access.off')}
                    </button>
                  );
                })}
                <button
                  type="button"
                  aria-haspopup="dialog"
                  disabled={Boolean(hostMutationPending['revoke:' + client.ed25519_pubkey_hex] ||
                    hostMutationPending['perm:' + client.ed25519_pubkey_hex])}
                  aria-label={tr('access.revoke', client.display_name)}
                  title={tr('access.remove')}
                  onClick={() => {
                    setClientError(null);
                    openPendingAction({ kind: 'revokeClient', client });
                  }}
                  className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] text-vd-muted hover:bg-vd-error/15 hover:text-vd-error cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </button>
              </div>
            </div>
          ))}
        </fieldset>
        <LiveNotice isError>{clientError ?? undefined}</LiveNotice>
      </Card>

      <Card className="p-4 flex flex-col gap-3">
        <div className="flex items-center justify-between gap-2">
          <div>
            <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('access.apps', hostApps.length)}</h2>
            <p className="text-xs text-vd-muted">{tr('access.launchAllowed')}</p>
          </div>
          <Button
            variant="secondary"
            size="xs"
            aria-expanded={showAppsLibrary}
            onClick={() => setShowAppsLibrary(!showAppsLibrary)}
          >
            {showAppsLibrary ? tr('access.collapse') : tr('access.manage')}
          </Button>
        </div>

        {showAppsLibrary && (
          <>
            <div className="grid gap-2.5 sm:grid-cols-2">
              {hostApps.map((app) => (
                <div
                  key={app.id}
                  className="flex items-center justify-between rounded-[6px] border border-vd-border bg-vd-container px-3 py-2"
                >
                  <div className="min-w-0">
                    <p className="truncate text-xs font-semibold text-vd-fg">{app.name}</p>
                    <p className="truncate font-mono text-xs text-vd-muted">
                      {app.cmd || tr('access.desktop')}
                    </p>
                  </div>
                  {app.id !== 'desktop-main' && (
                    <Button variant="ghost" size="xs" aria-haspopup="dialog" aria-label={tr('access.removeApp', app.name)}
                      title={tr('access.removeApp', app.name)}
                      disabled={Boolean(hostMutationPending['deleteApp:' + app.id])}
                      onClick={() => {
                        setAppError(null);
                        openPendingAction({ kind: 'deleteApp', app });
                      }}>
                      <Trash2 aria-hidden className="h-3.5 w-3.5 text-vd-error" />
                    </Button>
                  )}
                </div>
              ))}
            </div>

            <form
              className="flex flex-wrap gap-2 pt-1"
              onSubmit={async (e) => {
                e.preventDefault();
                if (!newAppName.trim() || hostMutationPending.saveApp) return;
                setAppError(null);
                try {
                  await saveHostApp({
                    id: `app-${Date.now()}`,
                    name: newAppName.trim(),
                    cmd: newAppCmd.trim(),
                    working_dir: '',
                    image_path: 'app',
                    allow_virtual_display: !linux,
                    force_hdr10: false,
                  });
                  setNewAppName('');
                  setNewAppCmd('');
                } catch {
                  setAppError(
                    useWorkbenchStore.getState().hostMutationError ?? tr('host.serviceStopped'),
                  );
                }
              }}
            >
              <Input
                placeholder={tr('access.appHint')}
                aria-label={tr('applications.name')} required
                className="sm:w-52"
                disabled={Boolean(hostMutationPending.saveApp)}
                value={newAppName}
                onChange={(e) => setNewAppName(e.target.value)}
              />
              <Input
                placeholder={tr('access.command')}
                aria-label={tr('access.command')}
                textSize="xs"
                widthClass="flex-1 min-w-[180px]"
                className="font-mono"
                disabled={Boolean(hostMutationPending.saveApp)}
                value={newAppCmd}
                onChange={(e) => setNewAppCmd(e.target.value)}
              />
              <Button
                type="submit"
                variant="primary"
                size="md"
                disabled={!newAppName.trim() || Boolean(hostMutationPending.saveApp)}
              >
                <Plus className="h-3.5 w-3.5" />
                {hostMutationPending.saveApp ? tr('network.saving') : tr('access.add')}
              </Button>
            </form>
            <LiveNotice isError>{appError ?? undefined}</LiveNotice>
          </>
        )}
      </Card>

      {activeClient && (
        <RemovalDialog
          title={tr('access.revokeConfirmTitle')}
          message={tr('access.revokeConfirmBody', activeClient.display_name)}
          detail={formatEd25519Fingerprint(activeClient.ed25519_pubkey_hex)}
          warning={activeClient.currently_connected ? tr('access.revokeConnectedWarning') : undefined}
          action={tr('access.revokeConfirmAction')}
          error={tr('access.revokeFailed')}
          onClose={() => openPendingAction(null)}
          onConfirm={() => revokePairedClient(activeClient.ed25519_pubkey_hex)}
        />
      )}
      {activeApp && (
        <RemovalDialog
          title={tr('access.removeAppConfirmTitle')}
          message={tr('access.removeAppConfirmBody', activeApp.name)}
          detail={activeApp.cmd}
          action={tr('access.removeAppConfirmAction')}
          error={tr('access.removeAppFailed')}
          onClose={() => openPendingAction(null)}
          onConfirm={() => deleteHostApp(activeApp.id)}
        />
      )}
    </>
  );
}
