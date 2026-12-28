import type { SettingsField } from '../configs/settingsSchema.ts';
import { networkPortError, networkPortErrorKey } from './network.ts';

export function acknowledgeSettings(
  original: Record<string, unknown>,
  submitted: Record<string, unknown>,
): Record<string, unknown> {
  return { ...original, ...submitted };
}

export function settingError(field: SettingsField | undefined, value: unknown): string | undefined {
  if (!field) return;
  if (field.key === 'port') return networkPortErrorKey(networkPortError(value));
  // Validate the whole edited list before serialization. Filtering a partial
  // row would mark unsent edits as saved when the patch is acknowledged.
  if (field.kind === 'command-preparations' || field.kind === 'server-commands') {
    const server = field.kind === 'server-commands';
    const filled = (part: unknown) => typeof part === 'string' && part.trim().length > 0;
    const complete =
      Array.isArray(value) &&
      value.every((row) =>
        server ? filled(row?.name) && filled(row?.cmd) : filled(row?.do) || filled(row?.undo),
      );
    if (!complete)
      return server ? 'ui.settings.validation.serverCommand' : 'ui.settings.validation.prepCommand';
    return;
  }
  if (value === '' || value == null) return;
  if (field.kind === 'number' || field.kind === 'duration') {
    const number = Number(value);
    // The browser only checks mounted inputs. Match the number field's step
    // after changing categories as well, allowing decimal rounding noise.
    const steps = (number - (field.min ?? 0)) / (field.step ?? 1);
    if (
      !Number.isFinite(number) ||
      (field.kind === 'number' && Math.abs(steps - Math.round(steps)) > 1e-8) ||
      (field.min != null && number < field.min) ||
      (field.max != null && number > field.max)
    )
      return 'ui.settings.validation.number';
  }
  if (field.key === 'dd_manual_resolution' && !/^[1-9]\d*x[1-9]\d*$/i.test(String(value).trim()))
    return 'ui.settings.validation.resolution';
  if (['keybindings', 'dd_snapshot_exclude_devices'].includes(field.key)) {
    try {
      if (!Array.isArray(typeof value === 'string' ? JSON.parse(value) : value))
        return 'ui.settings.validation.array';
    } catch {
      return 'ui.settings.validation.array';
    }
  }
}

export function configBoolean(value: unknown, fallback = false): boolean {
  if (value == null) return fallback;
  return (
    value === true || ['1', 'true', 'enabled', 'yes', 'on'].includes(String(value).toLowerCase())
  );
}

export function linuxVirtualCaptureWarning(platform: string, capture: unknown): boolean {
  return (
    platform.toLowerCase() === 'linux' &&
    typeof capture === 'string' &&
    capture !== '' &&
    capture !== 'kms'
  );
}
