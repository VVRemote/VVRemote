import { tr } from '@/i18n';
import { clsx, type ClassValue } from 'clsx';
import { twMerge } from 'tailwind-merge';

export function cn(...inputs: ClassValue[]): string {
  return twMerge(clsx(inputs));
}

export function formatEd25519Fingerprint(hex64: string): string {
  const clean = hex64.trim().toLowerCase();
  if (clean.length < 16) return clean || tr('errors.notReady');
  return `${clean.slice(0, 8)} · ${clean.slice(8, 16)} … ${clean.slice(-8)}`;
}

export function formatBitrateMbps(kbps: number): string {
  if (!Number.isFinite(kbps) || kbps <= 0) return '0 Mbps';
  return `${(kbps / 1000).toFixed(kbps >= 10000 ? 0 : 1)} Mbps`;
}

export function formatMicrosToMs(us: number): string {
  if (!Number.isFinite(us) || us <= 0) return '0.00 ms';
  return `${(us / 1000).toFixed(2)} ms`;
}
