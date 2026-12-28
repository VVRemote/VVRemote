import { expect, localRoute, test, type Page } from './fixtures';

async function consoleHost(page: Page, signedIn = true) {
  const host = {
    configured: true,
    signedIn,
    renewable: false,
    loginStatus: 200,
    logoutStatus: 200,
    readStatus: 200,
    writeStatus: 200,
    renewals: 0,
    logouts: 0,
    writes: 0,
    reads: 0,
    remembered: [] as boolean[],
    pauseRefresh: Promise.resolve(),
    persistRenewal: true,
  };
  let csrf = 0;
  await localRoute(page, '**/api/**', async (route, request) => {
    const path = new URL(request.url()).pathname;
    let json: unknown = { status: true };
    let status = 200;
    if (request.method() === 'POST') {
      expect(request.headers()['x-csrf-token']).toBe(`fixture-${csrf}`);
    }
    switch (path) {
      case '/api/configLocale':
        json = { locale: 'en' };
        break;
      case '/api/csrf-token':
        json = { csrf_token: `fixture-${++csrf}` };
        break;
      case '/api/auth/status':
        json = {
          authenticated: host.signedIn,
          credentials_configured: host.configured,
          login_required: host.configured && !host.signedIn,
        };
        break;
      case '/api/auth/login':
        host.remembered.push(request.postDataJSON().remember_me);
        status = host.loginStatus;
        host.signedIn = status === 200;
        host.renewable = host.signedIn && host.remembered.at(-1) === true;
        break;
      case '/api/auth/logout':
        host.logouts++;
        status = host.logoutStatus;
        if (status === 200) host.signedIn = host.renewable = false;
        break;
      case '/api/auth/refresh':
        host.renewals++;
        expect(request.method()).toBe('POST');
        expect(request.postDataJSON()).toEqual({});
        expect(request.headers().authorization).toBeUndefined();
        await host.pauseRefresh;
        if (!host.renewable) status = 401;
        else host.signedIn = host.persistRenewal;
        break;
      case '/api/session/status':
      case '/api/metadata':
        host.reads++;
        status = host.signedIn ? host.readStatus : 401;
        json = { platform: 'linux', version: 'fixture', activeSessions: 0 };
        break;
      case '/api/pin':
        host.writes++;
        status = host.writeStatus;
        break;
    }
    if (status >= 400)
      json = { status: false, error: status === 400 ? 'Invalid CSRF token' : 'hidden-detail' };
    await route.fulfill({ status, json });
  });
  return host;
}

async function ready(page: Page) {
  await expect(page.locator('.host-health')).toHaveAttribute('aria-busy', 'false');
}

async function signIn(page: Page) {
  await page.locator('[name=username]').fill('demo');
  await page.locator('[name=password]').fill('fixture');
  await page.locator('.auth-form button[type=submit]').click();
}

test('remembered login restores a reload on the same page and explicit logout ends it', async ({
  page,
}) => {
  const host = await consoleHost(page, false);
  await page.goto('/pair');
  await signIn(page);
  await ready(page);
  expect(host.remembered).toEqual([true]);
  const before = host.renewals;
  host.signedIn = false;
  await page.reload();
  await ready(page);
  await expect(page.locator('#pair-name')).toBeVisible();
  expect(host.renewals).toBe(before + 1);
  await page.locator('.sidebar__logout').click();
  await expect(page.locator('#auth-title')).toBeVisible();
  expect(host.logouts).toBe(1);
  expect(host.renewals).toBe(before + 1);
  expect(host.renewable).toBe(false);
});

test('a successful refresh response alone cannot open the console', async ({ page }) => {
  const host = await consoleHost(page, false);
  host.renewable = true;
  host.persistRenewal = false;
  await page.goto('/pair');
  await expect(page.locator('#auth-title')).toBeVisible();
  expect(host.renewals).toBe(1);
  expect(host.reads).toBe(0);
  host.configured = false;
  await page.reload();
  await expect(page.locator('[name=confirm-password]')).toBeVisible();
  expect(host.renewals).toBe(1);
});

test('two expired reads share one renewal and retry at most once', async ({ page }) => {
  const host = await consoleHost(page);
  await page.goto('/pair');
  await ready(page);
  host.renewable = true;
  host.signedIn = false;
  await page.locator('.host-health').click();
  await expect.poll(() => host.reads).toBe(6);
  await ready(page);
  expect(host.renewals).toBe(1);
  host.readStatus = 401;
  await page.locator('.host-health').click();
  await expect(page.locator('.auth-form [role=alert]')).toContainText('session expired');
  expect(host.renewals).toBe(2);
});

test('logout during renewal waits for the new cookies and prevents any retry', async ({ page }) => {
  const host = await consoleHost(page);
  await page.goto('/pair');
  await ready(page);
  host.renewable = true;
  host.signedIn = false;
  let resume!: () => void;
  host.pauseRefresh = new Promise((resolve) => (resume = resolve));
  try {
    await page.locator('.host-health').click();
    await expect.poll(() => host.renewals).toBe(1);
    await page.locator('.sidebar__logout').click();
    await expect(page.locator('.boot-screen')).toBeVisible();
    expect(host.logouts).toBe(0);
  } finally {
    resume();
  }
  await expect(page.locator('#auth-title')).toBeVisible();
  expect(host.logouts).toBe(1);
  expect(host.reads).toBe(4);
  expect(host.signedIn).toBe(false);
});

test('a rejected write must be submitted explicitly after renewal or CSRF rejection', async ({
  page,
}) => {
  const host = await consoleHost(page);
  await page.goto('/pair');
  await ready(page);
  await page.locator('#pair-name').fill('Tablet');
  await page.locator('#pair-pin').fill('1111');
  host.renewable = true;
  for (const [index, status] of [403, 400, 401].entries()) {
    host.writeStatus = status;
    await page.locator('.pair-form button[type=submit]').click();
    await expect(page.locator('.pair-form button[type=submit]')).toBeEnabled();
    await expect(page.locator('.pair-panel [role=alert]')).toBeVisible();
    await expect(page.locator('.pair-panel [role=alert]')).toContainText(
      ['permission', 'verify this request', 'session was restored'][index],
    );
    expect(host.writes).toBe(index + 1);
    expect(host.renewals).toBe(status === 401 ? 1 : 0);
  }
  host.writeStatus = 200;
  await page.locator('.pair-form button[type=submit]').click();
  await expect(page.locator('.pair-panel')).toContainText('Tablet');
  expect(host.writes).toBe(4);
});

test('login errors stay localized without disclosing response details or attempting a renewal', async ({
  page,
}) => {
  const host = await consoleHost(page, false);
  await page.goto('/pair');
  await page.locator('.auth-form input[type=checkbox]').uncheck();
  const before = host.renewals;
  host.loginStatus = 401;
  await signIn(page);
  const alert = page.locator('#auth-form-error');
  await expect(alert).toContainText('username and password');
  await page.locator('.locale-switcher__select').selectOption('zh');
  await expect(alert).toContainText('用户名或密码不正确');
  for (const [status, message] of [
    [429, '尝试次数过多'],
    [403, '没有执行此操作的权限'],
    [503, '暂时无法提供服务'],
  ] as const) {
    host.loginStatus = status;
    await signIn(page);
    await expect(alert).toContainText(message);
    await expect(alert).not.toContainText('hidden-detail');
  }
  expect(host.renewals).toBe(before);
  expect(host.remembered).toEqual([false, false, false, false]);
});

test('a failed sign-out stays visible and can be retried without restoring the shell', async ({
  page,
}) => {
  const host = await consoleHost(page);
  await page.goto('/pair');
  await ready(page);
  host.logoutStatus = 503;
  await page.locator('.sidebar__logout').click();
  const alert = page.locator('.auth-form [role=alert]');
  await expect(alert).toContainText('confirm sign-out');
  await page.reload();
  await expect(alert).toContainText('confirm sign-out');
  expect(host.logouts).toBe(1);
  host.logoutStatus = 200;
  await alert.getByRole('button').click();
  await expect(page.locator('#auth-title')).toBeVisible();
  await expect(alert).toHaveCount(0);
  expect(host.logouts).toBe(2);
  expect(host.renewals).toBe(0);
});

test('a denied renewal returns to sign-in once and does not interrupt the next login', async ({
  page,
}) => {
  const host = await consoleHost(page);
  await page.goto('/pair');
  await ready(page);
  host.signedIn = false;
  await page.locator('.host-health').click();
  await expect(page.locator('.auth-form [role=alert]')).toContainText('session expired');
  expect(host.renewals).toBe(1);
  await signIn(page);
  await ready(page);
  expect(host.renewals).toBe(1);
  await expect(page.locator('.auth-form')).toHaveCount(0);
});

test('an invalid status or missing CSRF token keeps the console closed and shows a useful error', async ({
  page,
}) => {
  const host = await consoleHost(page, false);
  await page.route('**/api/auth/status', (route) => route.fulfill({ json: {} }), { times: 1 });
  await page.goto('/pair');
  await expect(page.locator('.auth-form [role=alert]')).toContainText('unexpected response');
  await page.route('**/api/csrf-token', (route) => route.fulfill({ json: {} }), { times: 1 });
  await signIn(page);
  await expect(page.locator('#auth-form-error')).toContainText('verify this request');
  expect(host.remembered).toHaveLength(0);
  expect(host.reads).toBe(0);
  expect(host.renewals).toBe(0);
});
