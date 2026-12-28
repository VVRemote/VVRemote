import { ref } from 'vue';
import { createI18n, type I18n, type LocaleMessageValue } from 'vue-i18n';
import { apiPatch } from '@/api/client';

type LocaleMessages = Record<string, LocaleMessageValue>;

interface LocaleResponse {
  locale?: string;
}

export interface UiLocaleChoice {
  backendCode: 'zh' | 'zh_TW' | 'en';
  labelKey: string;
}

export const SUPPORTED_UI_LOCALES: readonly UiLocaleChoice[] = [
  { backendCode: 'zh', labelKey: 'ui.shell.language_zh' },
  { backendCode: 'zh_TW', labelKey: 'ui.shell.language_zh_tw' },
  { backendCode: 'en', labelKey: 'ui.shell.language_en' },
] as const;

const LOCALE_STORAGE_KEY = 'vibepollo.ui.locale';

export const activeBackendLocale = ref<string>('en');
let sharedI18n: I18n<Record<string, LocaleMessages>, Record<string, never>, Record<string, never>, string, false> | null =
  null;

async function loadJson(path: string): Promise<LocaleMessages> {
  const response = await fetch(path, {
    credentials: 'same-origin',
    headers: { Accept: 'application/json' },
  });
  if (!response.ok) throw new Error('locale-catalog-unavailable');
  return (await response.json()) as LocaleMessages;
}

function mergeMessages(base: LocaleMessages, overlay: LocaleMessages): LocaleMessages {
  const result: LocaleMessages = { ...base };
  for (const [key, value] of Object.entries(overlay)) {
    const existing = result[key];
    result[key] =
      value &&
      typeof value === 'object' &&
      !Array.isArray(value) &&
      existing &&
      typeof existing === 'object' &&
      !Array.isArray(existing)
        ? mergeMessages(existing as LocaleMessages, value as LocaleMessages)
        : value;
  }
  return result;
}

const catalogs = new Map<string, Promise<LocaleMessages>>();

function loadCatalog(name: string): Promise<LocaleMessages> {
  const cached = catalogs.get(name);
  if (cached) return cached;
  const request = loadJson(`${import.meta.env.BASE_URL}assets/locale/${name}.json`).catch((error) => {
    catalogs.delete(name);
    throw error;
  });
  catalogs.set(name, request);
  return request;
}

async function loadMessages(locale: string): Promise<LocaleMessages> {
  const name = encodeURIComponent(locale);
  const hasInterface = SUPPORTED_UI_LOCALES.some((item) => item.backendCode === locale);
  const [base, ui] = await Promise.all([
    loadCatalog(name),
    hasInterface ? loadCatalog(`ui/${name}`).catch(() => ({})) : {},
  ]);
  return mergeMessages(base, ui);
}

async function resolveMessages(preferred: string | Promise<string>) {
  const [english, overlays] = await Promise.all([
    loadMessages('en'),
    Promise.resolve(preferred).then((locale) => {
      // Merge in fallback order, regardless of which request finishes first.
      const codes = locale === 'zh_TW' ? ['zh', 'zh_TW'] : locale === 'en' ? [] : [locale];
      return Promise.all(
        codes.map(async (code) => ({ code, messages: await loadMessages(code).catch(() => null) })),
      );
    }),
  ]);
  let effectiveBackend = 'en';
  let loaded = english;
  for (const overlay of overlays) {
    if (!overlay.messages) continue;
    loaded = mergeMessages(loaded, overlay.messages);
    effectiveBackend = overlay.code;
  }
  return { english, loaded, effectiveBackend };
}

const KNOWN_BACKEND_LOCALES: Record<string, string> = {
  bg: 'bg', cs: 'cs', de: 'de', el: 'el', en: 'en', en_gb: 'en_GB', en_us: 'en_US',
  es: 'es', fr: 'fr', hu: 'hu', it: 'it', ja: 'ja', ko: 'ko', pl: 'pl',
  pt: 'pt', pt_br: 'pt_BR', ru: 'ru', sv: 'sv', tr: 'tr', uk: 'uk', vi: 'vi',
  zh: 'zh', zh_tw: 'zh_TW',
};

export function normalizeBackendLocale(raw: string | null | undefined): string {
  const cleaned = (raw ?? '').trim();
  if (!cleaned) return '';
  const lower = cleaned.toLowerCase().replace(/-/g, '_');
  if (lower === 'zh_tw' || lower === 'zh_hk' || lower === 'zh_mo' || lower.includes('hant')) {
    return 'zh_TW';
  }
  if (lower === 'zh' || lower === 'zh_cn' || lower === 'zh_sg' || lower.startsWith('zh_')) {
    return 'zh';
  }
  if (lower in KNOWN_BACKEND_LOCALES) return KNOWN_BACKEND_LOCALES[lower];
  const primary = lower.split('_')[0];
  if (primary in KNOWN_BACKEND_LOCALES) return KNOWN_BACKEND_LOCALES[primary];
  return '';
}

function detectBrowserPreferredBackendLocale(): string {
  if (typeof navigator === 'undefined') return 'en';
  const candidates = [...(navigator.languages ?? []), navigator.language].filter(Boolean);
  for (const candidate of candidates) {
    const mapped = normalizeBackendLocale(candidate);
    if (mapped) return mapped;
  }
  return 'en';
}

function readStoredBackendLocale(): string {
  try {
    return normalizeBackendLocale(window.localStorage.getItem(LOCALE_STORAGE_KEY));
  } catch {
    return '';
  }
}

function writeStoredBackendLocale(backendLocale: string): void {
  try {
    window.localStorage.setItem(LOCALE_STORAGE_KEY, backendLocale);
  } catch {
    // Ignore private-browsing storage restrictions.
  }
}

async function configuredLocale(): Promise<string> {
  try {
    const response = await fetch('/api/configLocale', {
      credentials: 'same-origin',
      headers: { Accept: 'application/json' },
    });
    if (!response.ok) return '';
    const payload = (await response.json()) as LocaleResponse;
    return normalizeBackendLocale(payload.locale);
  } catch {
    return '';
  }
}

function browserLocaleTag(locale: string): string {
  return locale === 'zh' ? 'zh-CN' : locale.replace(/_/g, '-');
}

export async function switchVibepolloLocale(
  nextRawLocale: string,
  persistToServer = true,
): Promise<void> {
  const backendLocale = normalizeBackendLocale(nextRawLocale) || 'en';
  if (!sharedI18n) return;

  const { loaded, effectiveBackend } = await resolveMessages(backendLocale);
  const tag = browserLocaleTag(effectiveBackend);
  sharedI18n.global.setLocaleMessage(tag, loaded);
  sharedI18n.global.locale.value = tag;
  activeBackendLocale.value = effectiveBackend;
  document.documentElement.lang = tag;
  writeStoredBackendLocale(effectiveBackend);

  if (persistToServer) {
    try {
      await apiPatch('/api/config', { locale: effectiveBackend });
    } catch {
      // Unauthenticated login screen or offline host: localStorage already saved user preference.
    }
  }
}

async function preferredLocale(): Promise<string> {
  const stored = readStoredBackendLocale();
  if (stored) return stored;
  const serverConfigured = await configuredLocale();
  return serverConfigured && serverConfigured !== 'en'
    ? serverConfigured
    : detectBrowserPreferredBackendLocale();
}

export async function createVibepolloI18n() {
  const { english, loaded, effectiveBackend } = await resolveMessages(preferredLocale());
  const activeTag = browserLocaleTag(effectiveBackend);
  const messages: Record<string, LocaleMessages> = { en: english, [activeTag]: loaded };
  activeBackendLocale.value = effectiveBackend;
  document.documentElement.lang = activeTag;
  const instance = createI18n({
    legacy: false,
    locale: activeTag,
    fallbackLocale: 'en',
    fallbackWarn: false,
    missingWarn: false,
    messages,
  });
  sharedI18n = instance;
  return instance;
}
