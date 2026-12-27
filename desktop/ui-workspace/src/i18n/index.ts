import { useSyncExternalStore } from 'react';
import english from './en.json';
import chinese from './zh-CN.json';

export type Language = 'system' | 'en' | 'zh-CN';
export type Locale = Exclude<Language, 'system'>;
export type Message = keyof typeof english;
const catalogs: Record<Locale, Record<Message, string>> = { en: english, 'zh-CN': chinese };

declare global {
  interface Window {
    __VV_LANGUAGE__?: Language;
    __VV_SYSTEM_LANGUAGE__?: Locale;
  }
}

export type UiText =
  | { id: Message; args?: unknown[] }
  | { raw: string };

const preferenceKey = 'vvremote-language';
const settingsKey = 'vvremote-open-language';

export function normalizeLanguage(value: unknown): Language {
  return value === 'en' || value === 'zh-CN' ? value : 'system';
}

export function resolveLocale(value: Language, system: string): Locale {
  return value === 'system' ? (/^zh(?:[-_]|$)/i.test(system) ? 'zh-CN' : 'en') : value;
}

function readChoice(): Language {
  try {
    return normalizeLanguage(localStorage.getItem(preferenceKey) ?? window.__VV_LANGUAGE__);
  } catch {
    return normalizeLanguage(window.__VV_LANGUAGE__);
  }
}

export let language: Language = readChoice();
export let locale: Locale = resolveLocale(
  language,
  window.__VV_SYSTEM_LANGUAGE__ ?? navigator.language,
);

const listeners = new Set<() => void>();
const refreshCallbacks = new Set<() => void>();
let languageListenerInstalled = false;

function notifyLanguageChanged() {
  document.documentElement.lang = locale;
  document.title = tr('nav.brand');
  for (const listener of listeners) listener();
  for (const cb of refreshCallbacks) cb();
}

export function subscribeLanguage(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function onLanguageRefresh(cb: () => void): () => void {
  refreshCallbacks.add(cb);
  return () => {
    refreshCallbacks.delete(cb);
  };
}

export function useI18n(): { language: Language; locale: Locale } {
  useSyncExternalStore(
    subscribeLanguage,
    () => `${language}:${locale}`,
    () => `${language}:${locale}`,
  );
  return { language, locale };
}

export function message(lang: Locale, id: Message, ...values: unknown[]) {
  const template = catalogs[lang][id];
  // User-provided names and addresses are always opaque interpolation arguments.
  return values.length ? template.replace(/\{(\d+)\}/g, (key, n) =>
    Number(n) < values.length ? String(values[Number(n)]) : key) : template;
}

export function tr(id: Message, ...values: unknown[]) {
  return message(locale, id, ...values);
}

export function renderUiText(value: UiText | null | undefined): string {
  if (!value) return '';
  return 'id' in value ? tr(value.id, ...(value.args ?? [])) : value.raw;
}

export function openLanguageSettings(): boolean {
  try {
    const reopen = sessionStorage.getItem(settingsKey) === '1';
    sessionStorage.removeItem(settingsKey);
    return reopen;
  } catch {
    return false;
  }
}

export function syncLanguageFromBackend(choice: Language, systemHint?: string) {
  const normalized = normalizeLanguage(choice);
  const nextLocale = resolveLocale(
    normalized,
    systemHint ?? navigator.language ?? window.__VV_SYSTEM_LANGUAGE__ ?? 'en',
  );
  if (normalized === language && nextLocale === locale) return;
  language = normalized;
  locale = nextLocale;
  try {
    localStorage.setItem(preferenceKey, normalized);
  } catch {
    // Ignore restricted WebView storage errors.
  }
  notifyLanguageChanged();
}

export async function changeLanguage(choice: Language) {
  const normalized = normalizeLanguage(choice);
  if (normalized === language) return;
  if ('__TAURI_INTERNALS__' in window) {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('set_desktop_language', { language: normalized });
  }
  syncLanguageFromBackend(normalized);
}

export function initializeLanguage() {
  document.documentElement.lang = locale;
  document.title = tr('nav.brand');
  if (!languageListenerInstalled) {
    languageListenerInstalled = true;
    window.addEventListener('languagechange', () => {
      if (language !== 'system') return;
      const next = resolveLocale('system', navigator.language);
      if (next !== locale) {
        locale = next;
        notifyLanguageChanged();
      }
    });
  }
}
