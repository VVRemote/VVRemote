import { serializeCommandRows, serializeServerCommandRows } from '@/utils/v2Parity';

export function serializeSettingSaveValue(
  key: string,
  value: unknown,
  hostPlatform: string,
): unknown {
  if (key === 'global_prep_cmd') {
    return serializeCommandRows(value, hostPlatform).filter(
      (row) => row.do.trim() || row.undo.trim(),
    );
  }
  if (key === 'server_cmd') {
    return serializeServerCommandRows(value, hostPlatform).filter(
      (row) => row.name.trim() && row.cmd.trim(),
    );
  }
  if (
    ['keybindings', 'dd_snapshot_exclude_devices'].includes(key) &&
    typeof value === 'string' &&
    value.trim()
  ) {
    return JSON.parse(value);
  }
  if (['vsp_authorized_keys', 'easytier_peers'].includes(key) && typeof value === 'string') {
    const items = value
      .split(/[\r\n;]+/)
      .map((item) => item.trim())
      .filter(Boolean);
    return items.length > 0 ? items.join('; ') : null;
  }
  return value === '' ? null : value;
}

export function normalizeLoadedSettings(
  configured: Record<string, unknown>,
): Record<string, unknown> {
  const normalized = { ...configured };
  const logLevels: Record<string, number> = {
    verbose: 0,
    debug: 1,
    info: 2,
    warning: 3,
    error: 4,
    fatal: 5,
    none: 6,
  };
  const configuredLevel = String(normalized.min_log_level ?? '').toLocaleLowerCase();
  if (configuredLevel in logLevels) normalized.min_log_level = logLevels[configuredLevel];
  if (normalized.frame_limiter_provider === 'nvidia_control_panel') {
    normalized.frame_limiter_provider = 'nvidia-control-panel';
  }
  if (typeof normalized.dd_mode_remapping === 'string') {
    if (!normalized.dd_mode_remapping.trim()) {
      normalized.dd_mode_remapping = {
        mixed: [],
        resolution_only: [],
        refresh_rate_only: [],
      };
    } else {
      try {
        const parsed = JSON.parse(normalized.dd_mode_remapping);
        if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
          normalized.dd_mode_remapping = parsed;
        }
      } catch {
        // Retain malformed persisted data so the editor can block a destructive overwrite.
      }
    }
  }
  if (typeof normalized.vsp_authorized_keys === 'string' && normalized.vsp_authorized_keys.includes(';')) {
    normalized.vsp_authorized_keys = normalized.vsp_authorized_keys
      .split(/\s*;\s*/)
      .filter(Boolean)
      .join('\n');
  }
  return normalized;
}
