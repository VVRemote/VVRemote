import { describe, expect, it } from 'vitest';
import en from '@/i18n/en.json';
import zh from '@/i18n/zh-CN.json';
import { loadCatalog, message, normalizeLanguage, resolveLocale, type Message } from '@/i18n';

const params = (v: string) => v.match(/\{\d+\}/g)?.sort() ?? [];

describe('desktop localization', () => {
  it('uses stable semantic IDs and the same placeholders in both catalogs', () => {
    expect(Object.keys(zh).sort()).toEqual(Object.keys(en).sort());
    for (const id of Object.keys(en) as Message[]) {
      expect(id).toMatch(/^[a-z][a-zA-Z0-9]*\.[a-z][a-zA-Z0-9]*$/);
      expect(zh[id].trim(), id).not.toBe('');
      expect(en[id].trim(), id).not.toBe('');
      expect(en[id], id).not.toMatch(/[\u3400-\u9fff]/);
      expect(params(en[id]), id).toEqual(params(zh[id]));
    }
  });

  it('does not reinterpret user content and can reorder arguments', async () => {
    await Promise.all([loadCatalog('en'), loadCatalog('zh-CN')]);
    expect(message('en', 'diagnostics.directCount', 6, 3)).toBe('3 of 6 devices connected directly');
    expect(message('zh-CN', 'diagnostics.directCount', 6, 3)).toBe('6 台设备中 3 台直连');
    expect(message('en', 'devices.appsFor', '设计机 $& {0}')).toBe('Apps on 设计机 $& {0}');
  });

  it('follows the system unless the user chooses a language', () => {
    expect(normalizeLanguage('de')).toBe('system');
    expect(resolveLocale('system', 'zh-Hans-CN')).toBe('zh-CN');
    expect(resolveLocale('system', 'en-US')).toBe('en');
    expect(resolveLocale('system', 'fr-FR')).toBe('en');
    expect(resolveLocale('en', 'zh-CN')).toBe('en');
    expect(resolveLocale('zh-CN', 'en-US')).toBe('zh-CN');
  });
});
