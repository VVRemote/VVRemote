import { tr } from '@/i18n';
import { useEffect, useId, useState } from 'react';
import { Button, Input, ModalDialog, SelectField, Switch } from '@/components/ui/Primitives';
import { invokeDesktopCommand } from '@/lib/tauriBridge';
import { normalizeProxyAddress, proxyExample, webLabels, type NetworkPreferences, type NetworkSnapshot, type StreamRoute, type WebRoute } from '@/lib/networkPreferences';

const describeError = (e: unknown) => (e instanceof Error ? e.message : String(e));
type Operation = 'test' | 'save';
type NetworkField = 'adapter' | 'stream' | 'web';

export function NetworkEditor({
  snapshot,
  onClose,
  onSaved,
}: {
  snapshot: NetworkSnapshot;
  onClose: () => void;
  onSaved: (next: NetworkSnapshot) => void;
}) {
  const { stream, web, background_checks, allow_overlay_adapters } = snapshot.preferences;
  const [allowOverlay, setAllowOverlay] = useState(Boolean(allow_overlay_adapters));
  const adapters = snapshot.adapters.filter((adapter) => !adapter.virtual_adapter || (allowOverlay && Boolean(adapter.overlay_adapter)));
  const virtual = snapshot.adapters.filter((adapter) => adapter.virtual_adapter && !(allowOverlay && Boolean(adapter.overlay_adapter)));
  const [mode, setMode] = useState(stream.mode);
  const [nic, setNic] = useState(String(stream.mode === 'direct' ? stream.interface_index : (adapters[0]?.index ?? '')));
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

  function resetResult() {
    setResult('');
    setError('');
    setInvalid(undefined);
  }

  function proxyAddress(field: 'stream' | 'web', raw: string) {
    try {
      return normalizeProxyAddress(raw);
    } catch (e) {
      setInvalid(field);
      throw e;
    }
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
    const web: WebRoute = webMode === 'http' || webMode === 'socks5' ? { mode: webMode, server: proxyAddress('web', webServer) } : { mode: webMode };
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
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(null);
    }
  }

  return (
    <ModalDialog
      open
      title={tr('network.settings')}
      maxWidthClass="max-w-lg"
      closeDisabled={!!busy}
      onClose={onClose}
      footer={
        <>
          <Button className="mr-auto" size="sm" variant="secondary" disabled={!!busy || (mode === 'system' && !proxyWeb)} onClick={() => void run('test')}>
            {busy === 'test' ? tr('network.testing') : tr('network.test')}
          </Button>
          <Button size="sm" variant="ghost" disabled={!!busy} onClick={onClose}>
            {tr('stream.cancel')}
          </Button>
          <Button size="sm" variant="primary" disabled={!!busy} onClick={() => void run('save')}>
            {busy === 'save' ? tr('network.saving') : tr('network.save')}
          </Button>
        </>
      }
    >
      <fieldset disabled={!!busy} className="min-w-0 space-y-4 text-[0.8125rem]" onChange={resetResult}>
        <div className="space-y-2">
          <label className="grid gap-1.5 font-medium">
            {tr('network.streamRoute')}
            <SelectField
              value={mode}
              ariaLabel={tr('network.streamRoute')}
              onChange={(v) => setMode(v as StreamRoute['mode'])}
              options={[
                { value: 'system', label: tr('network.systemRoute') },
                { value: 'direct', label: tr('network.direct') },
                { value: 'socks5', label: tr('network.socks') },
              ]}
            />
          </label>
          {mode === 'system' && (
            <p className="text-xs leading-5 text-vd-muted">
              {tr('network.autoHint')}
              {virtual.length > 0 && ` ${tr('network.virtualDetected', virtual.map((a) => a.name).join(', '))}`}
            </p>
          )}
          {mode === 'direct' && (
            <>
              <label htmlFor={`${id}-adapter`} className="block text-xs">
                {tr('network.directAdapter')}
              </label>
              <SelectField
                {...fieldProps('adapter')}
                ariaLabel={tr('network.directAdapter')}
                value={nic}
                className="w-full"
                onChange={setNic}
                options={[...(!adapters.some((a) => String(a.index) === nic) ? [{ value: nic, label: tr('network.unavailable') }] : []), ...adapters.map((a) => ({ value: String(a.index), label: a.name }))]}
              />
              <p id={`${id}-adapter-hint`} className="text-xs leading-5 text-vd-muted">
                {tr('network.adapterHint')}
              </p>
              <div className="flex items-center justify-between gap-3 pt-1">
                <div>
                  <span>{tr('network.allowOverlay')}</span>
                  <p id={`${id}-overlay`} className="mt-1 text-xs leading-5 text-vd-muted">
                    {tr('network.allowOverlayHint')}
                  </p>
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
            </>
          )}
          {mode === 'socks5' && (
            <>
              <label htmlFor={`${id}-stream`} className="block text-xs">
                {tr('network.streamProxy')}
              </label>
              <Input {...fieldProps('stream')} required autoComplete="off" placeholder={proxyExample} value={server} onChange={(event) => setServer(event.target.value)} />
              <p id={`${id}-stream-hint`} className="text-xs leading-5 text-vd-muted">
                {tr('network.socksHint')}
              </p>
              <div className="flex items-center justify-between gap-3">
                <div>
                  {tr('network.bypassLan')}
                  <p id={`${id}-bypass`} className="mt-1 text-xs text-vd-muted">
                    {tr('network.bypassHint')}
                  </p>
                </div>
                <Switch
                  checked={bypass}
                  ariaLabel={tr('network.bypassLan')}
                  aria-describedby={`${id}-bypass`}
                  onCheckedChange={(v) => {
                    setBypass(v);
                    resetResult();
                  }}
                />
              </div>
            </>
          )}
        </div>
        <div className="flex items-center justify-between gap-4 border-y border-vd-border py-3">
          <div>
            <span className="font-medium">{tr('network.prewarm')}</span>
            <p id={`${id}-prewarm`} className="mt-1 text-xs leading-5 text-vd-muted">
              {allowP2p ? tr('network.prewarmHint') : tr('network.prewarmPaused')}
            </p>
          </div>
          <Switch
            ariaLabel={tr('network.prewarm')}
            aria-describedby={`${id}-prewarm`}
            disabled={!allowP2p}
            checked={allowP2p && prewarm}
            onCheckedChange={(v) => {
              setPrewarm(v);
              resetResult();
            }}
          />
        </div>
        <div className="space-y-2">
          <label className="grid gap-1.5 font-medium">
            {tr('network.browser')}
            <SelectField
              value={webMode}
              ariaLabel={tr('network.browser')}
              onChange={(v) => setWebMode(v as WebRoute['mode'])}
              options={Object.entries(webLabels)
                .filter(([value]) => value !== 'direct' || snapshot.can_disable_web_proxy)
                .map(([value, label]) => ({ value, label }))}
            />
          </label>
          {proxyWeb && (
            <>
              <label htmlFor={`${id}-web`} className="block text-xs">
                {tr('network.webProxy')}
              </label>
              <Input {...fieldProps('web')} required autoComplete="off" value={webServer} placeholder={proxyExample} onChange={(event) => setWebServer(event.target.value)} />
            </>
          )}
          <p id={`${id}-web-hint`} className="text-xs leading-5 text-vd-muted">
            {tr('network.nextSession')}
          </p>
        </div>
      </fieldset>
      {result && (
        <p role="status" className="text-xs text-vd-secondary">
          {result}
        </p>
      )}
      {error && (
        <p role="alert" id={`${id}-error`} className="text-xs text-vd-error">
          {error}
        </p>
      )}
    </ModalDialog>
  );
}
