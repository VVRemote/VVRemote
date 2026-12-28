export function generateRandomPin6(): string {
  const buf = new Uint32Array(1);
  if (typeof crypto !== 'undefined' && crypto.getRandomValues) {
    crypto.getRandomValues(buf);
  } else {
    buf[0] = Math.floor(Math.random() * 1_000_000);
  }
  return String(buf[0] % 1_000_000).padStart(6, '0');
}

export function normalizeQuickTarget(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.startsWith('vsp://')) return trimmed;
  if (trimmed.startsWith('[')) return trimmed.includes(']:') ? trimmed : `${trimmed}:47999`;
  return trimmed.includes(':') ? trimmed : `${trimmed}:47999`;
}
