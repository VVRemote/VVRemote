import { tr } from '@/i18n';
import { useId, useMemo, useState } from 'react';
import { ChevronDown, ChevronUp, Eye, EyeOff, ShieldAlert } from 'lucide-react';
import { Badge, Button, Input, ModalDialog, SelectField, Switch } from '@/components/ui/Primitives';
import {
  isTcpOrWsPeerUri,
  type EasyTierRelayTransportMode,
  type EasyTierTransportPolicy,
} from '@/lib/networkPreferences';
import { validateEasyTierUrisLocal } from '@/lib/tauriBridge';
import {
  DEFAULT_EASYTIER_BOOTSTRAP_PEER,
  DEFAULT_EASYTIER_LISTENER_PORT,
  EASYTIER_LISTENER_PORT_MAX,
  VSP_PORT_MIN,
} from '@/generated/vspConstants';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

import { isValidServerPubkeyHex, type RelayBundlePayload } from '@/lib/relayBundle';
import { isOfficial, loadServers, MeshServers, MeshServerEditor, type MeshServer } from './MeshServers';
import { ExportRelayBundleModal, ImportRelayBundleModal, mergeBundleServers } from './MeshBundleModals';

interface MeshFormProps {
  onClose: () => void;
  initialMeshName: string;
  initialPeers: string;
}

export function JoinMeshNetworkModal({ open, ...form }: MeshFormProps & { open: boolean }) {
  return open ? <MeshForm {...form} /> : null;
}

function MeshForm({ onClose, initialMeshName, initialPeers }: MeshFormProps) {
  const hostConfig = useWorkbenchStore(s => s.hostConfig);
  const { commitScopedConfigPatch, validateBootstrapUris } = useWorkbenchStore.getState();

  const id = useId();
  const [meshNameDraft, setMeshNameDraft] = useState(initialMeshName);
  const [nameTouched, setNameTouched] = useState(false);
  const nameInvalid = nameTouched && !meshNameDraft.trim();
  const [meshSecretDraft, setMeshSecretDraft] = useState(
    () => String(hostConfig.easytier_network_secret ?? ''),
  );
  const [secretVisible, setSecretVisible] = useState(false);
  const toggleLabel = secretVisible ? tr('join.hideSecret') : tr('join.showSecret');
  const [secretTouched, setSecretTouched] = useState(false);
  const [officialEnabled, setOfficialEnabled] = useState(() =>
    (initialPeers.trim() === '' && hostConfig.easytier_peers == null) ||
    initialPeers.split(/[,\n;]+/).some(isOfficial),
  );
  const [servers, setServers] = useState(() => loadServers(hostConfig, initialPeers));
  const [editing, setEditing] = useState<MeshServer | null>(null);
  const [bundleModal, setBundleModal] = useState<'export' | 'import' | null>(null);
  const [original] = useState(servers);
  const activeSession = useWorkbenchStore(s => s.hostStatus?.client_connected ||
    s.stageStatus?.phase === 'streaming_zero_webview');
  const removingRelay = original.some(old => old.enabled && old.allowRelay &&
    !servers.some(row => row.enabled && row.allowRelay && row.uri === old.uri));
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [listenPortDraft, setListenPortDraft] = useState(
    String(hostConfig.easytier_listener_port ?? DEFAULT_EASYTIER_LISTENER_PORT),
  );
  const [needP2pDraft, setNeedP2pDraft] = useState(hostConfig.easytier_need_p2p !== false);
  const [symHolePunchDraft, setSymHolePunchDraft] = useState(
    hostConfig.easytier_sym_hole_punching !== false,
  );
  const [enableIpv6Draft, setEnableIpv6Draft] = useState(hostConfig.easytier_enable_ipv6 !== false);
  const [enableUpnpDraft, setEnableUpnpDraft] = useState(hostConfig.easytier_enable_upnp === true);
  const [latencyFirstDraft, setLatencyFirstDraft] = useState(
    hostConfig.easytier_latency_first !== false,
  );
  const [transportPolicyDraft, setTransportPolicyDraft] = useState<EasyTierTransportPolicy>(() => {
    if ((hostConfig.easytier_p2p_only === true || hostConfig.easytier_enable_relay === false) &&
        original.some(s => s.enabled && s.allowRelay)) return 'strict_p2p';
    const raw = String(hostConfig.easytier_transport_policy ?? 'auto');
    return raw === 'strict_p2p' || raw === 'force_relay' ? raw : 'auto';
  });
  const [relayTransportModeDraft, setRelayTransportModeDraft] = useState<EasyTierRelayTransportMode>(() =>
    transportPolicyDraft === 'force_relay' && hostConfig.easytier_relay_transport_mode === 'tcp_ws_only' ? 'tcp_ws_only' : 'auto',
  );
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const joinedDraftUris = useMemo(() => [
    ...(officialEnabled ? [DEFAULT_EASYTIER_BOOTSTRAP_PEER] : []),
    ...servers.filter(row => row.enabled).map(row => row.uri.trim()).filter(Boolean),
  ].join(', '), [officialEnabled, servers]);
  const disabling = joinedDraftUris === '' && (initialMeshName.trim() !== '' || servers.length > 0);

  const localUriReport = useMemo(
    () => validateEasyTierUrisLocal(joinedDraftUris),
    [joinedDraftUris],
  );

  const directRequired = !servers.some(srv =>
    srv.enabled && srv.allowRelay && !isOfficial(srv.uri),
  );
  const hasAuthorizedTcpWsRelay = servers.some(srv =>
    srv.enabled && srv.allowRelay && !isOfficial(srv.uri) && isTcpOrWsPeerUri(srv.uri),
  );
  const tcpWsRelayMissing = !disabling && relayTransportModeDraft === 'tcp_ws_only' && !hasAuthorizedTcpWsRelay;
  const forceRelayMissing = !disabling && transportPolicyDraft === 'force_relay' && directRequired;
  const parsedPort = Number(listenPortDraft);
  const portValid =
    Number.isInteger(parsedPort) &&
    parsedPort >= VSP_PORT_MIN &&
    parsedPort <= EASYTIER_LISTENER_PORT_MAX;

  const canSubmit =
    meshNameDraft.trim().length > 0 &&
    (disabling || localUriReport.valid_uris.length > 0) &&
    localUriReport.rejected_entries.length === 0 &&
    portValid &&
    !tcpWsRelayMissing &&
    !forceRelayMissing;

  const handleConfirmJoin = async () => {
    setSubmitError(null);
    if (!canSubmit || submitting) return;
    setSubmitting(true);
    try {
      const saved = servers.map(({id, name, uri, enabled, allowRelay, serverPubkeyHex}) => ({
        id, name, uri, enabled, allowRelay,
        ...(serverPubkeyHex && isValidServerPubkeyHex(serverPubkeyHex) ? { serverPubkeyHex } : {}),
      }));
      const grants = (rows: MeshServer[]) => rows.filter(row => row.enabled && row.allowRelay)
        .map(row => row.uri).sort().join('\n');
      const metadataOnly = initialPeers === joinedDraftUris && grants(original) === grants(servers) &&
        meshNameDraft === initialMeshName && !secretTouched && JSON.stringify(original) !== JSON.stringify(servers) &&
        parsedPort === (hostConfig.easytier_listener_port ?? DEFAULT_EASYTIER_LISTENER_PORT) &&
        needP2pDraft === (hostConfig.easytier_need_p2p !== false) &&
        symHolePunchDraft === (hostConfig.easytier_sym_hole_punching !== false) &&
        enableIpv6Draft === (hostConfig.easytier_enable_ipv6 !== false) &&
        enableUpnpDraft === (hostConfig.easytier_enable_upnp === true) &&
        latencyFirstDraft === (hostConfig.easytier_latency_first !== false) &&
        transportPolicyDraft === String(hostConfig.easytier_transport_policy ?? 'auto') &&
        relayTransportModeDraft === (hostConfig.easytier_relay_transport_mode === 'tcp_ws_only' ? 'tcp_ws_only' : 'auto');
      if (metadataOnly) {
        await commitScopedConfigPatch({easytier_saved_servers: saved});
        onClose();
        return;
      }
      if (disabling) {
        const patch: Record<string, unknown> = {
          easytier_saved_servers: saved, easytier_enabled: false, easytier_peers: '', easytier_network_name: meshNameDraft.trim(),
          easytier_server_relay_rules: {}, easytier_enable_relay: false, easytier_p2p_only: true,
          easytier_enable_upnp: false, easytier_transport_policy: 'auto', easytier_relay_transport_mode: 'auto',
        };
        if (secretTouched) patch.easytier_network_secret = meshSecretDraft.trim();
        await commitScopedConfigPatch(patch);
        onClose();
        return;
      }
      const verified = await validateBootstrapUris(joinedDraftUris);
      if (verified.rejected_entries.length > 0 || verified.valid_uris.length === 0) {
        setSubmitError(tr('join.invalid'));
        return;
      }

      const relayRules: Record<string, boolean> = {};
      if (officialEnabled) relayRules[DEFAULT_EASYTIER_BOOTSTRAP_PEER] = false;
      for (const row of servers) {
        if (!row.enabled) continue;
        const trimmed = row.uri.trim();
        if (!trimmed) continue;
        for (const norm of validateEasyTierUrisLocal(trimmed).valid_uris) {
          if (verified.valid_uris.includes(norm)) relayRules[norm] = row.allowRelay && !isOfficial(norm);
        }
      }
      const anyRelayEnabled = Object.values(relayRules).some(Boolean);
      if (transportPolicyDraft === 'force_relay' && !Object.entries(relayRules).some(
        ([uri, granted]) => granted && (relayTransportModeDraft !== 'tcp_ws_only' || isTcpOrWsPeerUri(uri)))) {
        setSubmitError(tr(relayTransportModeDraft === 'tcp_ws_only' ? 'join.tcpWsRelayRequired' : 'join.forceRelayRequired'));
        return;
      }
      const strictP2pSelected = transportPolicyDraft === 'strict_p2p';
      const effectiveForceRelay = !strictP2pSelected && anyRelayEnabled &&
        (transportPolicyDraft === 'force_relay' || relayTransportModeDraft === 'tcp_ws_only');

      const meshPatch: Record<string, unknown> = {
        easytier_saved_servers: saved,
        easytier_enabled: true,
        easytier_network_name: meshNameDraft.trim(),
        easytier_peers: verified.valid_uris.join(', '),
        easytier_server_relay_rules: relayRules,
        easytier_enable_relay: anyRelayEnabled && !strictP2pSelected,
        easytier_p2p_only: strictP2pSelected || !anyRelayEnabled,
        easytier_listener_port: parsedPort,
        easytier_need_p2p: effectiveForceRelay ? false : (strictP2pSelected || !anyRelayEnabled || needP2pDraft),
        easytier_sym_hole_punching: effectiveForceRelay ? false : symHolePunchDraft,
        easytier_enable_ipv6: enableIpv6Draft,
        easytier_enable_upnp: enableUpnpDraft,
        easytier_latency_first: latencyFirstDraft,
        easytier_transport_policy: transportPolicyDraft,
        easytier_relay_transport_mode: relayTransportModeDraft,
      };
      if (secretTouched) {
        meshPatch.easytier_network_secret = meshSecretDraft.trim();
      }
      await commitScopedConfigPatch(meshPatch);
      onClose();
    } catch {
      setSubmitError(
        useWorkbenchStore.getState().hostMutationError ?? tr('host.serviceStopped'),
      );
    } finally {
      setSubmitting(false);
    }
  };

  const handleImportBundle = (payload: RelayBundlePayload) => {
    setSubmitError(null);
    if (payload.room?.trim()) setMeshNameDraft(payload.room.trim());
    if (payload.secret != null) { setMeshSecretDraft(payload.secret); setSecretTouched(true); }
    if ((payload.peers ?? []).some(isOfficial)) setOfficialEnabled(true);
    setServers(prev => mergeBundleServers(prev, payload));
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
            disabled={!canSubmit || submitting}
            onClick={() => void handleConfirmJoin()}
          >{submitting ? tr('network.saving') : tr(disabling ? 'join.disableMesh' : 'join.join')}</Button>
        </>
      }
    >
      <label className="flex flex-col gap-1">
        <span className="text-xs text-vd-muted">{tr('mesh.name')}</span>
        <Input
          required value={meshNameDraft} aria-invalid={nameInvalid}
          aria-describedby={nameInvalid ? `${id}-name-error` : undefined}
          onBlur={() => setNameTouched(true)}
          onChange={(e) => { setNameTouched(true); setMeshNameDraft(e.target.value); }}
          placeholder={tr('join.example')}
          surfaceClass="bg-vd-container text-vd-fg"
          textSize="xs"
          className="font-mono"
        />
      </label>
      {nameInvalid && <p id={`${id}-name-error`} role="alert" className="text-xs text-vd-error">{tr('join.nameRequired')}</p>}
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
            surfaceClass="bg-vd-container text-vd-fg"
            textSize="xs"
            className="pr-11 font-mono [&::-ms-reveal]:hidden"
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
        <div role="group" aria-label={tr('join.servers')} aria-describedby={submitError ? `${id}-server-error` : undefined}>
          <MeshServers servers={servers} official={officialEnabled}
            toggleOfficial={on => { setSubmitError(null); setOfficialEnabled(on); }} edit={setEditing}
            onExportBundle={() => setBundleModal('export')}
            onImportBundle={() => setBundleModal('import')}
            change={rows => { setSubmitError(null); setServers(rows); }} />
        </div>
        <div className="flex flex-wrap gap-1.5 pt-1">
          {activeSession && removingRelay && <p role="alert" className="w-full text-xs text-vd-tertiary">{tr('join.relayWarning')}</p>}
          {disabling && <p role="status" className="w-full text-xs text-vd-muted">{tr('join.disabledHint')}</p>}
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

        <div className="rounded-[6px] border border-vd-outline bg-vd-container px-3 py-2.5 flex flex-col gap-2.5">
          <div className="flex items-center justify-between gap-3">
            <label htmlFor={`${id}-policy`} className="text-xs text-vd-muted">{tr('join.transportPolicy')}</label>
            <SelectField
              id={`${id}-policy`}
              ariaLabel={tr('join.transportPolicy')}
              value={transportPolicyDraft}
              onChange={(v) => {
                setTransportPolicyDraft(v as EasyTierTransportPolicy);
                if (v !== 'force_relay') setRelayTransportModeDraft('auto');
                if (v === 'auto') { setNeedP2pDraft(true); setSymHolePunchDraft(true); }
              }}
              options={[
                { value: 'auto', label: tr('join.policyAuto') },
                { value: 'strict_p2p', label: tr('join.policyStrictP2p') },
                { value: 'force_relay', label: tr('join.policyForceRelay') },
              ]}
            />
          </div>
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0">
              <span className="text-xs text-vd-muted">{tr('join.tcpWsOnly')}</span>
              <p className="text-[11px] text-vd-muted/80">{tr('join.tcpWsOnlyHint')}</p>
            </div>
            <Switch
              ariaLabel={tr('join.tcpWsOnly')}
              checked={relayTransportModeDraft === 'tcp_ws_only'}
              onCheckedChange={(on) => {
                setRelayTransportModeDraft(on ? 'tcp_ws_only' : 'auto');
                if (on) setTransportPolicyDraft('force_relay');
              }}
            />
          </div>
          {tcpWsRelayMissing && <p role="alert" className="text-xs text-vd-error">{tr('join.tcpWsRelayRequired')}</p>}
          {!tcpWsRelayMissing && forceRelayMissing && <p role="alert" className="text-xs text-vd-error">{tr('join.forceRelayRequired')}</p>}
        </div>

        <div className="rounded-[6px] border border-vd-outline bg-vd-container">
          <button
            type="button"
            aria-expanded={advancedOpen}
            aria-controls={advancedOpen ? `${id}-advanced` : undefined}
            aria-describedby={!portValid ? `${id}-port-error` : undefined}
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
            <div id={`${id}-advanced`} className="border-t border-vd-border px-3 py-2.5 flex flex-col gap-2.5">
              <div className="flex items-center justify-between gap-3">
                <label htmlFor={`${id}-port`} className="text-xs text-vd-muted">{tr('join.port', VSP_PORT_MIN, EASYTIER_LISTENER_PORT_MAX)}</label>
                <Input id={`${id}-port`} required aria-invalid={!portValid} aria-describedby={!portValid ? `${id}-port-error` : undefined}
                  type="number" min={VSP_PORT_MIN} max={EASYTIER_LISTENER_PORT_MAX} value={listenPortDraft}
                  onChange={(e) => setListenPortDraft(e.target.value)} size="sm" widthClass="w-28"
                  surfaceClass="bg-vd-low text-vd-fg" className="font-mono text-right tabular-nums" />
              </div>
              {([
                [tr('join.directFirst'), directRequired || needP2pDraft, setNeedP2pDraft, directRequired],
                [tr('join.symmetric'), symHolePunchDraft, setSymHolePunchDraft, false],
                [tr('join.ipv6'), enableIpv6Draft, setEnableIpv6Draft, false],
                [tr('join.upnp'), enableUpnpDraft, setEnableUpnpDraft, false],
                [tr('join.lowLatency'), latencyFirstDraft, setLatencyFirstDraft, false],
              ] as const).map(([label, checked, onChange, disabled]) => (
                <div key={label} className="flex items-center justify-between gap-3">
                  <span className="text-xs text-vd-muted">{label}</span>
                  <Switch ariaLabel={label} checked={checked} disabled={disabled} onCheckedChange={onChange} />
                </div>
              ))}
            </div>
          )}
        </div>

        {!portValid && <p id={`${id}-port-error`} role="alert" className="text-xs text-vd-error">
          {tr('join.portError', VSP_PORT_MIN, EASYTIER_LISTENER_PORT_MAX)}
        </p>}
        {submitError && <p id={`${id}-server-error`} role="alert" className="text-xs text-vd-error">{submitError}</p>}
      </div>
      {editing && <MeshServerEditor initial={editing} servers={servers} done={next => {
        if (next) { setSubmitError(null); setServers(next); }
        setEditing(null);
      }} />}
      <ExportRelayBundleModal open={bundleModal === 'export'} onClose={() => setBundleModal(null)}
        meshName={meshNameDraft} meshSecret={meshSecretDraft} servers={servers} officialEnabled={officialEnabled} />
      <ImportRelayBundleModal open={bundleModal === 'import'} onClose={() => setBundleModal(null)} onImport={handleImportBundle} />
    </ModalDialog>
  );
}
