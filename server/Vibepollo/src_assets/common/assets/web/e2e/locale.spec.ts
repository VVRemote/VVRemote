import { expect, localRoute, test, type Page } from './fixtures';

const uuid = '22222222-2222-4222-8222-222222222222';

async function mockHost(page: Page, authenticated = false) {
  await localRoute(page, '**/api/**', async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (!path.startsWith('/api/')) return route.fallback();
    let json: unknown = { status: true };
    if (path === '/api/configLocale') json = { locale: 'zh-Hant-TW' };
    else if (path === '/api/auth/status')
      json = { authenticated, login_required: !authenticated, credentials_configured: true };
    else if (path === '/api/csrf-token') json = { csrf_token: 'locale-fixture' };
    else if (path === '/api/metadata')
      json = { platform: 'linux', has_nvidia_gpu: true, rtx_hdr_supported: true };
    else if (path === '/api/apps')
      json = {
        apps: [
          {
            uuid,
            name: 'HDR',
            'config-overrides': { rtx_hdr: true, rtx_hdr_peak_brightness: 1000 },
          },
        ],
      };
    else if (path === '/api/apps/rtx_hdr/live') json = { status: false };
    else if (path.endsWith('/games') || path === '/api/display-devices') json = [];
    await route.fulfill({ json });
  });
}

test('loads fallback catalogs in parallel and reuses them across language switches', async ({
  page,
}) => {
  await mockHost(page);
  const requests: string[] = [];
  let release!: () => void;
  const barrier = new Promise<void>((resolve) => (release = resolve));
  await localRoute(page, '**/assets/locale/**', async (route) => {
    requests.push(new URL(route.request().url()).pathname.slice('/assets/locale/'.length));
    await barrier;
    await route.continue();
  });
  await page.goto('/', { waitUntil: 'commit' });
  // Neither the English base nor an overlay can complete before all six requests start.
  const expected = [
    'en.json',
    'ui/en.json',
    'ui/zh.json',
    'ui/zh_TW.json',
    'zh.json',
    'zh_TW.json',
  ];
  try {
    await expect.poll(() => requests.slice().sort()).toEqual(expected);
  } finally {
    release();
  }
  const language = page.locator('.locale-switcher__select');
  await expect(page.locator('html')).toHaveAttribute('lang', 'zh-TW');
  await expect(page.locator('#auth-title')).toHaveText('登入');
  await expect(language).toHaveAccessibleName('介面語言');
  for (const [code, heading] of [
    ['en', 'Login'],
    ['zh', '登录'],
    ['zh_TW', '登入'],
  ]) {
    await language.selectOption(code);
    await expect(page.locator('#auth-title')).toHaveText(heading);
  }
  expect(requests.sort()).toEqual(expected);
});

test('a missing Traditional Chinese overlay keeps translated base strings and retries later', async ({
  page,
}) => {
  await mockHost(page);
  await page.addInitScript(() => localStorage.setItem('vibepollo.ui.locale', 'zh_TW'));
  await page.route('**/assets/locale/ui/zh_TW.json', (route) => route.fulfill({ status: 404 }), {
    times: 1,
  });
  await page.goto('/');
  const language = page.locator('.locale-switcher__select');
  await expect(page.locator('#auth-title')).toHaveText('登入');
  await expect(language).toHaveAccessibleName('界面语言');
  await language.selectOption('en');
  await expect(page.locator('#auth-title')).toHaveText('Login');
  await language.selectOption('zh_TW');
  await expect(language).toHaveAccessibleName('介面語言');
});

test('falls back to English for missing UI catalogs without losing Traditional Chinese labels', async ({
  page,
}) => {
  await mockHost(page);
  await localRoute(page, '**/assets/locale/ui/zh*.json', (route) => route.fulfill({ status: 404 }));
  await page.goto('/');
  await expect(page.locator('#auth-title')).toHaveText('登入');
  await expect(page.locator('.locale-switcher__select')).toHaveAccessibleName('Language');
});

test('RTX HDR live tuning reports a localized failure and uses Chinese for missing fields', async ({
  page,
}) => {
  await mockHost(page, true);
  await page.goto(`/library/${uuid}`);
  const section = page.locator('section[aria-labelledby="rtx-hdr-heading"]');
  await expect(section.locator('h2')).toHaveText('RTX HDR 校准');
  await section.getByRole('spinbutton', { name: '峰值亮度 (nits)' }).fill('1500');
  await expect(section).toContainText('無法將 RTX HDR 變更套用到作用中的串流。');
});
