import { expect, localRoute, test, type Page } from './fixtures';

async function host(page: Page) {
  const calls = new Map<string, number>();
  const patches: Record<string, unknown>[] = [];
  await localRoute(page, '**/api/**', async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (!path.startsWith('/api/')) return route.fallback();
    const count = (calls.get(path) ?? 0) + 1;
    calls.set(path, count);
    let body: unknown = { status: true };
    if (path === '/api/auth/status') {
      body = { authenticated: true, credentials_configured: true, login_required: false };
    } else if (path === '/api/configLocale') body = { locale: 'en' };
    else if (path === '/api/csrf-token') body = { csrf_token: 'test-token' };
    else if (path === '/api/metadata') {
      body = { platform: 'windows', version: '1.0.0', encoder_status: { state: 'ready' } };
    } else if (path === '/api/session/status') {
      body = { status: true, appRunning: true, appName: 'Demo ' + count, activeSessions: 1 };
    } else if (path === '/api/host/stats') body = { cpu_percent: 10 + count };
    else if (path === '/api/host/info') body = { cpu_model: 'Test CPU' };
    else if (path === '/api/config' && request.method() === 'PATCH') {
      patches.push(request.postDataJSON());
      if (patches.length === 1) body = {};
    } else if (path === '/api/config') {
      body = { status: true, update_check_interval: 0, controller: true };
    } else if (path === '/api/health/vigem') body = { installed: true };
    await route.fulfill({ json: body });
  });
  return { calls, patches };
}

test('overview uses one status poll and renders metrics while diagnostics are pending', async ({
  page,
}) => {
  await page.clock.install();
  const { calls } = await host(page);
  let release!: () => void;
  const pending = new Promise<void>((resolve) => {
    release = resolve;
  });
  await localRoute(page, '**/api/config', async (route) => {
    await pending;
    await route.fallback();
  });
  await page.goto('/');
  try {
    await expect(page.locator('.readiness-panel__copy')).toContainText('Demo 1');
    await expect(page.locator('.metric-grid dd').first()).toHaveText('11%');
    await expect(page.getByText('Test CPU')).toBeVisible();
  } finally {
    release();
  }
  await expect.poll(() => calls.get('/api/health/vigem')).toBe(1);
  await page.clock.fastForward(10_000);
  await expect(page.locator('.readiness-panel__copy')).toContainText('Demo 2');
  await expect(page.locator('.metric-grid dd').first()).toHaveText('12%');
  for (const path of ['/api/metadata', '/api/session/status', '/api/host/stats']) {
    expect(calls.get(path), path).toBe(2);
  }
  for (const path of ['/api/config', '/api/health/vigem', '/api/host/info']) {
    expect(calls.get(path), path).toBe(1);
  }
  await page.getByRole('button', { name: 'Refresh', exact: true }).click();
  await expect.poll(() => calls.get('/api/health/vigem')).toBe(2);
  await expect(page.locator('.readiness-panel__copy')).toContainText('Demo 3');
  await expect(page.locator('.metric-grid dd').first()).toHaveText('13%');
});

test('search, category history and an unconfirmed save all retain the command draft', async ({
  page,
}) => {
  const { patches } = await host(page);
  await page.goto('/settings?category=host');
  await page.getByRole('searchbox').fill('server_cmd');
  await page.locator('.server-commands button').last().click();
  await page.locator('#server-cmd-name-0').fill('Example');
  await page.getByRole('button', { name: 'Audio', exact: true }).click();
  await expect(page).toHaveURL(/\/settings\?category=audio$/);
  await expect(page.getByRole('searchbox')).toHaveValue('');
  const save = page.getByRole('button', { name: 'Save changes' });
  await save.click();
  await expect(page.getByText(/Enter both a name and a command/)).toBeVisible();
  expect(patches).toHaveLength(0);
  await page.goBack();
  await expect(page.getByRole('searchbox')).toHaveValue('server_cmd');
  await expect(page.locator('#server-cmd-name-0')).toHaveValue('Example');
  await page.locator('#server-cmd-command-0').fill('sample');
  await save.click();
  await expect.poll(() => patches.length).toBe(1);
  await expect(save).toBeEnabled();
  await expect(page.locator('#server-cmd-command-0')).toHaveValue('sample');
  await save.click();
  await expect(save).toHaveCount(0);
  expect(patches).toHaveLength(2);
  expect(patches[1]).toEqual(patches[0]);
  expect(patches[1].server_cmd).toEqual([{ name: 'Example', cmd: 'sample', elevated: false }]);
});

test('switching to Everyday cannot validate a hidden invalid display mapping', async ({ page }) => {
  const { patches } = await host(page);
  await page.goto('/settings?category=display');
  await page.locator('.display-overrides button').last().click();
  await page.locator('.display-override input[placeholder="3840x2160"]').fill('1920x1080');
  await page.locator('.display-override__refresh summary').click();
  const fps = page.locator('.display-override input[placeholder="60"]');
  await fps.fill('1001');
  const save = page.getByRole('button', { name: 'Save changes' });
  await expect(save).toBeDisabled();
  await page.getByRole('button', { name: 'Everyday setup', exact: true }).click();
  await expect(fps).toHaveCount(0);
  await expect(save).toBeDisabled();
  await page.goBack();
  await expect(fps).toHaveValue('1001');
  await fps.fill('75');
  await expect(save).toBeEnabled();
  expect(patches).toHaveLength(0);
});
