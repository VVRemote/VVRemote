import { tr } from '@/i18n';
import { useMemo, useState } from 'react';
import { ChevronDown, ChevronUp, Eye, EyeOff, Plus, ShieldAlert, Trash2 } from 'lucide-react';
import { Badge, Button, Input, ModalDialog, Switch } from '@/components/ui/Primitives';
import { validateEasyTierUrisLocal } from '@/lib/tauriBridge';
import {
  DEFAULT_EASYTIER_LISTENER_PORT,
  EASYTIER_LISTENER_PORT_MAX,
  VSP_PORT_MIN,
} from '@/generated/vspConstants';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

interface MeshServerRow {
  id: string;
  uri: string;
  allowRelay: boolean;
}

function parsePeerRows(
  rawPeers: string,
  relayMapRaw: unknown,
  fallbackRelay: boolean,
): MeshServerRow[] {
  const relayMap =
    relayMapRaw && typeof relayMapRaw === 'object'
      ? (relayMapRaw as Record<string, boolean>)
      : {};
  const rows = rawPeers
    .split(/[,\n;]+/)
    .map((s) => s.trim())
    .filter(Boolean)
    .map((uri, idx) => ({
      id: `srv-${idx}`,
      uri,
      allowRelay: uri in relayMap ? Boolean(relayMap[uri]) : fallbackRelay,
    }));
  return rows.length > 0
    ? rows
    : [{ id: 'srv-0', uri: 'tcp://public.easytier.top:11010', allowRelay: true }];
}

interface MeshFormProps {
  onClose: () => void;
  initialMeshName: string;
  initialPeers: string;
}

export function JoinMeshNetworkModal({ open, ...form }: MeshFormProps & { open: boolean }) {
  return open ? <MeshForm {...form} /> : null;
}

function MeshForm({ onClose, initialMeshName, initialPeers }: MeshFormProps) {
  const { hostConfig, commitScopedConfigPatch, validateBootstrapUris } =
    useWorkbenchStore();

  const [meshNameDraft, setMeshNameDraft] = useState(initialMeshName);
  const [meshSecretDraft, setMeshSecretDraft] = useState(
    () => String(hostConfig.easytier_network_secret ?? ''),
  );
  const [secretVisible, setSecretVisible] = useState(false);
  const toggleLabel = secretVisible ? tr('join.hideSecret') : tr('join.showSecret');
  const [secretTouched, setSecretTouched] = useState(false);
  const [servers, setServers] = useState<MeshServerRow[]>(() =>
    parsePeerRows(
      initialPeers,
      hostConfig.easytier_server_relay_rules,
      hostConfig.easytier_enable_relay !== false,
    ),
  );
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [listenPortDraft, setListenPortDraft] = useState(
    String(hostConfig.easytier_listener_port ?? DEFAULT_EASYTIER_LISTENER_PORT),
  );
  const [needP2pDraft, setNeedP2pDraft] = useState(hostConfig.easytier_need_p2p !== false);
  const [symHolePunchDraft, setSymHolePunchDraft] = useState(
    hostConfig.easytier_sym_hole_punching !== false,
  );
  const [enableIpv6Draft, setEnableIpv6Draft] = useState(hostConfig.easytier_enable_ipv6 !== false);
  const [latencyFirstDraft, setLatencyFirstDraft] = useState(
    hostConfig.easytier_latency_first !== false,
  );
  const [submitError, setSubmitError] = useState<string | null>(null);

  const joinedDraftUris = useMemo(
    () =>
      servers
        .map((r) => r.uri.trim())
        .filter(Boolean)
        .join(', '),
    [servers],
  );

  const localUriReport = useMemo(
    () => validateEasyTierUrisLocal(joinedDraftUris),
    [joinedDraftUris],
  );

  const parsedPort = Number(listenPortDraft);
  const portValid =
    Number.isInteger(parsedPort) &&
    parsedPort >= VSP_PORT_MIN &&
    parsedPort <= EASYTIER_LISTENER_PORT_MAX;

  const canSubmit =
    meshNameDraft.trim().length > 0 &&
    localUriReport.valid_uris.length > 0 &&
    localUriReport.rejected_entries.length === 0 &&
    portValid;

  const handleConfirmJoin = async () => {
    setSubmitError(null);
    const verified = await validateBootstrapUris(joinedDraftUris);
    if (verified.rejected_entries.length > 0 || verified.valid_uris.length === 0) {
      setSubmitError(tr('join.invalid'));
      return;
    }

    const relayRules: Record<string, boolean> = {};
    for (const row of servers) {
      const trimmed = row.uri.trim();
      if (!trimmed) continue;
      const norm = validateEasyTierUrisLocal(trimmed).valid_uris[0] ?? trimmed;
      relayRules[norm] = row.allowRelay;
    }
    const anyRelayEnabled = Object.values(relayRules).some(Boolean);

    const meshPatch: Record<string, unknown> = {
      easytier_enabled: true,
      easytier_network_name: meshNameDraft.trim(),
      easytier_peers: verified.valid_uris.join(', '),
      easytier_server_relay_rules: relayRules,
      easytier_enable_relay: anyRelayEnabled,
      easytier_p2p_only: !anyRelayEnabled,
      easytier_listener_port: parsedPort,
      easytier_need_p2p: needP2pDraft,
      easytier_sym_hole_punching: symHolePunchDraft,
      easytier_enable_ipv6: enableIpv6Draft,
      easytier_latency_first: latencyFirstDraft,
    };
    if (secretTouched) {
      meshPatch.easytier_network_secret = meshSecretDraft.trim();
    }
    await commitScopedConfigPatch(meshPatch);
    onClose();
  };

  return (
    <ModalDialog
      open
      title={tr('join.title')}
      onClose={onClose}
      footer={
        <>
          <Button variant="outline" size="sm" onClick={onClose}>{tr('stream.cancel')}</Button>
          <Button
            variant="primary"
            size="sm"
            disabled={!canSubmit}
            onClick={() => void handleConfirmJoin()}
          >{tr('join.join')}</Button>
        </>
      }
    >
      <label className="flex flex-col gap-1">
        <span className="text-xs text-vd-muted">{tr('mesh.name')}</span>
        <Input
          value={meshNameDraft}
          onChange={(e) => setMeshNameDraft(e.target.value)}
          placeholder={tr('join.example')}
          className="bg-vd-container font-mono text-xs"
        />
      </label>
      <div className="flex flex-col gap-1">
        <label htmlFor="mesh-secret" className="text-xs text-vd-muted">{tr('join.secret')}</label>
        <div className="relative">
          <Input
            id="mesh-secret"
            type={secretVisible ? 'text' : 'password'}
            autoComplete="off"
            spellCheck={false}
            value={meshSecretDraft}
            onChange={(e) => {
              setMeshSecretDraft(e.target.value);
              setSecretTouched(true);
            }}
            placeholder={tr('join.optionalSecret')}
            className="bg-vd-container pr-11 font-mono text-xs [&::-ms-reveal]:hidden"
          />
          <button
            type="button"
            aria-controls="mesh-secret"
            aria-label={toggleLabel}
            title={toggleLabel}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => setSecretVisible((visible) => !visible)}
            className="absolute inset-y-0 right-0 inline-flex w-10 items-center justify-center rounded-[6px] text-vd-muted hover:text-vd-primary focus-visible:ring-1 focus-visible:ring-vd-primary cursor-pointer"
          >
            {secretVisible ? <EyeOff size={16} aria-hidden /> : <Eye size={16} aria-hidden />}
          </button>
        </div>
      </div>

      <div className="flex flex-col gap-2 pt-1">
        <div className="flex items-center justify-between gap-2">
          <span className="text-xs text-vd-muted">{tr('join.servers')}</span>
          <Button
            variant="outline"
            size="xs"
            className="text-vd-primary hover:text-vd-primary"
            onClick={() =>
              setServers((prev) => [
                ...prev,
                { id: `srv-${Date.now()}`, uri: '', allowRelay: true },
              ])
            }
          >
            <Plus className="h-3.5 w-3.5" />{tr('join.add')}</Button>
        </div>

        <div className="flex flex-col gap-2">
          {servers.map((srv) => (
            <div
              key={srv.id}
              className="rounded-[6px] border border-vd-border bg-vd-container p-2.5 flex flex-col gap-2"
            >
              <div className="flex items-center gap-1.5">
                <Input
                  aria-label={tr('mesh.servers')}
                  value={srv.uri}
                  placeholder="tcp://..."
                  className="h-8 bg-vd-low font-mono text-xs"
                  onChange={(e) =>
                    setServers((prev) =>
                      prev.map((r) => (r.id === srv.id ? { ...r, uri: e.target.value } : r)),
                    )
                  }
                />
                <button
                  type="button"
                  aria-label={tr('join.remove')}
                  onClick={() =>
                    setServers((prev) =>
                      prev.length > 1
                        ? prev.filter((r) => r.id !== srv.id)
                        : prev.map((r) => (r.id === srv.id ? { ...r, uri: '' } : r)),
                    )
                  }
                  className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-[6px] text-vd-muted transition-colors duration-120 hover:text-vd-error cursor-pointer"
                >
                  <Trash2 className="h-4 w-4" />
                </button>
              </div>
              <div className="flex items-center gap-2.5">
                <span className="text-xs text-vd-muted">{tr('join.relay')}</span>
                <Switch
                  ariaLabel={tr('join.allowRelay')}
                  checked={srv.allowRelay}
                  onCheckedChange={(allowRelay) =>
                    setServers((prev) =>
                      prev.map((r) => (r.id === srv.id ? { ...r, allowRelay } : r)),
                    )
                  }
                />
              </div>
            </div>
          ))}
        </div>

        <div className="flex flex-wrap gap-1.5 pt-1">
          <Badge tone="secondary">{tr('join.valid')} {localUriReport.valid_uris.length}</Badge>
          {localUriReport.stripped_loopback_or_synthetic.length > 0 && (
            <Badge tone="tertiary">{tr('join.ignored')} {localUriReport.stripped_loopback_or_synthetic.length}
            </Badge>
          )}
          {localUriReport.rejected_entries.length > 0 && (
            <Badge tone="error">
              <ShieldAlert className="h-3 w-3" />{tr('join.invalidAddress')} {localUriReport.rejected_entries.length}
            </Badge>
          )}
        </div>

        <div className="rounded-[6px] border border-vd-border bg-vd-container">
          <button
            type="button"
            onClick={() => setAdvancedOpen((v) => !v)}
            className="flex w-full items-center justify-between px-3 py-2 text-xs font-medium text-vd-fg cursor-pointer"
          >
            <span>{tr('join.advanced')}</span>
            {advancedOpen ? (
              <ChevronUp className="h-3.5 w-3.5 text-vd-muted" />
            ) : (
              <ChevronDown className="h-3.5 w-3.5 text-vd-muted" />
            )}
          </button>
          {advancedOpen && (
            <div className="border-t border-vd-border px-3 py-2.5 flex flex-col gap-2.5">
              <div className="flex items-center justify-between gap-3">
                <span className="text-xs text-vd-muted">{tr('join.port')}{VSP_PORT_MIN}..{EASYTIER_LISTENER_PORT_MAX})</span>
                <Input
                  aria-label={tr('mesh.port')}
                  type="number"
                  min={VSP_PORT_MIN}
                  max={EASYTIER_LISTENER_PORT_MAX}
                  value={listenPortDraft}
                  onChange={(e) => setListenPortDraft(e.target.value)}
                  className="h-8 w-28 bg-vd-low font-mono text-right text-xs tabular-nums"
                />
              </div>
              <div className="flex items-center justify-between gap-3">
                <span className="text-xs text-vd-muted">{tr('join.directFirst')}</span>
                <Switch ariaLabel={tr('join.directFirst')} checked={needP2pDraft} onCheckedChange={setNeedP2pDraft} />
              </div>
              <div className="flex items-center justify-between gap-3">
                <span className="text-xs text-vd-muted">{tr('join.symmetric')}</span>
                <Switch ariaLabel={tr('join.symmetric')} checked={symHolePunchDraft} onCheckedChange={setSymHolePunchDraft} />
              </div>
              <div className="flex items-center justify-between gap-3">
                <span className="text-xs text-vd-muted">{tr('join.ipv6')}</span>
                <Switch ariaLabel={tr('join.ipv6')} checked={enableIpv6Draft} onCheckedChange={setEnableIpv6Draft} />
              </div>
              <div className="flex items-center justify-between gap-3">
                <span className="text-xs text-vd-muted">{tr('join.lowLatency')}</span>
                <Switch ariaLabel={tr('join.lowLatency')} checked={latencyFirstDraft} onCheckedChange={setLatencyFirstDraft} />
              </div>
            </div>
          )}
        </div>

        {submitError && <p className="text-xs text-vd-error">{submitError}</p>}
      </div>
    </ModalDialog>
  );
}
