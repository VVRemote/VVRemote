import { tr } from '@/i18n';
import { useState } from 'react';
import { Plus, Trash2 } from 'lucide-react';
import { Button, Card, Input } from '@/components/ui/Primitives';
import {
  VSP_PERM_CLIPBOARD,
  VSP_PERM_FILE,
  VSP_PERM_INPUT,
  VSP_PERM_MIC_UPLINK,
  VSP_PERM_TERMINAL,
} from '@/generated/vspConstants';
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

export function HostClientsAndAppsPanel() {
  const pairedClients = useWorkbenchStore(s => s.pairedClients);
  const hostApps = useWorkbenchStore(s => s.hostApps);
  const linux = useWorkbenchStore(s => s.hostStatus?.os_family === 'linux');
  const {
    updateClientPermissions,
    revokePairedClient,
    saveHostApp,
    deleteHostApp,
  } = useWorkbenchStore.getState();

  const [newAppName, setNewAppName] = useState('');
  const [newAppCmd, setNewAppCmd] = useState('');
  const [showAppsLibrary, setShowAppsLibrary] = useState(false);

  return (
    <>
      <Card className="p-4 flex flex-col gap-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('access.devices')}</h2>
            <p className="text-xs text-vd-muted">{tr('access.hint')}</p>
          </div>
          <span className="font-mono text-xs text-vd-muted tabular-nums">{tr('access.total')} {pairedClients.length} {tr('access.deviceCount')}</span>
        </div>

        <div className="flex flex-col gap-2.5">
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
                    client.currently_connected ? 'bg-vd-secondary' : 'bg-vd-muted',
                  )}
                />
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <AuthorizedDeviceName device={client} />
                    {client.currently_connected ? (
                      <span className="font-mono text-xs text-vd-secondary">{tr('access.online')}</span>
                    ) : <span className="sr-only">{tr('access.offline')}</span>}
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
                      aria-label={tr('access.permissionFor', label, client.display_name)}
                      aria-pressed={enabled}
                      onClick={() => {
                        const nextMask = enabled
                          ? client.permissions_mask & ~bit
                          : client.permissions_mask | bit;
                        void updateClientPermissions(client.ed25519_pubkey_hex, nextMask);
                      }}
                      className={cn(
                        'inline-flex items-center rounded-full border px-2.5 py-0.5 text-xs font-medium cursor-pointer transition-colors',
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
                  aria-label={tr('access.revoke', client.display_name)}
                  title={tr('access.remove')}
                  onClick={() => void revokePairedClient(client.ed25519_pubkey_hex)}
                  className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] text-vd-muted hover:bg-vd-error/15 hover:text-vd-error cursor-pointer"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </button>
              </div>
            </div>
          ))}
        </div>
      </Card>

      <Card className="p-4 flex flex-col gap-3">
        <div className="flex items-center justify-between gap-2">
          <div>
            <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('access.apps')}{hostApps.length})
            </h2>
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
                    <Button variant="ghost" size="xs" aria-label={tr('access.removeApp', app.name)}
                      title={tr('access.removeApp', app.name)} onClick={() => void deleteHostApp(app.id)}>
                      <Trash2 aria-hidden className="h-3.5 w-3.5 text-vd-error" />
                    </Button>
                  )}
                </div>
              ))}
            </div>

            <form
              className="flex flex-wrap gap-2 pt-1"
              onSubmit={(e) => {
                e.preventDefault();
                if (!newAppName.trim()) return;
                void saveHostApp({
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
              }}
            >
              <Input
                placeholder={tr('access.appHint')}
                aria-label={tr('applications.name')} required
                className="sm:w-52"
                value={newAppName}
                onChange={(e) => setNewAppName(e.target.value)}
              />
              <Input
                placeholder={tr('access.command')}
                aria-label={tr('access.command')}
                className="flex-1 min-w-[180px] font-mono text-xs"
                value={newAppCmd}
                onChange={(e) => setNewAppCmd(e.target.value)}
              />
              <Button type="submit" variant="primary" size="md" disabled={!newAppName.trim()}>
                <Plus className="h-3.5 w-3.5" />{tr('access.add')}</Button>
            </form>
          </>
        )}
      </Card>
    </>
  );
}
