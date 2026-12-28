import { tr } from '@/i18n';
import { ChevronDown, ChevronUp } from 'lucide-react';
import { Input, Switch } from '@/components/ui/Primitives';
import { EASYTIER_LISTENER_PORT_MAX, VSP_PORT_MIN } from '@/generated/vspConstants';

interface JoinMeshAdvancedSectionProps {
  id: string;
  advancedOpen: boolean;
  setAdvancedOpen: (fn: (v: boolean) => boolean) => void;
  portValid: boolean;
  listenPortDraft: string;
  setListenPortDraft: (value: string) => void;
  directRequired: boolean;
  needP2pDraft: boolean;
  setNeedP2pDraft: (value: boolean) => void;
  symHolePunchDraft: boolean;
  setSymHolePunchDraft: (value: boolean) => void;
  enableIpv6Draft: boolean;
  setEnableIpv6Draft: (value: boolean) => void;
  enableUpnpDraft: boolean;
  setEnableUpnpDraft: (value: boolean) => void;
  latencyFirstDraft: boolean;
  setLatencyFirstDraft: (value: boolean) => void;
}

export function JoinMeshAdvancedSection({
  id,
  advancedOpen,
  setAdvancedOpen,
  portValid,
  listenPortDraft,
  setListenPortDraft,
  directRequired,
  needP2pDraft,
  setNeedP2pDraft,
  symHolePunchDraft,
  setSymHolePunchDraft,
  enableIpv6Draft,
  setEnableIpv6Draft,
  enableUpnpDraft,
  setEnableUpnpDraft,
  latencyFirstDraft,
  setLatencyFirstDraft,
}: JoinMeshAdvancedSectionProps) {
  return (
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
        {advancedOpen ? <ChevronUp className="h-3.5 w-3.5 text-vd-muted" /> : <ChevronDown className="h-3.5 w-3.5 text-vd-muted" />}
      </button>
      {advancedOpen && (
        <div id={`${id}-advanced`} className="border-t border-vd-border px-3 py-2.5 flex flex-col gap-2.5">
          <div className="flex items-center justify-between gap-3">
            <label htmlFor={`${id}-port`} className="text-xs text-vd-muted">
              {tr('join.port', VSP_PORT_MIN, EASYTIER_LISTENER_PORT_MAX)}
            </label>
            <Input
              id={`${id}-port`}
              required
              aria-invalid={!portValid}
              aria-describedby={!portValid ? `${id}-port-error` : undefined}
              type="number"
              min={VSP_PORT_MIN}
              max={EASYTIER_LISTENER_PORT_MAX}
              value={listenPortDraft}
              onChange={(e) => setListenPortDraft(e.target.value)}
              size="sm"
              widthClass="w-28"
              surfaceClass="bg-vd-low text-vd-fg"
              className="font-mono text-right tabular-nums"
            />
          </div>
          <div className="flex items-center justify-between gap-3">
            <span className="text-xs text-vd-muted">{tr('join.directFirst')}</span>
            <Switch ariaLabel={tr('join.directFirst')} checked={directRequired || needP2pDraft} disabled={directRequired} onCheckedChange={setNeedP2pDraft} />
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
            <span className="text-xs text-vd-muted">{tr('join.upnp')}</span>
            <Switch ariaLabel={tr('join.upnp')} checked={enableUpnpDraft} onCheckedChange={setEnableUpnpDraft} />
          </div>
          <div className="flex items-center justify-between gap-3">
            <span className="text-xs text-vd-muted">{tr('join.lowLatency')}</span>
            <Switch ariaLabel={tr('join.lowLatency')} checked={latencyFirstDraft} onCheckedChange={setLatencyFirstDraft} />
          </div>
        </div>
      )}
    </div>
  );
}
