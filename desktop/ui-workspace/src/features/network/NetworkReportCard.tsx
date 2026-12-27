import { useEffect, useRef, useState } from 'react';
import { Activity, Copy } from 'lucide-react';
import { Button, Card, LiveNotice } from '@/components/ui/Primitives';
import { hasTauriInternals, invokeDesktopCommand } from '@/lib/tauriBridge';
import { renderUiText, tr, type UiText } from '@/i18n';
import { useActiveVisibility } from '@/store/useRuntimeSync';
import { retainSnapshot, sharedRefresh } from '@/store/refresh';

type Point = Record<string, number | undefined>;
type Pair = {
  sample: number;
  utc_ms: number;
  host: Point;
  controller: Point | null;
  down_hops?: number | null;
  up_hops?: number | null;
  down_change?: number | null;
  up_change?: number | null;
};
type Report = {
  session?: string;
  active?: boolean;
  armed?: boolean;
  available?: boolean;
  changed?: boolean;
  count?: number;
  latest?: Pair | null;
  jsonl?: string;
};
function query(controller = false, full = false, session?: string, enabled?: boolean) {
  return invokeDesktopCommand<Report>('stream_network_report', {
    controller,
    full,
    session: session ?? null,
    enabled: enabled ?? null,
  });
}
const readHost = sharedRefresh(() => query());
const readController = sharedRefresh(() => query(true));

const fmt = (v?: number | null, divisor = 1) => (v == null ? '—' : divisor === 1 ? String(v) : (v / divisor).toFixed(2));
const hops = (v?: number | null, delta?: number | null) => fmt(v) + (v == null || !delta ? '' : ' (' + (delta > 0 ? '+' : '') + delta + ')');

export function TraceMetrics({ pair }: { pair: Pair }) {
  const h = pair.host;
  const c = pair.controller;
  const rows = [
    [tr('trace.speed'), fmt(h.tx_kbps, 1000) + ' / ' + fmt(c?.rx_kbps, 1000)],
    [tr('trace.peak'), fmt(h.peak_tx_10ms_kbps, 1000) + ' / ' + fmt(h.peak_tx_100ms_kbps, 1000)],
    [tr('trace.input'), fmt(c?.input_frame_gaps) + ' / ' + fmt(c?.inputs)],
    [tr('trace.rtt'), fmt(h.rtt_us, 1000) + ' / ' + fmt(c?.rtt_us, 1000)],
    [tr('trace.loss'), fmt(h.lost_packets) + ' / ' + fmt(h.sent_packets)],
    [tr('trace.datagrams'), fmt(c?.dgram_missing) + ' / ' + fmt(c?.dgram_expected)],
    [tr('trace.order'), [fmt(c?.dgram_reordered), fmt(c?.dgram_duplicates), fmt(c?.dgram_max_back)].join(' / ')],
    [tr('trace.gaps'), [fmt(c?.submit_gaps), fmt(c?.queue_drops), fmt(c?.presentation_drops)].join(' / ')],
    [tr('trace.send'), [fmt(h.queue_rejected), fmt(h.send_expired), fmt(h.preempted)].join(' / ')],
    [tr('trace.mtu'), fmt(h.mtu) + ' / ' + fmt(c?.mtu)],
    [tr('trace.hops'), hops(pair.down_hops, pair.down_change) + ' / ' + hops(pair.up_hops, pair.up_change)],
    [tr('trace.overlay'), fmt(h.overlay_cost) + ' / ' + fmt(c?.overlay_cost)],
    [tr('trace.hold'), fmt(c?.frames_held) + ' / ' + fmt(c?.reorder_timeouts)],
    [tr('trace.tail'), [fmt(c?.p50_us, 1000), fmt(c?.p95_us, 1000), fmt(c?.p99_us, 1000)].join(' / ')],
  ];
  return (
    <div className="space-y-3">
      <p className="text-xs text-vd-muted">
        {new Date(pair.utc_ms).toLocaleTimeString()} · #{pair.sample} · {tr(c ? 'trace.matched' : 'trace.noReply')}
      </p>
      <dl className="grid grid-cols-1 gap-x-6 gap-y-3 sm:grid-cols-2 xl:grid-cols-3">
        {rows.map(([key, value]) => (
          <div key={key} className="border-t border-vd-border/60 pt-2">
            <dt className="text-xs text-vd-muted">{key}</dt>
            <dd className="mt-1 font-mono text-sm text-vd-fg tabular-nums">{value}</dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

export function NetworkReportCard() {
  const [report, setReport] = useState<Report>({});
  const [saved, setSaved] = useState(false);
  const [pending, setPending] = useState(false);
  const [feedback, setFeedback] = useState<UiText | null>(null);
  const [manual, setManual] = useState('');
  const generation = useRef(0);
  const live = hasTauriInternals();
  const uiActive = useActiveVisibility();
  useEffect(() => {
    if (!live || !uiActive) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const refresh = async () => {
      const ticket = generation.current;
      try {
        const r = await readHost();
        if (!disposed && ticket === generation.current) setReport((previous) => retainSnapshot(previous, r));
      } catch {
        if (!disposed && ticket === generation.current) setReport({});
      }
      if (!disposed) timer = setTimeout(refresh, 1500);
    };
    timer = setTimeout(() => {
      void refresh();
      void readController()
        .then((r) => {
          if (!disposed) setSaved(Boolean(r.count));
        })
        .catch(() => {});
    }, 150);
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [live, uiActive]);

  async function toggle() {
    if (pending || !report.session) return;
    setFeedback(null);
    setPending(true);
    generation.current++;
    try {
      const r = await query(false, false, report.session, !(report.active || report.armed));
      if (!r.changed) throw new Error();
      setReport(r);
    } catch {
      setFeedback({ id: 'trace.error' });
    } finally {
      generation.current++;
      setPending(false);
    }
  }

  async function copy(controller: boolean) {
    setFeedback(null);
    setManual('');
    try {
      const text = (await query(controller, true)).jsonl;
      if (!text) throw new Error();
      try {
        await navigator.clipboard.writeText(text);
        setFeedback({ id: 'trace.copied' });
      } catch {
        setManual(text);
      }
    } catch {
      setFeedback({ id: 'trace.error' });
    }
  }

  const canArm = report.session === '0000000000000000';
  const on = report.active || report.armed;
  const state = report.armed ? 'trace.armed' : report.active ? 'trace.active' : report.available ? 'trace.details' : canArm ? 'trace.armHint' : 'trace.offline';
  return (
    <Card className="space-y-4 p-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <h2 className="flex items-center gap-2 text-sm font-semibold text-vd-fg">
            <Activity aria-hidden className="size-4 text-vd-primary" />
            {tr('trace.title')}
          </h2>
          <p role="status" className="mt-1 text-xs text-vd-muted">
            {tr(state)}
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          {saved && (
            <Button size="sm" variant="outline" onClick={() => void copy(true)}>
              <Copy className="size-3.5" />
              {tr('trace.controllerCopy')}
            </Button>
          )}
          {!!report.count && (
            <Button size="sm" variant="outline" onClick={() => void copy(false)}>
              <Copy className="size-3.5" />
              {tr('trace.hostCopy')}
            </Button>
          )}
          <Button size="sm" variant={on ? 'secondary' : 'primary'} disabled={pending || !(canArm || report.available)} onClick={() => void toggle()}>
            {tr(on ? 'trace.stop' : canArm ? 'trace.arm' : 'trace.start')}
          </Button>
        </div>
      </div>
      {report.latest && <TraceMetrics pair={report.latest} />}
      <LiveNotice isError={!!feedback && 'id' in feedback && feedback.id === 'trace.error'}>{renderUiText(feedback)}</LiveNotice>
      {manual && <textarea readOnly value={manual} onFocus={(e) => e.currentTarget.select()} className="h-32 w-full rounded border border-vd-outline bg-vd-container p-2 font-mono text-xs text-vd-fg" aria-label={tr('trace.title')} />}
    </Card>
  );
}
