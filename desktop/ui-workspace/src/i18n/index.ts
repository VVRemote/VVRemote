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

export const language = readChoice();
export const locale = resolveLocale(language, window.__VV_SYSTEM_LANGUAGE__ ?? navigator.language);

export function message(lang: Locale, id: Message, ...values: unknown[]) {
  const template = catalogs[lang][id];
  // User-provided names and addresses are always opaque interpolation arguments.
  return values.length ? template.replace(/\{(\d+)\}/g, (key, n) =>
    Number(n) < values.length ? String(values[Number(n)]) : key) : template;
}

export function tr(id: Message, ...values: unknown[]) {
  return message(locale, id, ...values);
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

export async function changeLanguage(choice: Language) {
  if (choice === language) return;
  if ('__TAURI_INTERNALS__' in window) {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('set_desktop_language', { language: choice });
  }
  localStorage.setItem(preferenceKey, choice);
  sessionStorage.setItem(settingsKey, '1');
  // Recreate the workbench's static settings catalogs, leaving native sessions alone.
  location.reload();
}

export function initializeLanguage() {
  document.documentElement.lang = locale;
  document.title = tr('nav.brand');
  if (language === 'system') {
    window.addEventListener('languagechange', () => {
      if (resolveLocale('system', navigator.language) !== locale) location.reload();
    });
  }
}
