import { localRoute, expect, test, type Page } from './fixtures';

const FIXTURE_NOW = 1_788_955_200;

async function installBaseMocks(
  page: Page,
  overrides: {
    authStatus?: Record<string, unknown>;
    config?: Record<string, unknown>;
    metadata?: Record<string, unknown>;
    extraHandler?: (path: string, method: string, url: URL) => unknown | undefined;
  } = {},
) {
  await localRoute(page, '**/api/**', async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname;
    if (!path.startsWith('/api/')) {
      await route.fallback();
      return;
    }

    const custom = overrides.extraHandler?.(path, request.method(), url);
    if (custom !== undefined) {
      if (typeof custom === 'string') {
        await route.fulfill({ contentType: 'text/plain; charset=utf-8', body: custom });
      } else {
        await route.fulfill({ json: custom });
      }
      return;
    }

    let body: unknown = { status: true };
    if (path === '/api/auth/status') {
      body = overrides.authStatus ?? {
        authenticated: true,
        login_required: false,
        credentials_configured: true,
      };
    } else if (path === '/api/configLocale') {
      body = { locale: 'en' };
    } else if (path === '/api/csrf-token') {
      body = { csrf_token: 'fixture-csrf' };
    } else if (path === '/api/config') {
      body = {
        status: true,
        realtime_stats_enabled: true,
        realtime_stats_poll_interval_ms: 60_000,
        realtime_stats_show_active_sessions: false,
        realtime_stats_show_host_stats: false,
        realtime_stats_show_host_charts: false,
        realtime_stats_show_session_history: true,
        steam: true,
        lutris: true,
        ...overrides.config,
      };
    } else if (path === '/api/metadata') {
      body = {
        platform: 'linux',
        architecture: 'x86_64',
        providers: { steam: true, lutris: true, mangohud: true },
        version: '1.0.0',
        capture_status: {},
        ...overrides.metadata,
      };
    } else if (path === '/api/session/status') {
      body = { status: true, activeSessions: 0, appRunning: false };
    } else if (path === '/api/rtsp/sessions' || path === '/api/webrtc/sessions') {
      body = { sessions: [] };
    } else if (path === '/api/clients/list') {
      body = { named_certs: [] };
    } else if (path === '/api/apps') {
      body = { apps: [] };
    }
    await route.fulfill({ json: body });
  });
}

test('SessionDetailDialog, MetricChart, and nested ConfirmDialog satisfy dialog a11y and focus contracts', async ({
  page,
}) => {
  const session = {
    uuid: 'session-a11y-1',
    protocol: 'rtsp',
    client_name: 'Moonlight',
    device_name: 'Living room',
    app_name: 'Portal',
    codec: 'h264',
    width: 1920,
    height: 1080,
    target_fps: 60,
    encoder_bitrate_kbps: 20_000,
    requested_bitrate_kbps: 20_000,
    audio_channels: 2,
    hdr: false,
    yuv444: false,
    start_time_unix: FIXTURE_NOW - 240,
    end_time_unix: FIXTURE_NOW - 120,
    duration_seconds: 120,
  };
  const detail = {
    ...session,
    samples: [0, 30, 60, 90].map((offset, index) => ({
      session_uuid: session.uuid,
      timestamp_unix: session.start_time_unix + offset,
      bytes_sent_total: index * 1_000_000,
      packets_sent_video: index * 1000,
      frames_sent: index * 60,
      last_frame_index: index * 60,
      video_dropped: 0,
      audio_dropped: 0,
      client_reported_losses: 0,
      idr_requests: 0,
      ref_invalidations: 0,
      encode_latency_ms: 4 + index,
      actual_fps: 60,
      actual_bitrate_kbps: 20_000,
      frame_interval_jitter_ms: 1,
      host_cpu_percent: 25 + index,
      host_gpu_percent: 35 + index,
      host_gpu_encoder_percent: 45 + index,
      host_ram_percent: 50,
      host_vram_percent: 60,
      host_net_rx_bps: 2_000_000,
      host_net_tx_bps: 4_000_000,
    })),
    events: [],
    total_samples: 4,
    total_events: 0,
    samples_truncated: false,
    events_truncated: false,
  };

  await installBaseMocks(page, {
    extraHandler: (path, method) => {
      if (path === '/api/history/sessions' && method === 'GET') {
        return { sessions: [session] };
      }
      if (path === `/api/history/sessions/${session.uuid}` && method === 'GET') {
        return detail;
      }
      return undefined;
    },
  });

  await page.goto('/stats');
  const sessionRow = page.getByRole('button', { name: /Portal/ }).first();
  await expect(sessionRow).toBeVisible();

  // Open SessionDetailDialog via keyboard so :focus-visible activates on the panel
  await sessionRow.focus();
  await page.keyboard.press('Enter');

  const detailDialog = page.locator('dialog.stats-detail-dialog[open]');
  await expect(detailDialog).toBeVisible();
  await expect(detailDialog.getByRole('button', { name: 'Delete' })).toBeVisible();

  // Verify aria-labelledby points to the h2 heading inside SessionDetailDialog
  const detailLabelledBy = await detailDialog.getAttribute('aria-labelledby');
  expect(detailLabelledBy).toBeTruthy();
  const detailHeading = detailDialog.locator(`h2[id="${detailLabelledBy}"]`);
  await expect(detailHeading).toHaveText('Portal');

  // Verify panel receives focus and displays a visible 2px focus outline
  const detailPanelOutline = await page.evaluate(() => {
    const panel = document.querySelector('dialog.stats-detail-dialog[open] .stats-detail-dialog__panel');
    if (!(panel instanceof HTMLElement)) return null;
    const style = getComputedStyle(panel);
    return {
      isActive: document.activeElement === panel,
      matchesFocusVisible: panel.matches(':focus-visible'),
      outlineStyle: style.outlineStyle,
      outlineWidth: style.outlineWidth,
    };
  });
  expect(detailPanelOutline?.isActive).toBe(true);
  expect(detailPanelOutline?.matchesFocusVisible).toBe(true);
  expect(detailPanelOutline?.outlineStyle).toBe('solid');
  expect(detailPanelOutline?.outlineWidth).toBe('2px');

  await page.screenshot({ path: test.info().outputPath('a11y-session-detail-focus.png') });

  // Verify Shift+Tab from panel wraps to last focusable element inside SessionDetailDialog
  await page.keyboard.press('Shift+Tab');
  const wrappedInsideDetail = await page.evaluate(() => {
    const panel = document.querySelector('dialog.stats-detail-dialog[open] .stats-detail-dialog__panel');
    return Boolean(panel && document.activeElement && panel.contains(document.activeElement) && document.activeElement !== panel);
  });
  expect(wrappedInsideDetail).toBe(true);

  // Open MetricChart expanded dialog via keyboard
  const expandChartButton = detailDialog.getByRole('button', { name: 'Open chart in larger view' }).first();
  await expandChartButton.focus();
  await page.keyboard.press('Enter');

  const chartDialog = page.locator('dialog.metric-chart__dialog[open]');
  await expect(chartDialog).toBeVisible();
  const chartLabelledBy = await chartDialog.getAttribute('aria-labelledby');
  expect(chartLabelledBy).toBeTruthy();
  await expect(chartDialog.locator('.metric-chart__dialog-panel')).not.toHaveAttribute('aria-labelledby');
  await expect(chartDialog.locator(`h2[id="${chartLabelledBy}"]`)).toBeVisible();

  // Verify Tab trap stays inside MetricChart dialog
  await page.keyboard.press('Shift+Tab');
  const chartFocusTrapped = await page.evaluate(() => {
    const panel = document.querySelector('dialog.metric-chart__dialog[open] .metric-chart__dialog-panel');
    return Boolean(panel && document.activeElement && panel.contains(document.activeElement));
  });
  expect(chartFocusTrapped).toBe(true);

  // Escape closes MetricChart dialog and restores focus to the expand button inside SessionDetailDialog
  await page.keyboard.press('Escape');
  await expect(chartDialog).toHaveCount(0);
  await expect(expandChartButton).toBeFocused();

  // Open nested ConfirmDialog from Delete button inside SessionDetailDialog
  const deleteButton = detailDialog.getByRole('button', { name: 'Delete' });
  await deleteButton.focus();
  await page.keyboard.press('Enter');

  const confirmDialog = page.locator('dialog.vs-dialog[open]');
  await expect(confirmDialog).toBeVisible();
  const confirmLabelledBy = await confirmDialog.getAttribute('aria-labelledby');
  expect(confirmLabelledBy).toBeTruthy();
  await expect(confirmDialog.locator(`h2[id="${confirmLabelledBy}"]`)).toBeVisible();

  // Verify Tab/Shift+Tab focus trap in ConfirmDialog
  const cancelBtn = confirmDialog.getByRole('button', { name: 'Cancel' });
  const confirmBtn = confirmDialog.getByRole('button', { name: 'Delete' });
  await expect(cancelBtn).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(confirmBtn).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(cancelBtn).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(confirmBtn).toBeFocused();

  // Escape dismisses nested ConfirmDialog and restores focus to Delete button inside SessionDetailDialog
  await page.keyboard.press('Escape');
  await expect(confirmDialog).toHaveCount(0);
  await expect(deleteButton).toBeFocused();

  // Re-open ConfirmDialog and dismiss via backdrop click -> focus still returns to Delete button
  await page.keyboard.press('Enter');
  await expect(confirmDialog).toBeVisible();
  await confirmDialog.dispatchEvent('click', { bubbles: true });
  await expect(confirmDialog).toHaveCount(0);
  await expect(deleteButton).toBeFocused();

  // Escape dismisses SessionDetailDialog and restores focus to the triggering session row
  await page.keyboard.press('Escape');
  await expect(detailDialog).toHaveCount(0);
  await expect(sessionRow).toBeFocused();
});

test('MaintenanceView trusted sessions table has caption/scope=col and ConfirmDialog panel shows visible focus outline', async ({
  page,
}) => {
  await installBaseMocks(page, {
    extraHandler: (path) => {
      if (path === '/api/auth/sessions') {
        return {
          status: true,
          sessions: [
            {
              id: 'sess-current',
              current: true,
              remember_me: true,
              user_agent: 'Mozilla/5.0 Chrome/120.0',
              last_seen_at: FIXTURE_NOW - 60,
              expires_at: FIXTURE_NOW + 86400,
            },
            {
              id: 'sess-other',
              current: false,
              remember_me: true,
              user_agent: 'Mozilla/5.0 Firefox/122.0',
              last_seen_at: FIXTURE_NOW - 300,
              expires_at: FIXTURE_NOW + 86400,
            },
          ],
        };
      }
      return undefined;
    },
  });

  await page.goto('/maintenance');
  const sessionsTable = page.locator('section[aria-labelledby="trusted-sessions-title"] table');
  await expect(sessionsTable).toBeVisible();

  // Verify caption and scope="col" on all four headers
  const caption = sessionsTable.locator('caption.visually-hidden');
  await expect(caption).toHaveCount(1);
  expect((await caption.textContent())?.trim().length).toBeGreaterThan(0);

  const headers = sessionsTable.locator('thead th');
  await expect(headers).toHaveCount(4);
  for (let i = 0; i < 4; i++) {
    await expect(headers.nth(i)).toHaveAttribute('scope', 'col');
  }

  // Open ConfirmDialog from Revoke button via keyboard and verify .vs-dialog__panel :focus-visible outline
  const revokeButton = sessionsTable.getByRole('button', { name: /Revoke/i }).first();
  await revokeButton.focus();
  await page.keyboard.press('Enter');

  const confirmDialog = page.locator('dialog.vs-dialog[open]');
  await expect(confirmDialog).toBeVisible();

  // Programmatically focus panel after keyboard interaction (simulating initialFocus="dialog" / busy Tab fallback)
  const panelOutline = await page.evaluate(() => {
    const panel = document.querySelector('dialog.vs-dialog[open] .vs-dialog__panel');
    if (!(panel instanceof HTMLElement)) return null;
    panel.focus();
    const style = getComputedStyle(panel);
    return {
      isActive: document.activeElement === panel,
      outlineStyle: style.outlineStyle,
      outlineWidth: style.outlineWidth,
    };
  });
  expect(panelOutline?.isActive).toBe(true);
  expect(panelOutline?.outlineStyle).toBe('solid');
  expect(panelOutline?.outlineWidth).toBe('2px');

  // Dismiss via Cancel button and verify focus returns to Revoke button
  await confirmDialog.getByRole('button', { name: 'Cancel' }).click();
  await expect(confirmDialog).toHaveCount(0);
  await expect(revokeButton).toBeFocused();
});

test('ApiTokensView reveal dialog has aria-labelledby, traps focus, and restores focus on close', async ({
  page,
}) => {
  await installBaseMocks(page, {
    extraHandler: (path, method) => {
      if (path === '/api/token/routes' && method === 'GET') {
        return { routes: [{ path: '/api/apps', methods: ['GET'] }] };
      }
      if (path === '/api/tokens' && method === 'GET') {
        return { tokens: [] };
      }
      if (path === '/api/token' && method === 'POST') {
        return { token: 'vp_tok_a11y_fixture_secret_value' };
      }
      return undefined;
    },
  });

  await page.goto('/api-tokens');
  await page.locator('#api-token-route').selectOption('/api/apps');
  await page.getByLabel('GET', { exact: true }).check();
  await page.getByRole('button', { name: /Add route|Add scope/i }).click();

  const generateButton = page.getByRole('button', { name: /Generate|Create token/i });
  await generateButton.focus();
  await page.keyboard.press('Enter');

  const tokenDialog = page.locator('dialog.api-token-dialog[open]');
  await expect(tokenDialog).toBeVisible();
  await expect(tokenDialog).toHaveAttribute('aria-labelledby', 'api-token-dialog-title');
  await expect(tokenDialog.locator('#api-token-dialog-title')).toBeVisible();

  await page.screenshot({ path: test.info().outputPath('a11y-api-token-dialog.png') });

  // Verify Tab trapping inside token reveal dialog
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  const focusInsideTokenDialog = await page.evaluate(() => {
    const panel = document.querySelector('dialog.api-token-dialog[open] .api-token-dialog__panel');
    return Boolean(panel && document.activeElement && panel.contains(document.activeElement));
  });
  expect(focusInsideTokenDialog).toBe(true);

  // Dismiss via Escape -> focus is restored into the page (route search input, since Generate button is disabled after clearing scopes)
  await page.keyboard.press('Escape');
  await expect(tokenDialog).toHaveCount(0);
  await expect(page.locator('#api-token-route-search')).toBeFocused();
});

test('LogsView search results expose role=button and activate on Enter and Space', async ({
  page,
}) => {
  const logLines = Array.from({ length: 40 }, (_, i) =>
    i === 25
      ? '[2026-12-27 12:00:25] [INFO] Encoder pipeline TARGET_NEEDLE initialized successfully'
      : `[2026-12-27 12:00:${String(i).padStart(2, '0')}] [INFO] Routine host telemetry line ${i + 1}`,
  ).join('\n');

  await installBaseMocks(page, {
    extraHandler: (path) => {
      if (path === '/api/logs') return logLines;
      return undefined;
    },
  });

  await page.goto('/logs');
  const searchInput = page.locator('#log-search');
  await expect(searchInput).toBeVisible();
  await searchInput.fill('TARGET_NEEDLE');

  const resultCard = page.locator('.log-search-result').first();
  await expect(resultCard).toBeVisible();
  await expect(resultCard).toHaveAttribute('role', 'button');
  await expect(resultCard).toHaveAttribute('tabindex', '0');

  // Focus result card via keyboard and verify Enter opens the target log line
  await resultCard.focus();
  await page.screenshot({ path: test.info().outputPath('a11y-logs-search-focus.png') });
  await page.keyboard.press('Enter');

  await expect(page.locator('.log-search-results')).toHaveCount(0);
  await expect(page.locator('[data-log-line="26"].log-line--highlighted')).toBeVisible();

  // Search again and verify Space also activates openSearchResult
  await searchInput.fill('TARGET_NEEDLE');
  await expect(resultCard).toBeVisible();
  await resultCard.focus();
  await page.keyboard.press('Space');

  await expect(page.locator('.log-search-results')).toHaveCount(0);
  await expect(page.locator('[data-log-line="26"].log-line--highlighted')).toBeVisible();
});

test('IntegrationsView Steam and Lutris game-manager search inputs show visible focus-within ring', async ({
  page,
}) => {
  await installBaseMocks(page, {
    extraHandler: (path) => {
      if (path === '/api/steam/status') {
        return { installed: true, detected: true, running: false, games_count: 1 };
      }
      if (path === '/api/steam/games') {
        return { games: [{ id: '620', name: 'Portal 2', excluded: false }] };
      }
      if (path === '/api/lutris/status') {
        return { installed: true, detected: true, games_count: 1 };
      }
      if (path === '/api/lutris/games') {
        return { games: [{ slug: 'hollow-knight', name: 'Hollow Knight', excluded: false }] };
      }
      return undefined;
    },
  });

  await page.goto('/integrations');

  const steamManagerDetails = page.locator('details.integration-advanced--manager');
  await expect(steamManagerDetails).toHaveCount(1);
  await steamManagerDetails.locator('summary').click();

  const searchWrappers = page.locator('.game-manager__search');
  await expect(searchWrappers).toHaveCount(2);

  for (let i = 0; i < 2; i++) {
    const wrapper = searchWrappers.nth(i);
    const input = wrapper.locator('input[type="search"]');
    await expect(input).toBeVisible();
    await input.focus();
    const outline = await wrapper.evaluate((el) => {
      const style = getComputedStyle(el);
      return { outlineStyle: style.outlineStyle, outlineWidth: style.outlineWidth };
    });
    expect(outline.outlineStyle).toBe('solid');
    expect(outline.outlineWidth).toBe('2px');
    if (i === 0) {
      await page.screenshot({ path: test.info().outputPath('a11y-integrations-search-focus.png') });
    }
  }
});

test('AuthView binds aria-invalid, aria-describedby, and synchronizes document.title in login and setup modes', async ({
  page,
}) => {
  // 1. Login mode
  await installBaseMocks(page, {
    authStatus: {
      authenticated: false,
      login_required: true,
      credentials_configured: true,
    },
  });

  await page.goto('/');
  await expect(page.locator('h1#auth-title')).toBeVisible();
  const loginHeading = (await page.locator('h1#auth-title').textContent())?.trim() ?? '';
  expect(await page.title()).toBe(`${loginHeading} · Vibepollo`);

  const usernameInput = page.locator('input[name="username"]');
  const passwordInput = page.locator('input[name="password"]');
  await expect(usernameInput).not.toHaveAttribute('aria-invalid');
  await expect(usernameInput).not.toHaveAttribute('aria-describedby');

  await page.locator('button[type="submit"]').click();
  const errorAlert = page.locator('#auth-form-error[role="alert"]');
  await expect(errorAlert).toBeVisible();
  await expect(usernameInput).toHaveAttribute('aria-invalid', 'true');
  await expect(usernameInput).toHaveAttribute('aria-describedby', 'auth-form-error');
  await expect(passwordInput).toHaveAttribute('aria-invalid', 'true');
  await expect(passwordInput).toHaveAttribute('aria-describedby', 'auth-form-error');

  await page.screenshot({ path: test.info().outputPath('a11y-auth-login-error.png') });

  // 2. Setup mode
  await page.unroute('**/api/**');
  await installBaseMocks(page, {
    authStatus: {
      authenticated: false,
      login_required: false,
      credentials_configured: false,
    },
  });

  await page.goto('/');
  await expect(page.locator('h1#auth-title')).toBeVisible();
  const setupHeading = (await page.locator('h1#auth-title').textContent())?.trim() ?? '';
  expect(setupHeading).not.toBe(loginHeading);
  expect(await page.title()).toBe(`${setupHeading} · Vibepollo`);

  await usernameInput.fill('admin');
  await passwordInput.fill('secret123');
  const confirmInput = page.locator('input[name="confirm-password"]');
  await confirmInput.fill('mismatch456');
  await page.locator('button[type="submit"]').click();

  await expect(errorAlert).toBeVisible();
  await expect(usernameInput).toHaveAttribute('aria-invalid', 'true');
  await expect(usernameInput).toHaveAttribute('aria-describedby', 'auth-form-error');
  await expect(passwordInput).toHaveAttribute('aria-invalid', 'true');
  await expect(passwordInput).toHaveAttribute('aria-describedby', 'auth-form-error');
  await expect(confirmInput).toHaveAttribute('aria-invalid', 'true');
  await expect(confirmInput).toHaveAttribute('aria-describedby', 'auth-form-error');
});
