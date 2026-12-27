import { JoinMeshNetworkModal } from '@/features/network/JoinMeshNetworkModal';
import { DEFAULT_EASYTIER_BOOTSTRAP_PEER } from '@/generated/vspConstants';
import { renderUiText, tr, useI18n, type UiText } from '@/i18n';
import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { RefreshCw, RotateCcw, Save, Search, ShieldAlert } from 'lucide-react';
import { Badge, Button, Card, Input, SelectField, Switch } from '@/components/ui/Primitives';
import {
  getVibepolloDesktopSettingsCatalog,
  type DesktopSettingCategory,
  type DesktopSettingField,
  type HostCapturableWindow,
  type HostWindowListResponse,
} from '@/features/host/vibepolloSettingsCatalog';
import { invokeDesktopCommand } from '@/lib/tauriBridge';
import { cn } from '@/lib/utils';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

// Filter the source of both the category list and search results to settings
// that the Mac host actually consumes.
const macHostKeys = new Set([
  'max_bitrate', 'stream_audio', 'vsp_quic_port', 'vsp_zero_tax_dynamic_fec',
  'easytier_enabled', 'easytier_network_name', 'easytier_listener_port', 'easytier_peers', 'sunshine_name',
]);

function buildSettingsCatalog(mac: boolean): DesktopSettingCategory[] {
  const base = getVibepolloDesktopSettingsCatalog();
  if (!mac) return base;
  return base.map((category) => ({
    ...category,
    groups: category.groups.map((group) => ({
      ...group,
      fields: group.fields.filter((field) => macHostKeys.has(field.key))
        .map(field => field.key === 'max_bitrate' ? { ...field, max: 250000 } : field),
    })).filter(group => group.fields.length),
  })).filter(category => category.groups.length);
}

export function HostAdvancedCatalogPanel() {
  const { locale } = useI18n();
  const id = useId();
  const hostConfig = useWorkbenchStore(s => s.hostConfig);
  const dirtyConfigPatch = useWorkbenchStore(s => s.dirtyConfigPatch);
  const mac = useWorkbenchStore(s => s.hostStatus?.os_family === 'macos');
  const { stageConfigField, resetDirtyConfig, commitConfigPatch } = useWorkbenchStore.getState();
  const catalog = useMemo(() => buildSettingsCatalog(mac), [mac, locale]);
  const [selectedCategory, setActiveCatId] = useState<DesktopSettingCategory['id']>('display');
  const activeCatId = catalog.some(c => c.id === selectedCategory) ? selectedCategory : catalog[0].id;
  const [meshOpen, setMeshOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [numberDrafts, setNumberDrafts] = useState<Record<string, string>>({});
  const [rangeErrors, setRangeErrors] = useState<Record<string, UiText>>({});
  const [capturableWindows, setCapturableWindows] = useState<HostCapturableWindow[]>([]);
  const [loadingWindows, setLoadingWindows] = useState(false);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const effectiveValue = (key: string): unknown =>
    key in dirtyConfigPatch ? dirtyConfigPatch[key] : hostConfig[key];

  const windowModeActive = String(effectiveValue('capture_target_mode') ?? 'monitor') === 'window';

  const refreshCapturableWindows = useCallback(async () => {
    if (!mountedRef.current) return;
    setLoadingWindows(true);
    try {
      const res = await invokeDesktopCommand<HostWindowListResponse>('host_list_windows');
      if (mountedRef.current) {
        setCapturableWindows(Array.isArray(res?.windows) ? res.windows : []);
      }
    } catch {
      if (mountedRef.current) setCapturableWindows([]);
    } finally {
      if (mountedRef.current) setLoadingWindows(false);
    }
  }, []);

  useEffect(() => {
    if (!mac && activeCatId === 'display' && windowModeActive) {
      void refreshCapturableWindows();
    }
  }, [mac, activeCatId, windowModeActive, refreshCapturableWindows]);

  const dirtyCount = Object.keys(dirtyConfigPatch).length;
  const hasRangeError = Object.keys(rangeErrors).length > 0;

  const visibleGroups = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) {
      const cat = catalog.find((c) => c.id === activeCatId);
      if (!cat) return [];
      if (windowModeActive) return cat.groups;
      return cat.groups.map((grp) =>
        grp.id === 'sec-display-window'
          ? { ...grp, fields: grp.fields.filter((f) => f.key === 'capture_target_mode') }
          : grp,
      );
    }
    return catalog.flatMap((cat) =>
      cat.groups
        .map((grp) => ({
          ...grp,
          fields: grp.fields.filter(
            (f) =>
              f.label.toLowerCase().includes(q) ||
              f.description.toLowerCase().includes(q) ||
              f.key.toLowerCase().includes(q) ||
              f.keywords.toLowerCase().includes(q),
          ),
        }))
        .filter((grp) => grp.fields.length > 0),
    );
  }, [catalog, activeCatId, searchQuery, windowModeActive]);

  const handleNumberChange = (field: DesktopSettingField, raw: string) => {
    setNumberDrafts((prev) => ({ ...prev, [field.key]: raw }));
    const trimmed = raw.trim();
    if (!trimmed || Number.isNaN(Number(trimmed))) {
      setRangeErrors((prev) => ({ ...prev, [field.key]: { id: 'advanced.invalidNumber' } }));
      return;
    }
    const num = Number(trimmed);
    if (field.min !== undefined && num < field.min) {
      setRangeErrors((prev) => ({ ...prev, [field.key]: { id: 'advanced.minimum', args: [field.min] } }));
      return;
    }
    if (field.max !== undefined && num > field.max) {
      setRangeErrors((prev) => ({ ...prev, [field.key]: { id: 'advanced.maximum', args: [field.max] } }));
      return;
    }
    setRangeErrors((prev) => {
      const next = { ...prev };
      delete next[field.key];
      return next;
    });
    stageConfigField(field.key, num);
  };

  const renderControl = (field: DesktopSettingField) => {
    const val = effectiveValue(field.key);
    const hint = `${id}-hint-${field.key}`;
    if (field.key === 'easytier_peers') {
      return <Button variant="outline" size="sm" aria-describedby={hint} onClick={() => setMeshOpen(true)}>{tr('join.manageServers')}</Button>;
    }
    if (field.key === 'capture_window_hwnd') {
      const currentHwnd = Number(val ?? 0) || 0;
      const options = [
        { value: '0', label: tr('display.windowMatchByTitle') },
        ...capturableWindows.map((w) => ({
          value: String(w.hwnd),
          label: `${w.title}${w.process_name ? ` (${w.process_name})` : ''} · ${w.width}×${w.height}`,
        })),
      ];
      if (currentHwnd > 0 && !capturableWindows.some((w) => w.hwnd === currentHwnd)) {
        const title = String(effectiveValue('capture_window_title') ?? '').trim();
        options.push({
          value: String(currentHwnd),
          label: title ? `${title} (0x${currentHwnd.toString(16).toUpperCase()})` : `0x${currentHwnd.toString(16).toUpperCase()}`,
        });
      }
      return (
        <div className="flex w-full sm:w-auto flex-wrap items-center justify-end gap-2">
          <SelectField
            ariaLabel={field.label}
            aria-describedby={hint}
            className="w-full sm:w-64"
            value={String(currentHwnd)}
            options={options}
            onChange={(next) => {
              const hwnd = Number(next) || 0;
              stageConfigField('capture_window_hwnd', hwnd);
              const matched = capturableWindows.find((w) => w.hwnd === hwnd);
              if (matched) {
                stageConfigField('capture_window_title', matched.title);
              }
            }}
          />
          <Button
            variant="outline"
            size="sm"
            disabled={loadingWindows}
            onClick={() => void refreshCapturableWindows()}
          >
            <RefreshCw className={cn('h-3.5 w-3.5', loadingWindows && 'animate-spin')} />
            {tr('display.windowRefresh')}
          </Button>
        </div>
      );
    }
    switch (field.kind) {
      case 'boolean':
        return (
          <Switch
            ariaLabel={field.label}
            aria-describedby={hint}
            checked={Boolean(val)}
            onCheckedChange={(next) => stageConfigField(field.key, next)}
          />
        );
      case 'select':
        return (
          <SelectField
            ariaLabel={field.label}
            aria-describedby={hint}
            className="w-full sm:w-56"
            value={String(val ?? field.options?.[0]?.value ?? '')}
            options={field.options ?? []}
            onChange={(next) => stageConfigField(field.key, next)}
          />
        );
      case 'number': {
        const displayVal =
          field.key in numberDrafts ? numberDrafts[field.key] : String(val ?? field.min ?? 0);
        const err = rangeErrors[field.key];
        const errorId = `${id}-error-${field.key}`;
        return (
          <div className="flex flex-col items-end gap-1">
            <Input
              aria-label={field.label}
              aria-invalid={!!err}
              aria-describedby={err ? `${errorId} ${hint}` : hint}
              type="number"
              min={field.min}
              max={field.max}
              step={field.step ?? 1}
              className={cn(
                'w-full sm:w-36 font-mono text-right tabular-nums',
                err && 'border-vd-error focus:border-vd-error focus:ring-vd-error',
              )}
              value={displayVal}
              onChange={(e) => handleNumberChange(field, e.target.value)}
            />
            {err && <span id={errorId} role="alert" className="text-xs text-vd-error">{renderUiText(err)}</span>}
          </div>
        );
      }
      case 'text':
        return (
          <Input
            aria-label={field.label}
            aria-describedby={hint}
            className={cn('w-full sm:w-64', field.monospace && 'font-mono text-xs')}
            value={String(val ?? '')}
            onChange={(e) => stageConfigField(field.key, e.target.value)}
          />
        );
    }
  };

  return (
    <Card className="p-4 flex flex-col gap-3.5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('advanced.hostSettings')}</h2>
          <p className="text-xs text-vd-muted">{tr('advanced.summary')}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <span role="status" className="empty:sr-only">
            {dirtyCount > 0 && <Badge tone="tertiary">{tr('advanced.unsaved', dirtyCount)}</Badge>}
          </span>
          <Button
            variant="outline"
            size="sm"
            disabled={dirtyCount === 0 && !hasRangeError}
            onClick={() => {
              setNumberDrafts({});
              setRangeErrors({});
              resetDirtyConfig();
            }}
          >
            <RotateCcw className="h-3.5 w-3.5" />{tr('advanced.undo')}</Button>
          <Button
            variant="primary"
            size="sm"
            disabled={dirtyCount === 0 || hasRangeError}
            onClick={() => {
              setNumberDrafts({});
              void commitConfigPatch();
            }}
          >
            <Save className="h-3.5 w-3.5" />{tr('advanced.save')}</Button>
        </div>
      </div>

      <div className="relative">
        <Search className="pointer-events-none absolute top-1/2 left-3 h-4 w-4 -translate-y-1/2 text-vd-muted" />
        <Input
          placeholder={tr('advanced.search')}
          aria-label={tr('advanced.search')}
          className="pl-9"
          value={searchQuery}
          onChange={(e) => setSearchQuery(e.target.value)}
        />
      </div>

      {!searchQuery.trim() && (
        <div className="flex flex-wrap gap-1.5">
          {catalog.map((cat) => (
            <button
              key={cat.id}
              type="button"
              aria-pressed={activeCatId === cat.id}
              onClick={() => setActiveCatId(cat.id)}
              className={cn(
                'rounded-[6px] border px-3 py-1.5 text-xs font-medium transition-colors cursor-pointer',
                activeCatId === cat.id
                  ? 'border-vd-primary bg-vd-primary-box text-vd-on-primary-box'
                  : 'border-transparent bg-vd-container text-vd-muted hover:bg-vd-high hover:text-vd-fg',
              )}
            >
              {cat.label}
            </button>
          ))}
        </div>
      )}

      <div className="flex flex-col gap-3">
        {visibleGroups.map((group) => (
          <div
            key={group.id}
            className="rounded-[6px] border border-vd-border bg-vd-container p-3.5 flex flex-col gap-2.5"
          >
            <div className="border-b border-vd-border/70 pb-2">
              <h3 className="text-xs font-semibold text-vd-fg">{group.title}</h3>
              {(!mac || group.id === 'sec-net-easytier') &&
                <p className="text-xs text-vd-muted">{group.subtitle}</p>}
            </div>
            <div className="divide-y divide-vd-border/50">
              {group.fields.map((field) => {
                const isDirty = field.key in dirtyConfigPatch;
                return (
                  <div
                    key={field.key}
                    className="flex flex-col sm:flex-row sm:items-center justify-between gap-2.5 py-2.5 first:pt-1 last:pb-1"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="text-xs font-medium text-vd-fg">{field.label}</span>
                        <code className="break-all font-mono text-xs text-vd-muted">{field.key}</code>
                        {field.highRisk && (
                          <Badge tone="error">
                            <ShieldAlert className="h-3 w-3" />{tr('advanced.elevated')}</Badge>
                        )}
                        {isDirty && <Badge tone="tertiary">{tr('advanced.modified')}</Badge>}
                      </div>
                      <p id={`${id}-hint-${field.key}`} className="mt-0.5 text-xs text-vd-muted">{field.description}</p>
                    </div>
                    <div className="shrink-0 w-full sm:w-auto">{renderControl(field)}</div>
                  </div>
                );
              })}
            </div>
          </div>
        ))}
        <p role="status" className="p-4 text-center text-xs text-vd-muted empty:sr-only">
          {visibleGroups.length === 0 && tr('advanced.noResults')}
        </p>
      </div>
      <JoinMeshNetworkModal
        open={meshOpen}
        onClose={() => setMeshOpen(false)}
        initialMeshName={String(effectiveValue('easytier_network_name') ?? '')}
        initialPeers={String(effectiveValue('easytier_peers') ?? DEFAULT_EASYTIER_BOOTSTRAP_PEER)}
      />
    </Card>
  );
}
