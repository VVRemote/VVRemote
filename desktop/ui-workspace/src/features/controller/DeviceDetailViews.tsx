import { tr, useI18n } from '@/i18n';
import { matchesDevice } from '@/store/stageSessions';
import { useStageLaunches } from '@/store/useStageLaunches';
import { useEffect, useMemo, useState } from 'react';
import { Box, Code2, Film, Gamepad2, Loader2, Monitor, Play, Plus, Search, Terminal } from 'lucide-react';
import { Button, Card, Input, LiveNotice, ModalDialog } from '@/components/ui/Primitives';
import { hasTauriInternals, invokeDesktopCommand, type RemoteAppTile } from '@/lib/tauriBridge';
import { useActiveVisibility } from '@/store/useRuntimeSync';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { retainSnapshot } from '@/store/refresh';

type AppCatalog = { apps: RemoteAppTile[]; running_app_id: number };
const loading = new Map<string, Promise<AppCatalog>>();

function readApps(deviceId: string, pin: string, endpoint: string) {
  // A quick return to the same device can reuse an outstanding query.
  const key = JSON.stringify([deviceId, pin, endpoint]);
  const pending = loading.get(key);
  if (pending) return pending;
  const result = invokeDesktopCommand<AppCatalog>('refresh_device_apps', { deviceId })
    .finally(() => loading.delete(key));
  loading.set(key, result);
  return result;
}

interface RichRemoteAppCard {
  appId: number;
  title: string;
  subtitle: string;
  statusNote: string;
  activeRunning?: boolean;
  kind: 'desktop' | '3d' | 'video' | 'code' | 'terminal' | 'game';
}

function getAppMetadataCatalog(): Record<
  string,
  { subtitle: string; statusNote: string; kind: RichRemoteAppCard['kind']; activeRunning?: boolean }
> {
  return {
    'Blender 4.3': {
      subtitle: tr('applications.blenderDescription'),
      statusNote: tr('applications.dedicatedReady'),
      kind: '3d',
    },
    'Unreal Engine 5.5': {
      subtitle: tr('applications.unrealDescription'),
      statusNote: tr('applications.fullscreen'),
      kind: '3d',
    },
    'DaVinci Resolve Studio': {
      subtitle: tr('applications.resolveDescription'),
      statusNote: tr('applications.chroma444'),
      kind: 'video',
    },
    'Final Cut Pro': {
      subtitle: tr('applications.finalCutDescription'),
      statusNote: tr('applications.edr'),
      kind: 'video',
    },
    'VS Code': {
      subtitle: tr('applications.codeDescription'),
      statusNote: tr('applications.lowLatency'),
      kind: 'code',
    },
    'Xcode 16': {
      subtitle: tr('applications.xcodeDescription'),
      statusNote: tr('applications.hidpi'),
      kind: 'code',
    },
    'Windows Terminal': {
      subtitle: tr('applications.windowsTerminalDescription'),
      statusNote: tr('applications.shellReady'),
      kind: 'terminal',
    },
    'Terminal (zsh)': {
      subtitle: tr('applications.macTerminalDescription'),
      statusNote: tr('applications.shellReady'),
      kind: 'terminal',
    },
    [tr('demo.konsole')]: {
      subtitle: tr('applications.konsoleDescription'),
      statusNote: tr('applications.shellReady'),
      kind: 'terminal',
    },
    [tr('demo.steam')]: {
      subtitle: tr('applications.gameDescription'),
      statusNote: tr('applications.gamepadPriority'),
      kind: 'game',
    },
  };
}

function mapCategoryToKind(category: string): RichRemoteAppCard['kind'] {
  switch (category.toLowerCase()) {
    case 'desktop':
      return 'desktop';
    case 'video':
      return 'video';
    case 'code':
      return 'code';
    case 'terminal':
      return 'terminal';
    case 'game':
      return 'game';
    default:
      return '3d';
  }
}

function mapTileToCard(
  tile: RemoteAppTile,
  _osFamily: string,
  runningAppId?: number,
): RichRemoteAppCard {
  const kind = mapCategoryToKind(tile.category);
  const isRunning = runningAppId === tile.app_id;
  if (kind === 'desktop' || tile.app_id === 1) {
    return {
      appId: tile.app_id,
      title: tile.app_id === 1 ? tr('applications.desktop') : (tile.title || tr('applications.desktop')),
      subtitle: tr('applications.desktopImage'),
      statusNote: isRunning ? tr('applications.running') : tr('applications.ready'),
      activeRunning: isRunning,
      kind: 'desktop',
    };
  }
  const metadataCatalog = getAppMetadataCatalog();
  const preset = Object.hasOwn(metadataCatalog, tile.title) ? metadataCatalog[tile.title] : undefined;
  if (preset) {
    return {
      appId: tile.app_id,
      title: tile.title,
      subtitle: preset.subtitle,
      statusNote: isRunning ? tr('applications.running') : tr('applications.ready'),
      activeRunning: isRunning,
      kind: preset.kind,
    };
  }
  return {
    appId: tile.app_id,
    title: tile.title,
    subtitle: tile.cmd?.trim() || tr('applications.remoteApps'),
    statusNote: isRunning ? tr('applications.running') : tr('applications.ready'),
    activeRunning: isRunning,
    kind,
  };
}

function AppKindIcon({ kind }: { kind: RichRemoteAppCard['kind'] }) {
  if (kind === 'video') {
    return (
      <div className="flex h-11 w-11 shrink-0 items-center justify-center rounded-[6px] border border-vd-secondary/35 bg-vd-secondary/12 text-vd-secondary">
        <Film className="h-5 w-5" />
      </div>
    );
  }
  if (kind === 'terminal' || kind === 'game') {
    return (
      <div className="flex h-11 w-11 shrink-0 items-center justify-center rounded-[6px] border border-vd-border bg-vd-high text-vd-fg">
        {kind === 'terminal' ? <Terminal className="h-5 w-5" /> : <Gamepad2 className="h-5 w-5" />}
      </div>
    );
  }
  return (
    <div className="flex h-11 w-11 shrink-0 items-center justify-center rounded-[6px] border border-vd-primary/35 bg-vd-primary/12 text-vd-primary">
      {kind === 'code' ? (
        <Code2 className="h-5 w-5" />
      ) : kind === 'desktop' ? (
        <Monitor className="h-5 w-5" />
      ) : (
        <Box className="h-5 w-5" />
      )}
    </div>
  );
}

export function DeviceAppListView() {
  const { locale } = useI18n();
  const device = useWorkbenchStore(s => s.fleet.find(d => d.device_id === s.deviceSubView.deviceId));
  const customAppsByHost = useWorkbenchStore(s => s.customAppsByHost);
  const runningAppIds = useWorkbenchStore(s => s.runningAppIds);
  const launchingSession = useStageLaunches().find(l => device && matchesDevice(device, l.pinnedEd25519Hex));
  const { connectToRemoteDevice, addCustomRemoteApp, syncDeviceCatalog } = useWorkbenchStore.getState();
  const uiActive = useActiveVisibility();
  const deviceId = device?.device_id;
  const pin = device?.ed25519_pubkey_hex;
  const [catalog, setCatalog] = useState<AppCatalog & { pin: string }>();
  const [syncFailed, setSyncFailed] = useState(false);
  useEffect(() => {
    if (!uiActive || !deviceId || !pin || !device?.paired || !hasTauriInternals()) return;
    let disposed = false;
    let timer: number;
    const refresh = async () => {
      try {
        const result = await readApps(deviceId, pin, device.endpoint);
        if (!disposed) {
          setCatalog(previous => retainSnapshot(previous, { ...result, pin }));
          syncDeviceCatalog(deviceId, pin, result.apps, result.running_app_id);
          setSyncFailed(false);
        }
      } catch { if (!disposed) setSyncFailed(true); }
      if (!disposed) timer = window.setTimeout(refresh, 5000);
    };
    timer = window.setTimeout(refresh, 150);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [uiActive, deviceId, pin, device?.paired, device?.endpoint, syncDeviceCatalog]);

  const [query, setQuery] = useState('');
  const [customModalOpen, setCustomModalOpen] = useState(false);
  const [customName, setCustomName] = useState('');
  const [customDesc, setCustomDesc] = useState('');
  const [customSubmitting, setCustomSubmitting] = useState(false);
  const [customError, setCustomError] = useState<string | null>(null);

  const allApps = useMemo(() => {
    if (!device) return [];
    const current = catalog?.pin === device.ed25519_pubkey_hex ? catalog : undefined;
    const baseTiles: RemoteAppTile[] = current?.apps ?? device.apps ?? [];
    const hasDesktop = baseTiles.some((t) => t.app_id === 1 || t.category === 'desktop');
    const normalizedTiles = hasDesktop
      ? baseTiles
      : [
          { app_id: 1, title: tr('applications.desktop'), category: 'desktop', supports_hdr10: device.hdr10_capable },
          ...baseTiles,
        ];
    const hostCustom: RichRemoteAppCard[] = (customAppsByHost[device.device_id] ?? []).map((entry) => ({
      appId: entry.appId,
      title: entry.title,
      subtitle: entry.cmd || tr('applications.customLauncher'),
      statusNote: tr('applications.separateProcess'),
      kind: 'code',
    }));
    const runningId = current?.running_app_id ?? runningAppIds[device.device_id];
    const merged: RichRemoteAppCard[] = [
      ...normalizedTiles.map((t) => mapTileToCard(t, device.os_family, runningId)),
      ...hostCustom.filter(item => !baseTiles.some(t => t.app_id === item.appId)),
    ];
    const q = query.trim().toLowerCase();
    if (!q) return merged;
    return merged.filter(
      (a) => a.title.toLowerCase().includes(q) || a.subtitle.toLowerCase().includes(q),
    );
  }, [device, query, customAppsByHost, runningAppIds, catalog, locale]);

  if (!device) return null;

  const cmdPlaceholder =
    device.os_family === 'macos'
      ? tr('applications.macPath')
      : device.os_family === 'linux'
        ? tr('applications.linuxPath')
        : tr('applications.windowsPath');

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        {syncFailed && <span role="status" className="text-xs text-vd-muted">{tr('applications.syncRetry')}</span>}
        <label className="relative flex-1 min-w-[220px] max-w-md">
          <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-vd-muted" />
          <Input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={tr('applications.search')}
            aria-label={tr('applications.search')}
            className="pl-9"
          />
        </label>
        <Button variant="secondary" size="md" onClick={() => { setCustomError(null); setCustomModalOpen(true); }}>
          <Plus className="h-4 w-4" />{tr('applications.addCustom')}</Button>
      </div>

      <section
        aria-label={tr('applications.available')}
        className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3 items-stretch"
      >
        {allApps.map((app) => (
          <Card
            key={`${app.appId}-${app.title}`}
            surfaceClass={
              app.kind === 'desktop'
                ? 'border-vd-primary/45 bg-vd-low text-vd-fg'
                : 'border-vd-border bg-vd-low text-vd-fg'
            }
            className={
              app.kind === 'desktop'
                ? 'p-4 flex flex-col justify-between gap-4 hover:border-vd-primary'
                : 'p-4 flex flex-col justify-between gap-4 hover:border-vd-outline'
            }
          >
            <div className="flex items-start justify-between gap-3">
              <div className="flex items-center gap-3 min-w-0">
                <AppKindIcon kind={app.kind} />
                <div className="min-w-0">
                  <h2 className="truncate font-display text-sm font-semibold text-vd-fg">
                    {app.title}
                  </h2>
                  <p className="truncate text-xs text-vd-muted">{app.subtitle}</p>
                </div>
              </div>
              {app.kind === 'desktop' && (
                <span className="shrink-0 text-xs font-medium text-vd-primary">{tr('applications.mainDisplay')}</span>
              )}
            </div>

            <div className="flex items-center justify-between gap-2 border-t border-vd-border pt-3">
              <span
                className={
                  app.activeRunning
                    ? 'font-mono text-xs text-vd-secondary tabular-nums'
                    : 'font-mono text-xs text-vd-muted tabular-nums'
                }
              >
                {app.statusNote}
              </span>
              <Button
                variant={app.kind === 'desktop' ? 'primary' : 'secondary'}
                aria-label={app.kind === 'desktop' ? undefined : tr('applications.launchNamed', app.title)}
                size="sm"
                disabled={Boolean(launchingSession)}
                onClick={() => void connectToRemoteDevice(device, app.appId)}
              >
                {launchingSession && launchingSession.appId === app.appId ? (
                  <><Loader2 className="h-3.5 w-3.5 animate-spin" />{tr('connection.connecting')}</>
                ) : (
                  <>
                    <Play className="h-3.5 w-3.5" />
                    {app.kind === 'desktop' ? tr('applications.enterDesktop') : tr('applications.launch')}
                  </>
                )}
              </Button>
            </div>
          </Card>
        ))}
      </section>

      <ModalDialog
        open={customModalOpen}
        title={tr('applications.addRemote')}
        onClose={() => { setCustomError(null); setCustomModalOpen(false); }}
        footer={
          <>
            <Button variant="outline" size="sm" disabled={customSubmitting} onClick={() => { setCustomError(null); setCustomModalOpen(false); }}>{tr('stream.cancel')}</Button>
            <Button
              variant="primary"
              size="sm"
              disabled={!customName.trim() || customSubmitting}
              onClick={async () => {
                if (!customName.trim() || customSubmitting) return;
                setCustomError(null);
                setCustomSubmitting(true);
                try {
                  await addCustomRemoteApp(device.device_id, device.ed25519_pubkey_hex, customName.trim(), customDesc.trim());
                  setCustomName('');
                  setCustomDesc('');
                  setCustomModalOpen(false);
                } catch {
                  setCustomError(tr('stream.saveFailure', tr('errors.network')));
                } finally {
                  setCustomSubmitting(false);
                }
              }}
            >{customSubmitting ? tr('network.saving') : tr('applications.add')}</Button>
          </>
        }
      >
        <label className="flex flex-col gap-1">
          <span className="text-xs text-vd-muted">{tr('applications.name')}</span>
          <Input
            value={customName}
            required
            onChange={(e) => setCustomName(e.target.value)}
            placeholder={tr('applications.example')}
          />
        </label>
        <label className="flex flex-col gap-1">
          <span className="text-xs text-vd-muted">{tr('applications.path')}</span>
          <Input
            value={customDesc}
            onChange={(e) => setCustomDesc(e.target.value)}
            placeholder={cmdPlaceholder}
            textSize="xs"
            className="font-mono"
          />
        </label>
        <LiveNotice isError>{customError ?? undefined}</LiveNotice>
      </ModalDialog>
    </div>
  );
}
