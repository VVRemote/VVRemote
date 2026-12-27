import { localRoute, test, expect, type Page } from './fixtures';

interface OcclusionViolation {
  tag: string;
  id: string;
  text: string;
  rect: { top: number; bottom: number; height: number };
  overlay: { selector: string; top: number; bottom: number; position: string };
}

async function installHostFixtures(page: Page) {
  const apps = Array.from({ length: 18 }, (_, index) => ({
    name: `Sample Game ${String(index + 1).padStart(2, '0')}`,
    uuid: `app-uuid-${index + 1}`,
    cmd: `/usr/bin/game-${index + 1}`,
    'working-dir': '/games',
    'image-path': '',
    'config-overrides': {},
  }));

  await localRoute(page, '**/api/**', async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (!path.startsWith('/api/')) {
      await route.fallback();
      return;
    }

    const method = route.request().method();
    let body: unknown = { status: true };

    if (path === '/api/auth/status') {
      body = { authenticated: true, login_required: false, credentials_configured: true };
    } else if (path === '/api/configLocale') {
      body = { locale: 'en' };
    } else if (path === '/api/csrf-token') {
      body = { csrf_token: 'test-token' };
    } else if (path === '/api/config') {
      body =
        method === 'PATCH'
          ? { status: true, deferred: true, restartRequired: false }
          : {
              status: true,
              capture: 'kms',
              virtual_display_mode: 'per_client',
              pyrowave: true,
              stream_audio: true,
              gamepad: 'auto',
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
      body = { status: true, activeSessions: 0, appRunning: false, lastEncoderProbeFailed: false };
    } else if (path === '/api/display-devices') {
      body = [{ device_id: 'HDMI-A-1', friendly_name: 'Local monitor', info: { active: true } }];
    } else if (path === '/api/clients/list') {
      body = {
        named_certs: [
          {
            uuid: 'device-1',
            name: 'Living Room TV',
            enabled: true,
            connected: false,
            perm: 0x3f,
            do_cmds: [],
            undo_cmds: [],
            config_overrides: {},
          },
          {
            uuid: 'device-2',
            name: 'Bedroom Handheld',
            enabled: true,
            connected: false,
            perm: 0x3f,
            do_cmds: [],
            undo_cmds: [],
            config_overrides: {},
          },
        ],
      };
    } else if (path === '/api/clients/display-layout') {
      body = { version: 1, placements: {} };
    } else if (path === '/api/apps') {
      body = { apps };
    } else if (path === '/api/auth/sessions') {
      body = {
        sessions: Array.from({ length: 12 }, (_, index) => ({
          id: `session-${index + 1}`,
          username: 'admin',
          current: index === 0,
          created_at: '2026-12-27T12:00:00Z',
          last_seen_at: '2026-12-27T13:00:00Z',
          user_agent: `Mozilla/5.0 Device ${index + 1}`,
          ip_address: `192.168.1.${10 + index}`,
        })),
      };
    } else if (/games|categories|sessions|history/.test(path)) {
      body = [];
    }

    await route.fulfill({ json: body });
  });
}

/**
 * Checks whether the currently focused element is obscured by any visible
 * position: fixed or position: sticky bar (WCAG 2.2 SC 2.4.11).
 */
async function checkActiveElementNotObscured(page: Page): Promise<OcclusionViolation | null> {
  return page.evaluate(() => {
    const active = document.activeElement as HTMLElement | null;
    if (!active || active === document.body || active === document.documentElement) return null;

    const activeRect = active.getBoundingClientRect();
    if (activeRect.width <= 0 || activeRect.height <= 0) return null;

    const activeStyle = window.getComputedStyle(active);
    const activeZ = Number.parseInt(activeStyle.zIndex, 10);

    const overlays = Array.from(document.querySelectorAll<HTMLElement>('*')).filter((el) => {
      if (el === active || el.contains(active) || active.contains(el)) return false;
      const style = window.getComputedStyle(el);
      if (style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') {
        return false;
      }
      if (style.position !== 'fixed' && style.position !== 'sticky') return false;
      if (style.pointerEvents === 'none') return false;
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return false;
      // Ignore full-height sidebars that do not horizontally overlap the active element.
      const horizOverlap =
        Math.min(activeRect.right, rect.right) - Math.max(activeRect.left, rect.left);
      if (horizOverlap <= 0) return false;
      // If the active element itself is positioned above the overlay (e.g. .vs-skip-link z-index: 100),
      // it is not obscured by the overlay.
      const overlayZ = Number.parseInt(style.zIndex, 10);
      if (
        (activeStyle.position === 'fixed' || activeStyle.position === 'sticky') &&
        Number.isFinite(activeZ) &&
        (!Number.isFinite(overlayZ) || activeZ > overlayZ)
      ) {
        return false;
      }
      return true;
    });

    for (const overlay of overlays) {
      const overlayRect = overlay.getBoundingClientRect();
      const verticalOverlap =
        Math.min(activeRect.bottom, overlayRect.bottom) - Math.max(activeRect.top, overlayRect.top);
      // Fail if the overlay covers >= 90% of the focused element's height (WCAG 2.2 SC 2.4.11)
      // or significantly overlaps it vertically.
      if (verticalOverlap >= activeRect.height * 0.5) {
        const style = window.getComputedStyle(overlay);
        return {
          tag: active.tagName.toLowerCase(),
          id: active.id || active.className.toString().slice(0, 40),
          text: (active.textContent || '').trim().slice(0, 40),
          rect: {
            top: Math.round(activeRect.top),
            bottom: Math.round(activeRect.bottom),
            height: Math.round(activeRect.height),
          },
          overlay: {
            selector: `${overlay.tagName.toLowerCase()}.${Array.from(overlay.classList).join('.')}`,
            top: Math.round(overlayRect.top),
            bottom: Math.round(overlayRect.bottom),
            position: style.position,
          },
        };
      }
    }

    return null;
  });
}

async function sweepKeyboardFocus(page: Page, steps: number): Promise<OcclusionViolation[]> {
  const violations: OcclusionViolation[] = [];
  for (let i = 0; i < steps; i++) {
    await page.keyboard.press('Tab');
    const violation = await checkActiveElementNotObscured(page);
    if (violation) violations.push(violation);
  }
  for (let i = 0; i < steps; i++) {
    await page.keyboard.press('Shift+Tab');
    const violation = await checkActiveElementNotObscured(page);
    if (violation) violations.push(violation);
  }
  return violations;
}

async function getComputedScrollPadding(page: Page) {
  return page.evaluate(() => {
    const style = window.getComputedStyle(document.documentElement);
    return {
      topVar: style.getPropertyValue('--vs-scroll-pad-top').trim(),
      bottomVar: style.getPropertyValue('--vs-scroll-pad-bottom').trim(),
      padTop: Number.parseFloat(style.scrollPaddingTop) || 0,
      padBottom: Number.parseFloat(style.scrollPaddingBottom) || 0,
    };
  });
}

test.describe('Dynamic scroll-padding tokens and WCAG 2.2 SC 2.4.11 focus visibility', () => {
  for (const viewport of [
    { name: 'desktop', width: 1280, height: 800 },
    { name: 'tablet', width: 820, height: 1180 },
    { name: 'mobile', width: 390, height: 844 },
  ]) {
    test(`SettingsView.vue keeps focused controls unobstructed and resets --vs-scroll-pad-bottom on discard (${viewport.name})`, async ({
      page,
    }) => {
      await page.setViewportSize({ width: viewport.width, height: viewport.height });
      await installHostFixtures(page);
      await page.goto('/v2/settings');
      await expect(page.locator('.settings-content')).toBeVisible();
      await expect(page.locator('#setting-pyrowave')).toBeAttached();

      // Baseline before dirty: bottom scroll-padding is 0px; mobile top scroll-padding tracks .mobile-bar
      const baseline = await getComputedScrollPadding(page);
      expect(baseline.padBottom).toBe(0);
      if (viewport.width <= 767) {
        expect(baseline.padTop).toBeGreaterThanOrEqual(68);
      } else {
        expect(baseline.padTop).toBe(0);
      }

      // Trigger dirty state so .save-bar mounts
      await page.locator('#setting-pyrowave').uncheck();
      await expect(page.locator('.save-bar')).toBeVisible();

      await expect
        .poll(async () => (await getComputedScrollPadding(page)).padBottom)
        .toBeGreaterThanOrEqual(80);

      // Focus sweep down and back up
      await page.locator('#setting-pyrowave').focus();
      const violations = await sweepKeyboardFocus(page, 18);
      expect(violations, `Focus occlusion violations on SettingsView (${viewport.name})`).toEqual([]);

      // Discard changes so .save-bar unmounts -> --vs-scroll-pad-bottom must return to 0px
      await page.locator('.save-bar button.button--secondary').click();
      await expect(page.locator('.save-bar')).toHaveCount(0);
      await expect.poll(async () => (await getComputedScrollPadding(page)).bottomVar).toBe('0px');
      expect((await getComputedScrollPadding(page)).padBottom).toBe(0);
    });
  }

  test('SettingsView.vue passes WCAG 2.2 SC 2.4.11 at 200% browser text zoom', async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installHostFixtures(page);
    await page.goto('/v2/settings');
    await expect(page.locator('.settings-content')).toBeVisible();
    await expect(page.locator('#setting-pyrowave')).toBeAttached();

    await page.evaluate(() => {
      document.documentElement.style.fontSize = '200%';
    });
    await page.locator('#setting-pyrowave').uncheck();
    await expect(page.locator('.save-bar')).toBeVisible();

    await expect
      .poll(async () => (await getComputedScrollPadding(page)).padBottom)
      .toBeGreaterThanOrEqual(90);

    await page.locator('#setting-pyrowave').focus();
    const violations = await sweepKeyboardFocus(page, 16);
    expect(violations).toEqual([]);
  });

  test('ApplicationView.vue updates --vs-scroll-pad-bottom, mobile bottom padding, and overrides catalog scroll-padding', async ({
    page,
  }) => {
    await installHostFixtures(page);

    // Desktop check
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto('/v2/library/new');
    await expect(page.locator('.editor-save-bar')).toBeVisible();

    await expect
      .poll(async () => (await getComputedScrollPadding(page)).padBottom)
      .toBeGreaterThanOrEqual(80);

    const violationsDesktop = await sweepKeyboardFocus(page, 18);
    expect(violationsDesktop).toEqual([]);

    // Check .application-overrides__catalog-list scroll-padding-block-start if present
    const catalogScrollPad = await page.evaluate(() => {
      const list = document.querySelector<HTMLElement>('.application-overrides__catalog-list');
      if (!list) return null;
      return Number.parseFloat(window.getComputedStyle(list).scrollPaddingTop) || 0;
    });
    if (catalogScrollPad !== null) {
      expect(catalogScrollPad).toBeGreaterThanOrEqual(40);
    }

    // Mobile check: .application-page bottom padding accounts for --vs-scroll-pad-bottom + 16px
    await page.setViewportSize({ width: 390, height: 844 });
    await expect
      .poll(async () => (await getComputedScrollPadding(page)).padTop)
      .toBeGreaterThanOrEqual(68);
    const mobileMetrics = await page.evaluate(() => {
      const pageEl = document.querySelector<HTMLElement>('.application-page');
      const rootStyle = window.getComputedStyle(document.documentElement);
      return {
        padBottom: Number.parseFloat(rootStyle.scrollPaddingBottom) || 0,
        pagePaddingBottom: pageEl
          ? Number.parseFloat(window.getComputedStyle(pageEl).paddingBottom) || 0
          : 0,
      };
    });
    expect(mobileMetrics.padBottom).toBeGreaterThanOrEqual(90);
    expect(mobileMetrics.pagePaddingBottom).toBeGreaterThanOrEqual(mobileMetrics.padBottom + 15);

    const violationsMobile = await sweepKeyboardFocus(page, 14);
    expect(violationsMobile).toEqual([]);
  });

  test('LibraryView.vue tracks sticky .library-toolbar at desktop and wrapped tablet widths, and clears on mobile', async ({
    page,
  }) => {
    await installHostFixtures(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto('/v2/library');
    await expect(page.locator('.library-toolbar')).toBeVisible();

    const desktopToolbarHeight = await page
      .locator('.library-toolbar')
      .evaluate((el) => el.getBoundingClientRect().height);
    await expect
      .poll(async () => (await getComputedScrollPadding(page)).padTop)
      .toBeGreaterThanOrEqual(Math.ceil(desktopToolbarHeight) + 8);

    const violationsDesktop = await sweepKeyboardFocus(page, 18);
    expect(violationsDesktop).toEqual([]);

    // Tablet width (820x1180) wraps .library-toolbar
    await page.setViewportSize({ width: 820, height: 1180 });
    await expect(page.locator('.library-toolbar')).toBeVisible();
    const tabletToolbarHeight = await page
      .locator('.library-toolbar')
      .evaluate((el) => el.getBoundingClientRect().height);
    expect(tabletToolbarHeight).toBeGreaterThan(0);
    await expect
      .poll(async () => (await getComputedScrollPadding(page)).padTop)
      .toBeGreaterThanOrEqual(Math.ceil(tabletToolbarHeight) + 8);

    const violationsTablet = await sweepKeyboardFocus(page, 18);
    expect(violationsTablet).toEqual([]);

    // Mobile width (390x844): .library-toolbar is static, .mobile-bar drives top scroll-padding
    await page.setViewportSize({ width: 390, height: 844 });
    const mobileBarHeight = await page
      .locator('.mobile-bar')
      .evaluate((el) => el.getBoundingClientRect().height);
    await expect
      .poll(async () => (await getComputedScrollPadding(page)).padTop)
      .toBeCloseTo(Math.ceil(mobileBarHeight) + 8, 0);

    const violationsMobile = await sweepKeyboardFocus(page, 14);
    expect(violationsMobile).toEqual([]);
  });

  test('DevicesView.vue updates --vs-scroll-pad-bottom while ClientSettingsEditor is expanded and resets on collapse', async ({
    page,
  }) => {
    await installHostFixtures(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto('/v2/devices');

    const expandButton = page.locator('.device-editor__toggle').first();
    await expect(expandButton).toBeVisible();
    await expandButton.click();

    await expect(page.locator('.client-settings-editor__footer')).toBeVisible();
    await expect
      .poll(async () => (await getComputedScrollPadding(page)).padBottom)
      .toBeGreaterThanOrEqual(56);

    const violations = await sweepKeyboardFocus(page, 18);
    expect(violations).toEqual([]);

    // Collapse editor -> --vs-scroll-pad-bottom resets to 0px
    await expandButton.click();
    await expect(page.locator('.client-settings-editor__footer')).toHaveCount(0);
    await expect.poll(async () => (await getComputedScrollPadding(page)).padBottom).toBe(0);
  });

  test('MaintenanceView.vue applies scroll-padding-block-start on .vs-table-wrap and handles mobile focus', async ({
    page,
  }) => {
    await installHostFixtures(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto('/v2/maintenance');

    const tableWrap = page.locator('.vs-table-wrap').first();
    if (await tableWrap.count()) {
      const tableScrollPad = await tableWrap.evaluate(
        (el) => Number.parseFloat(window.getComputedStyle(el).scrollPaddingTop) || 0,
      );
      expect(tableScrollPad).toBeGreaterThanOrEqual(56);
    }

    await page.setViewportSize({ width: 390, height: 844 });
    await expect
      .poll(async () => (await getComputedScrollPadding(page)).padTop)
      .toBeGreaterThanOrEqual(68);
    const violations = await sweepKeyboardFocus(page, 14);
    expect(violations).toEqual([]);
  });
});
