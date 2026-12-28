// Readers share the active IPC call. A write or a native invalidation that
// arrives during the read requires one more snapshot after that call settles.
export function sharedRefresh<T>(read: (superseded: () => boolean) => Promise<T>) {
  let active: Promise<T> | undefined;
  let changed = false;
  async function run() {
    try {
      for (;;) {
        changed = false;
        try {
          const value = await read(() => changed);
          if (!changed) return value;
        } catch (error) {
          if (!changed) throw error;
        }
      }
    } finally {
      active = undefined;
    }
  }
  return (reason?: 'changed') => {
    if (active && reason === 'changed') changed = true;
    if (!active) active = run();
    return active;
  };
}

// Tauri returns freshly decoded JSON even for unchanged snapshots. Keep
// the old reference so unrelated selector subscribers can skip the update.
function sameSnapshot(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (!a || !b || typeof a !== 'object' || typeof b !== 'object') return false;
  if (Array.isArray(a)) {
    return Array.isArray(b) && a.length === b.length && a.every((v, i) => sameSnapshot(v, b[i]));
  }
  if (Array.isArray(b)) return false;
  const prev = a as Record<string, unknown>;
  const next = b as Record<string, unknown>;
  const keys = Object.keys(prev);
  return keys.length === Object.keys(next).length && keys.every((key) => Object.hasOwn(next, key) && sameSnapshot(prev[key], next[key]));
}

export function retainSnapshot<T>(previous: T, next: T): T {
  return sameSnapshot(previous, next) ? previous : next;
}

export function sanitizeBootstrapError(error: unknown, fallback: string): string {
  const raw = error instanceof Error ? error.message : typeof error === 'string' ? error : '';
  // Pairing URLs may contain a room invitation. Do not echo them into diagnostics.
  if (/vsp:\/\//i.test(raw)) return fallback;
  const cleaned = raw
    // biome-ignore lint/suspicious/noControlCharactersInRegex: intentionally strip control characters from diagnostics
    .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  if (!cleaned) return fallback;
  return cleaned.length > 500 ? `${cleaned.slice(0, 497)}...` : cleaned;
}

export function sanitizeBootstrapWarnings(warnings: unknown): string[] {
  if (!Array.isArray(warnings)) return [];
  const seen = new Set<string>();
  const result: string[] = [];
  for (const entry of warnings) {
    if (typeof entry !== 'string') continue;
    const cleaned = sanitizeBootstrapError(entry, '');
    if (!cleaned || seen.has(cleaned)) continue;
    seen.add(cleaned);
    result.push(cleaned);
  }
  return result;
}
