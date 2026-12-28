import { tr } from '@/i18n';
import { Switch, Button } from '@/components/ui/Primitives';
import { performanceExperiments } from '@/features/host/performanceExperiments';
import type { StreamPresetState } from '@/store/workbenchTypes';

export function switchExperiment(value: number, bit: number, checked: boolean) {
  if (!checked) return value & ~bit;
  const patches = 8 | 32 | 64;
  const excludes = bit === 128 ? patches : (bit & patches) !== 0 ? 128 : 0;
  return (value & ~excludes) | bit;
}

export function ControllerExperiments({
  current,
  global,
  capabilities,
  save,
}: {
  current: StreamPresetState;
  global?: number;
  capabilities?: number;
  save: (bits: number) => void;
}) {
  const requested = current.experimentRequests;
  // 0x10 is negotiated by the codec dropdown even when every experiment is off.
  const effective = Math.max(0, requested >= 0 ? requested : (global ?? 0)) & ~0x10;
  const status = requested < 0 && global !== undefined ? tr('experiments.inherit') : tr('experiments.selectedCount', performanceExperiments.filter((item) => (effective & item.bit) !== 0).length);
  return (
    <details className="border-t border-vd-border/80 pt-3">
      <summary className="cursor-pointer text-sm font-medium text-vd-fg">
        {tr('experiments.heading')} <span className="ml-2 text-xs text-vd-muted">{status}</span>
      </summary>
      <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
        <p className="max-w-prose text-xs leading-relaxed text-vd-muted">{tr('experiments.hint')}</p>
        <div className="flex gap-2">
          {global !== undefined && (
            <Button variant="outline" size="xs" disabled={requested < 0} onClick={() => save(-1)}>
              {tr('experiments.restoreDefaults')}
            </Button>
          )}
          <Button variant="outline" size="xs" disabled={requested >= 0 && effective === 0} onClick={() => save(0)}>
            {tr('experiments.disableAll')}
          </Button>
        </div>
      </div>
      <div className="grid gap-x-6 md:grid-cols-2">
        {performanceExperiments.map(({ bit, name, description }, i) => {
          const unsupported = global !== undefined && capabilities !== undefined && (capabilities & bit) === 0;
          return (
            <div key={bit} className="flex items-center justify-between gap-4 border-b border-vd-border/60 py-3">
              <div>
                <span className="text-[0.8125rem] font-medium text-vd-fg">
                  {i + 1}. {name} · Beta
                </span>
                {unsupported ? (
                  <span className="ml-2 text-xs text-vd-muted">{tr('experiments.unsupported')}</span>
                ) : (
                  global !== undefined && capabilities === undefined && <span className="ml-2 text-xs text-vd-muted">{tr('experiments.pending')}</span>
                )}
                <p id={`experiment-hint-${bit}`} className="mt-1 text-xs text-vd-muted">
                  {description}
                </p>
              </div>
              <Switch
                checked={!unsupported && (effective & bit) !== 0}
                disabled={unsupported}
                ariaLabel={tr('experiments.requestFeature', name)}
                aria-describedby={`experiment-hint-${bit}`}
                onCheckedChange={(on) => save(switchExperiment(effective, bit, on))}
              />
            </div>
          );
        })}
      </div>
    </details>
  );
}
