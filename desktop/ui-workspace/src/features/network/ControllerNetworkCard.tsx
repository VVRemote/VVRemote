import { tr } from '@/i18n';
import { useEffect, useId, useState } from 'react';
import { AlertTriangle, Cable, CheckCircle2, SlidersHorizontal } from 'lucide-react';
import { Button, Card, Input, ModalDialog, SelectField, Switch } from '@/components/ui/Primitives';
import { invokeDesktopCommand } from '@/lib/tauriBridge';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';
import { useActiveVisibility } from '@/store/useRuntimeSync';
import {
  isTcpOrWsPeerUri, normalizeProxyAddress, proxyExample, streamLabel, webLabels,
  type NetworkPreferences, type NetworkSnapshot, type StreamRoute, type WebRoute,
} from '@/lib/networkPreferences';

import { isOfficial, loadServers } from './MeshServers';

const describeError = (e: unknown) => e instanceof Error ? e.message : String(e);
type Operation = 'test' | 'save';
type NetworkField = 'adapter' | 'stream' | 'web';

export function ControllerNetworkCard() {
  const natDiagnostics = useWorkbenchStore(s => s.natDiagnostics);
  const hostConfig = useWorkbenchStore(s => s.hostConfig);
  const uiActive = useActiveVisibility();
  const snapshot = useWorkbenchStore(s => s.controllerNetwork);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState('');
  const [saved, setSaved] = useState(false);

  const [applyingFallback, setApplyingFallback] = useState(false);

  const configuredServers = loadServers(hostConfig, String(hostConfig.easytier_peers ?? ''));
  const hasTcpWsRelay = hostConfig.easytier_transport_policy !== 'strict_p2p' &&
    hostConfig.easytier_p2p_only !== true && hostConfig.easytier_enable_relay !== false && configuredServers.some(
    (srv) => srv.enabled && srv.allowRelay && !isOfficial(srv.uri) && isTcpOrWsPeerUri(srv.uri),
  );
  const tcpWsFallbackActive =
    hostConfig.easytier_transport_policy === 'force_relay' &&
    hostConfig.easytier_relay_transport_mode === 'tcp_ws_only';
  const showUdpBlockedBanner = Boolean(natDiagnostics?.fallback_recommended);

  async function enableTcpWsFallback() {
    if (!hasTcpWsRelay || hostConfig.easytier_transport_policy === 'strict_p2p' ||
        hostConfig.easytier_p2p_only === true || hostConfig.easytier_enable_relay === false) return;
    setError('');
    setApplyingFallback(true);
    try {
      await useWorkbenchStore.getState().commitScopedConfigPatch({
        easytier_transport_policy: 'force_relay',
        easytier_relay_transport_mode: 'tcp_ws_only',
        easytier_need_p2p: false,
        easytier_sym_hole_punching: false,
        easytier_p2p_only: false,
        easytier_enable_relay: true,
      });
      setSaved(true);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setApplyingFallback(false);
    }
  }

  async function refresh() {
    setError('');
    try {
      await useWorkbenchStore.getState().refreshControllerAdapterSnapshot();
    } catch (e) { setError(describeError(e)); }
  }

  useEffect(() => {
    if (snapshot) setError('');
    else if (uiActive) void refresh();
  }, [snapshot, uiActive]);

  return (
    <Card className="flex flex-wrap items-center justify-between gap-3 p-4">
      <div className="flex min-w-0 flex-1 items-start gap-3">
        <Cable className="mt-0.5 h-4 w-4 shrink-0 text-vd-primary" />
        <div className="min-w-0 space-y-1">
          <h2 className="flex flex-wrap items-center gap-2 font-display text-sm font-semibold">{tr('network.adapter')}{saved && <span role="status" className="inline-flex items-center gap-1 text-xs font-normal text-vd-secondary">
              <CheckCircle2 className="h-3.5 w-3.5" />{tr('network.saved')}</span>}
          </h2>
          {snapshot && <p className="text-xs leading-5 text-vd-muted">
            {tr('network.routeSummary', streamLabel(snapshot), webLabels[snapshot.preferences.web.mode],
              tr(snapshot.preferences.background_checks ? 'network.enabled' : 'network.disabled'))}
          </p>}
          {showUdpBlockedBanner && (
            <div role="status" className="mt-2 flex flex-wrap items-center justify-between gap-2 rounded-[6px] border border-vd-tertiary/40 bg-vd-container px-3 py-2 text-xs">
              <div className="flex items-start gap-2 min-w-0">
                <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-vd-tertiary" aria-hidden />
                <div className="min-w-0">
                  <p className="font-medium text-vd-fg">{tr('network.udpBlockedTitle')}</p>
                  <p className="text-vd-muted">
                    {tcpWsFallbackActive
                      ? tr('network.udpBlockedActive')
                      : hasTcpWsRelay
                        ? tr('network.udpBlockedReady')
                        : tr('network.udpBlockedNoRelay')}
                  </p>
                </div>
              </div>
              {!tcpWsFallbackActive && hasTcpWsRelay && (
                <Button
                  size="sm"
                  variant="primary"
                  disabled={applyingFallback}
                  onClick={() => void enableTcpWsFallback()}
                >
                  {tr('network.enableTcpWsFallback')}
                </Button>
              )}
            </div>
          )}
          {snapshot?.web_restart && <p className="text-xs text-vd-tertiary">{tr('network.restartHint')}</p>}
          {error && <p role="alert" className="text-xs text-vd-error">{error}</p>}
        </div>
      </div>
      <Button variant="outline" size="sm" onClick={() => {
        if (!snapshot) { void refresh(); return; }
        setSaved(false);
        setOpen(true);
      }} disabled={!snapshot && !error}>
        <SlidersHorizontal className="h-3.5 w-3.5" />{error ? tr('network.retry') : tr('network.settings')}
      </Button>
      {open && snapshot && <NetworkEditor snapshot={snapshot} onClose={() => setOpen(false)}
        onSaved={(next) => {
          useWorkbenchStore.setState({
            controllerNetwork: next,
            prewarmEnabled: Boolean(next.preferences.background_checks),
          });
          setOpen(false);
          setSaved(true);
          void useWorkbenchStore.getState().refreshControllerNetwork(next.preferences.background_checks);
        }} />}
    </Card>
  );
}

function NetworkEditor({ snapshot, onClose, onSaved }: {
  snapshot: NetworkSnapshot;
  onClose: () => void;
  onSaved: (next: NetworkSnapshot) => void;
}) {
  const { stream, web, background_checks, allow_overlay_adapters } = snapshot.preferences;
  const [allowOverlay, setAllowOverlay] = useState(Boolean(allow_overlay_adapters));
  const adapters = snapshot.adapters.filter(
    (adapter) => !adapter.virtual_adapter || (allowOverlay && Boolean(adapter.overlay_adapter)),
  );
  const virtual = snapshot.adapters.filter(
    (adapter) => adapter.virtual_adapter && !(allowOverlay && Boolean(adapter.overlay_adapter)),
  );
  const [mode, setMode] = useState(stream.mode);
  const [nic, setNic] = useState(String(stream.mode === 'direct' ? stream.interface_index : adapters[0]?.index ?? ''));
  const [server, setServer] = useState(stream.mode === 'socks5' ? stream.server : '');
  const [bypass, setBypass] = useState(stream.mode === 'socks5' ? stream.bypass_private : true);
  const [webMode, setWebMode] = useState(web.mode);
  const [webServer, setWebServer] = useState('server' in web ? web.server : '');
  const [prewarm, setPrewarm] = useState(background_checks);
  const [busy, setBusy] = useState<Operation | null>(null);
  const [result, setResult] = useState('');
  const [error, setError] = useState('');
  const [invalid, setInvalid] = useState<NetworkField>();
  const id = useId();
  const proxyWeb = webMode === 'http' || webMode === 'socks5';
  const allowP2p = mode !== 'socks5';

  useEffect(() => {
    if (invalid) document.getElementById(`${id}-${invalid}`)?.focus();
  }, [id, invalid]);

  function fieldProps(field: NetworkField) {
    const inputId = `${id}-${field}`;
    return {
      id: inputId,
      'aria-invalid': invalid === field,
      'aria-describedby': invalid === field ? `${id}-error ${inputId}-hint` : `${inputId}-hint`,
    };
  }

  function resetResult() { setResult(''); setError(''); setInvalid(undefined); }

  function proxyAddress(field: 'stream' | 'web', raw: string) {
    try { return normalizeProxyAddress(raw); }
    catch (e) { setInvalid(field); throw e; }
  }

  function config(): NetworkPreferences {
    let route: StreamRoute = { mode: 'system' };
    if (mode === 'direct') {
      if (!adapters.some((a) => String(a.index) === nic)) {
        setInvalid('adapter');
        throw new Error(tr('network.chooseAdapter'));
      }
      route = { mode, interface_index: Number(nic) };
    } else if (mode === 'socks5') {
      route = { mode, server: proxyAddress('stream', server), bypass_private: bypass };
    }
    const web: WebRoute = webMode === 'http' || webMode === 'socks5'
      ? { mode: webMode, server: proxyAddress('web', webServer) } : { mode: webMode };
    return {
      stream: route,
      web,
      background_checks: allowP2p && prewarm,
      allow_overlay_adapters: mode === 'direct' && allowOverlay,
    };
  }

  async function run(action: Operation) {
    resetResult();
    setBusy(action);
    try {
      const preferences = config();
      if (action === 'test') {
        setResult(await invokeDesktopCommand<string>('test_controller_network', { preferences }));
      } else {
        onSaved(await invokeDesktopCommand<NetworkSnapshot>('save_controller_network', { preferences }));
      }
    } catch (e) { setError(describeError(e)); }
    finally { setBusy(null); }
  }

  return (
    <ModalDialog open title={tr('network.settings')} maxWidthClass="max-w-lg" closeDisabled={!!busy} onClose={onClose}
      footer={<>
        <Button className="mr-auto" size="sm" variant="secondary" disabled={!!busy || (mode === 'system' && !proxyWeb)}
          onClick={() => void run('test')}>{busy === 'test' ? tr('network.testing') : tr('network.test')}</Button>
        <Button size="sm" variant="ghost" disabled={!!busy} onClick={onClose}>{tr('stream.cancel')}</Button>
        <Button size="sm" variant="primary" disabled={!!busy} onClick={() => void run('save')}>
          {busy === 'save' ? tr('network.saving') : tr('network.save')}
        </Button>
      </>}>
      <fieldset disabled={!!busy} className="min-w-0 space-y-4 text-[0.8125rem]" onChange={resetResult}>
        <div className="space-y-2">
          <label className="grid gap-1.5 font-medium">{tr('network.streamRoute')}<SelectField value={mode} ariaLabel={tr('network.streamRoute')} onChange={(v) => setMode(v as StreamRoute['mode'])}
              options={[
                { value: 'system', label: tr('network.systemRoute') },
                { value: 'direct', label: tr('network.direct') },
                { value: 'socks5', label: tr('network.socks') },
              ]} />
          </label>
          {mode === 'system' && <p className="text-xs leading-5 text-vd-muted">{tr('network.autoHint')}{virtual.length > 0 && ` ${tr('network.virtualDetected', virtual.map((a) => a.name).join(', '))}`}
          </p>}
          {mode === 'direct' && <>
            <label htmlFor={`${id}-adapter`} className="block text-xs">{tr('network.directAdapter')}</label>
            <SelectField {...fieldProps('adapter')} ariaLabel={tr('network.directAdapter')} value={nic} className="w-full" onChange={setNic}
              options={[
                ...(!adapters.some((a) => String(a.index) === nic) ? [{ value: nic, label: tr('network.unavailable') }] : []),
                ...adapters.map((a) => ({ value: String(a.index), label: a.name })),
              ]} />
            <p id={`${id}-adapter-hint`} className="text-xs leading-5 text-vd-muted">{tr('network.adapterHint')}</p>
            <div className="flex items-center justify-between gap-3 pt-1">
              <div>
                <span>{tr('network.allowOverlay')}</span>
                <p id={`${id}-overlay`} className="mt-1 text-xs leading-5 text-vd-muted">{tr('network.allowOverlayHint')}</p>
              </div>
              <Switch
                checked={allowOverlay}
                ariaLabel={tr('network.allowOverlay')}
                aria-describedby={`${id}-overlay`}
                onCheckedChange={(v) => {
                  setAllowOverlay(v);
                  if (!v) {
                    const physical = snapshot.adapters.filter((adapter) => !adapter.virtual_adapter);
                    if (!physical.some((adapter) => String(adapter.index) === nic)) {
                      setNic(String(physical[0]?.index ?? ''));
                    }
                  }
                  resetResult();
                }}
              />
            </div>
          </>}
          {mode === 'socks5' && <>
            <label htmlFor={`${id}-stream`} className="block text-xs">{tr('network.streamProxy')}</label>
            <Input {...fieldProps('stream')} required autoComplete="off" placeholder={proxyExample} value={server}
              onChange={(event) => setServer(event.target.value)} />
            <p id={`${id}-stream-hint`} className="text-xs leading-5 text-vd-muted">{tr('network.socksHint')}</p>
            <div className="flex items-center justify-between gap-3">
              <div>{tr('network.bypassLan')}<p id={`${id}-bypass`} className="mt-1 text-xs text-vd-muted">{tr('network.bypassHint')}</p></div>
              <Switch checked={bypass} ariaLabel={tr('network.bypassLan')} aria-describedby={`${id}-bypass`}
                onCheckedChange={(v) => { setBypass(v); resetResult(); }} />
            </div>
          </>}
        </div>
        <div className="flex items-center justify-between gap-4 border-y border-vd-border py-3">
          <div><span className="font-medium">{tr('network.prewarm')}</span>
            <p id={`${id}-prewarm`} className="mt-1 text-xs leading-5 text-vd-muted">{allowP2p
              ? tr('network.prewarmHint')
              : tr('network.prewarmPaused')}</p>
          </div>
          <Switch ariaLabel={tr('network.prewarm')} aria-describedby={`${id}-prewarm`} disabled={!allowP2p} checked={allowP2p && prewarm}
            onCheckedChange={(v) => { setPrewarm(v); resetResult(); }} />
        </div>
        <div className="space-y-2">
          <label className="grid gap-1.5 font-medium">{tr('network.browser')}<SelectField value={webMode} ariaLabel={tr('network.browser')} onChange={(v) => setWebMode(v as WebRoute['mode'])}
              options={Object.entries(webLabels)
                .filter(([value]) => value !== 'direct' || snapshot.can_disable_web_proxy)
                .map(([value, label]) => ({ value, label }))} />
          </label>
          {proxyWeb && <>
            <label htmlFor={`${id}-web`} className="block text-xs">{tr('network.webProxy')}</label>
            <Input {...fieldProps('web')} required autoComplete="off" value={webServer}
              placeholder={proxyExample} onChange={(event) => setWebServer(event.target.value)} />
          </>}
          <p id={`${id}-web-hint`} className="text-xs leading-5 text-vd-muted">{tr('network.nextSession')}</p>
        </div>
      </fieldset>
      {result && <p role="status" className="text-xs text-vd-secondary">{result}</p>}
      {error && <p role="alert" id={`${id}-error`} className="text-xs text-vd-error">{error}</p>}
    </ModalDialog>
  );
}
