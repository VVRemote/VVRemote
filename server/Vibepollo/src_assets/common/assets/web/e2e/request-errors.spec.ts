import { expect, localRoute, test } from './fixtures';

const rejected = { status: false, error: 'internal-fixture-detail', message: 'private-fixture-detail' };

test.beforeEach(async ({ page }) => {
  await localRoute(page, '**/api/**', async (route, request) => {
    const path = new URL(request.url()).pathname;
    if (!path.startsWith('/api/') || path.endsWith('.ts')) return route.fallback();
    let json: unknown = { status: true };
    if (path === '/api/configLocale') json = { locale: 'en' };
    else if (path === '/api/auth/status')
      json = { authenticated: true, credentials_configured: true, login_required: false };
    else if (path === '/api/csrf-token') json = { csrf_token: 'fixture' };
    else if (path === '/api/metadata') json = { platform: 'linux' };
    else if (path === '/api/apps' && request.method() === 'GET')
      json = { apps: [], 'restorable-system-apps': [{ id: 'desktop', name: 'Desktop' }] };
    else if (path === '/api/apps') json = rejected;
    else if (path === '/api/apps/system/desktop/restore' || path === '/api/token/routes')
      return route.fulfill({ status: 403, json: rejected });
    else if (path === '/api/tokens') json = { tokens: [{ hash: 'example', scopes: [] }] };
    else if (path === '/api/token/example') json = rejected;
    else if (path === '/api/display-devices' || path.endsWith('/games')) json = [];
    await route.fulfill({ json });
  });
});

test('failed app save keeps the draft and hides internal details on both API failure paths', async ({
  page,
}) => {
  await page.goto('/library/new');
  const draft = page.locator('#app-name');
  await draft.fill('Example');
  const save = page.getByRole('button', { name: 'Save application', exact: true }).last();
  await save.click();
  const alert = page.getByRole('alert');
  await expect(alert).toContainText('Unable to save this application.');
  await expect(alert).not.toContainText(/save-rejected|fixture-detail/);
  await localRoute(page, '**/api/apps', (route) => route.fulfill({ status: 503, json: rejected }));
  await save.click();
  await expect(alert).toContainText('The host is temporarily unavailable.');
  await expect(alert).not.toContainText(/request-failed|fixture-detail/);
  await expect(draft).toHaveValue('Example');
});

test('restore reports a translated action and permission error beside the retry button', async ({
  page,
}) => {
  await page.addInitScript(() => localStorage.setItem('vibepollo.ui.locale', 'zh'));
  await page.goto('/library');
  const section = page.getByRole('region', { name: '恢复系统应用' });
  const restore = section.getByRole('button', { name: '恢复Desktop' });
  await restore.click();
  const alert = section.getByRole('alert');
  await expect(alert).toContainText('无法恢复此系统应用。');
  await expect(alert).toContainText('权限');
  await expect(alert).not.toContainText(/request-failed|fixture-detail/);
  await expect(restore).toBeEnabled();
});

test('API token errors keep the operation visible without showing server detail fields', async ({
  page,
}) => {
  await page.goto('/api-tokens');
  await expect(page.getByText(/Unable to load the API route catalog/)).toBeVisible();
  await expect(page.getByText(/permission to perform this action/)).toBeVisible();
  await page.getByRole('button', { name: 'Revoke token example' }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByRole('button', { name: 'Revoke', exact: true }).click();
  await expect(dialog.getByRole('alert')).toContainText('Unable to revoke this token');
  await expect(page.locator('body')).not.toContainText(/fixture-detail|request-failed/);
});
