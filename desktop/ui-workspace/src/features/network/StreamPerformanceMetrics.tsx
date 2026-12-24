import { tr } from '@/i18n';
import { formatMicrosToMs } from '@/lib/utils';

type Props = { data: Record<string, number> };

export function StreamPerformanceMetrics({ data }: Props) {
  if (!data.requested_fps) return null;
  if (data.experiment_duration_ms) return null;
  const engine = data.video_engine_permille;
  const rate = data.active_fps || data.requested_fps;
  const video = (data.video_fps_x100 ?? 0) / 100;
  const patches = (data.patch_fps_x100 ?? 0) / 100;
  const mode = data.desktop_idle ? tr('metrics.idle') : data.large_motion ? tr('metrics.motion')
    : patches > 0 ? tr('metrics.regionUpdates') : tr('metrics.region');
  const load = engine == null || engine < 0 ? tr('metrics.noSamples') : `${(engine / 10).toFixed(1)}%`;
  const info = [
    [tr('metrics.engine'), load, tr('metrics.encoder', mode)],
    [tr('metrics.sendRate'), `${video.toFixed(1)} fps`, tr('metrics.patches', patches.toFixed(1))],
    [tr('metrics.limit'), `${rate} fps`, tr('metrics.requested', data.requested_fps)],
    [tr('metrics.deadline'), formatMicrosToMs(Math.floor(800000 / rate)), tr('metrics.headroom')],
  ];
  return (
    <section aria-label={tr('metrics.title')} className="rounded-md border border-vd-border/80 bg-vd-container p-3">
      <dl className="grid grid-cols-2 gap-4 lg:grid-cols-4">
        {info.map(([label, value, detail]) => (
          <div key={label}>
            <dt className="text-xs text-vd-muted">{label}</dt>
            <dd className="my-1 font-mono text-base font-semibold tabular-nums text-vd-fg">{value}</dd>
            <dd className="text-xs text-vd-muted">{detail}</dd>
          </div>
        ))}
      </dl>
      <p className="mt-3 border-t border-vd-border/70 pt-2 text-xs tabular-nums text-vd-muted">
        {tr('metrics.summary',
            data.video_frames ?? data.frames_admitted ?? 0, data.keyframes ?? 0,
            data.budget_misses ?? 0, data.idle_skipped ?? 0, data.lan_patch_count ?? 0)}
      </p>
    </section>
  );
}
