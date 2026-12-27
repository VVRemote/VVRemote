import { defineConfig } from '@playwright/test';
import base from './playwright.config';

export default defineConfig({
  ...base,
  testMatch: ['application-display.spec.ts', 'application-rtx-hdr.spec.ts'],
  testIgnore: [],
  webServer: [
    ...(Array.isArray(base.webServer) ? base.webServer : [base.webServer!]),
    {
      command:
        'npm run build && node node_modules/vite/bin/vite.js preview --host 127.0.0.1 --port 5174 --strictPort',
      env: { SUNSHINE_LEGACY_WEB_OUTPUT_DIR: '/tmp/vibepollo-app-display-legacy' },
      cwd: '../web-legacy',
      url: 'http://127.0.0.1:5174/classic/applications',
      reuseExistingServer: !process.env.CI,
    },
  ],
});
