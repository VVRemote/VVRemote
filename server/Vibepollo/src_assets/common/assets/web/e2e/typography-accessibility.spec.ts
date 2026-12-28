import { localRoute, test, expect, type Page } from './fixtures';

async function installHostFixtures(page: Page) {
  await localRoute(page, '**/api/**', async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (!path.startsWith('/api/')) {
      await route.fallback();
      return;
    }
    let body: unknown = { status: true };
    if (path === '/api/auth/status') {
      body = { authenticated: true, login_required: false, credentials_configured: true };
    } else if (path === '/api/configLocale') {
      body = { locale: 'en' };
    } else if (path === '/api/csrf-token') {
      body = { csrf_token: 'test-token' };
    } else if (path === '/api/config') {
      body = {
        status: true,
        capture: 'kms',
        virtual_display_mode: 'per_client',
        port: 47989,
      };
    } else if (path === '/api/metadata') {
      body = {
        platform: 'linux',
        architecture: 'x86_64',
        providers: { steam: true, lutris: true, mangohud: true },
        version: '1.0.0',
        encoder_status: { state: 'ready', h264: true },
        virtual_display: { capable: true, ready: true, reason: '' },
        capture_status: {
          configured_backend: 'kms',
          observed_backend: 'kms',
          managed_event_driven: false,
          virtual_display_configured: true,
        },
        linux: { session_role: 'desktop' },
      };
    } else if (path === '/api/session/status') {
      body = {
        status: true,
        activeSessions: 0,
        appRunning: false,
        lastEncoderProbeFailed: false,
      };
    } else if (path === '/api/display-devices') {
      body = [{ device_id: 'HDMI-A-1', friendly_name: 'Local monitor', info: { active: true } }];
    } else if (path === '/api/clients/list') {
      body = {
        named_certs: [{ uuid: 'device-1', name: 'Living room', enabled: true, connected: false }],
      };
    } else if (path === '/api/clients/display-layout') {
      body = { version: 1, placements: {} };
    } else if (path === '/api/apps') {
      body = { apps: [{ name: 'Desktop', cmd: '' }] };
    } else if (/games|categories|sessions|history/.test(path)) {
      body = [];
    }
    await route.fulfill({ json: body });
  });
}

async function measureFontSizes(page: Page, selectors: Record<string, string>) {
  return page.evaluate((selMap) => {
    const out: Record<string, number | null> = {};
    for (const [key, selector] of Object.entries(selMap)) {
      const el = document.querySelector(selector);
      out[key] = el ? Number.parseFloat(getComputedStyle(el).fontSize) : null;
    }
    return out;
  }, selectors);
}

async function checkVisibleElementsForClipping(page: Page, selectors: string[]) {
  return page.evaluate((selList) => {
    const issues: string[] = [];
    for (const selector of selList) {
      const nodes = Array.from(document.querySelectorAll(selector));
      for (const el of nodes) {
        const style = getComputedStyle(el);
        if (style.display === 'none' || style.visibility === 'hidden') continue;
        const rect = el.getBoundingClientRect();
        if (rect.width === 0 || rect.height === 0) continue;
        const clipsHorizontal =
          (style.overflowX === 'hidden' || style.overflowX === 'clip') &&
          el.scrollWidth > el.clientWidth + 2;
        const clipsVertical =
          (style.overflowY === 'hidden' || style.overflowY === 'clip') &&
          el.scrollHeight > el.clientHeight + 2;
        if (clipsHorizontal || clipsVertical) {
          issues.push(
            `${selector} ("${(el.textContent || '').trim().slice(0, 40)}"): scroll=${el.scrollWidth}x${el.scrollHeight} client=${el.clientWidth}x${el.clientHeight}`,
          );
        }
      }
    }
    return issues;
  }, selectors);
}

test('200% browser root font size doubles computed typography without clipping (WCAG 1.4.4)', async ({
  page,
}) => {
  await installHostFixtures(page);

  // 1. Overview view
  await page.goto('/');
  await expect(page.locator('.readiness-panel h2')).toBeVisible();

  const overviewSelectors = {
    body: 'body',
    heading: '.readiness-panel h2',
    panelHeading: '.overview-panel h2',
    navLink: '.nav-link',
    hostHealthStrong: '.host-health strong',
    hostHealthSmall: '.host-health small',
    button: '.readiness-panel .vs-button, .readiness-panel .button',
  };

  const baseOverview = await measureFontSizes(page, overviewSelectors);
  if (process.env.CAPTURE_TYPOGRAPHY_SCREENSHOTS) {
    await page.screenshot({ path: test.info().outputPath('overview-100.png') });
  }
  await page.addStyleTag({ content: 'html { font-size: 32px !important; }' });
  const scaledOverview = await measureFontSizes(page, overviewSelectors);
  if (process.env.CAPTURE_TYPOGRAPHY_SCREENSHOTS) {
    await page.screenshot({ path: test.info().outputPath('overview-200.png') });
  }

  for (const [key, baseValue] of Object.entries(baseOverview)) {
    expect(baseValue, `expected baseline element for ${key}`).not.toBeNull();
    expect(scaledOverview[key], `expected scaled element for ${key}`).not.toBeNull();
    expect(
      scaledOverview[key]! / baseValue!,
      `${key} should scale to 2x at 32px root font-size (base=${baseValue}, scaled=${scaledOverview[key]})`,
    ).toBeCloseTo(2, 1);
  }

  const overviewClipping = await checkVisibleElementsForClipping(page, [
    '.host-health',
    '.host-health strong',
    '.host-health small',
    '.vs-status-badge',
    '.readiness-panel h2',
    '.overview-panel h2',
    '.nav-link',
  ]);
  expect(overviewClipping).toEqual([]);

  // Verify no vertical overlap between .host-health strong and small at 200%
  const hostHealthOverlap = await page.evaluate(() => {
    const strong = document.querySelector('.host-health strong');
    const small = document.querySelector('.host-health small');
    if (!strong || !small) return null;
    const sRect = strong.getBoundingClientRect();
    const smRect = small.getBoundingClientRect();
    return sRect.bottom > smRect.top + 1;
  });
  expect(hostHealthOverlap).toBe(false);

  // 2. Settings view (form controls, settings cards, status badges)
  await page.goto('/settings');
  await expect(page.locator('.vs-page-header__title')).toBeVisible();

  const settingsSelectors = {
    pageTitle: '.vs-page-header__title',
    sectionHeading: '.settings-section__heading h2, .settings-section__heading h3',
    settingLabel: '.vs-setting-row__label',
    selectControl: '.vs-select',
    statusBadge: '.vs-status-badge',
  };

  const baseSettings = await measureFontSizes(page, settingsSelectors);
  await page.addStyleTag({ content: 'html { font-size: 32px !important; }' });
  const scaledSettings = await measureFontSizes(page, settingsSelectors);
  if (process.env.CAPTURE_TYPOGRAPHY_SCREENSHOTS) {
    await page.screenshot({ path: test.info().outputPath('settings-200.png') });
  }

  for (const [key, baseValue] of Object.entries(baseSettings)) {
    expect(baseValue, `expected baseline settings element for ${key}`).not.toBeNull();
    expect(scaledSettings[key], `expected scaled settings element for ${key}`).not.toBeNull();
    expect(
      scaledSettings[key]! / baseValue!,
      `settings ${key} should scale to 2x at 32px root font-size (base=${baseValue}, scaled=${scaledSettings[key]})`,
    ).toBeCloseTo(2, 1);
  }

  const settingsClipping = await checkVisibleElementsForClipping(page, [
    '.host-health',
    '.host-health strong',
    '.host-health small',
    '.vs-status-badge',
    '.vs-setting-row__label',
    '.vs-setting-row__description',
  ]);
  expect(settingsClipping).toEqual([]);
});

test('WCAG 2.2 SC 1.4.12 text-spacing overrides produce zero clipped or overlapping labels', async ({
  page,
}) => {
  await installHostFixtures(page);

  const wcagTextSpacingCss = `
    * {
      line-height: 1.5 !important;
      letter-spacing: 0.12em !important;
      word-spacing: 0.16em !important;
    }
    p {
      margin-bottom: 2em !important;
    }
  `;

  for (const route of ['/', '/settings']) {
    await page.goto(route);
    await page.waitForLoadState('networkidle');
    await page.addStyleTag({ content: wcagTextSpacingCss });
    if (process.env.CAPTURE_TYPOGRAPHY_SCREENSHOTS && route === '/settings') {
      await page.screenshot({ path: test.info().outputPath('settings-text-spacing.png') });
    }

    const clippingIssues = await checkVisibleElementsForClipping(page, [
      '.host-health',
      '.host-health strong',
      '.host-health small',
      '.vs-status-badge',
      '.vs-setting-row__label',
      '.vs-setting-row__description',
      '.vs-button',
      '.button',
      '.nav-link',
    ]);
    expect(clippingIssues, `clipping detected on ${route} under SC 1.4.12 overrides`).toEqual([]);

    // Verify .host-health strong and small do not overlap vertically
    const overlap = await page.evaluate(() => {
      const strong = document.querySelector('.host-health strong');
      const small = document.querySelector('.host-health small');
      if (!strong || !small) return false;
      const sRect = strong.getBoundingClientRect();
      const smRect = small.getBoundingClientRect();
      return sRect.bottom > smRect.top + 1;
    });
    expect(overlap, `.host-health text overlap on ${route}`).toBe(false);

    // Verify .vs-status-badge allows wrapping (white-space is not nowrap)
    const nowrapBadges = await page.evaluate(() => {
      return Array.from(document.querySelectorAll('.vs-status-badge'))
        .filter((el) => getComputedStyle(el).whiteSpace === 'nowrap')
        .map((el) => (el.textContent || '').trim());
    });
    expect(nowrapBadges, `.vs-status-badge should allow wrapping on ${route}`).toEqual([]);
  }
});
