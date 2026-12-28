import path from 'node:path';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { normalizePath } from 'vite';
import { defineConfig } from 'vitest/config';
import { initialJsBudget } from './scripts/initialJsBudget';

const sourceRoot = normalizePath(path.resolve(__dirname, 'src')) + '/';

export default defineConfig({
  plugins: [react(), tailwindcss(), initialJsBudget()],
  // Preserve each distinct license once per chunk, including Lucide's repeated ISC notice.
  esbuild: { legalComments: 'eof' },
  clearScreen: false,
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './src'),
    },
  },
  server: {
    port: 1420,
    strictPort: true,
  },
  build: {
    target: 'es2022',
    outDir: 'dist',
    rollupOptions: {
      output: {
        onlyExplicitManualChunks: true,
        manualChunks(id, { getModuleInfo }) {
          if (id === '\0commonjsHelpers.js' || /\/node_modules\/(react-dom|react|scheduler)\//.test(id)) {
            return 'react-runtime';
          }
          if (!id.startsWith(sourceRoot)) return;
          // Follow only static source imports back to App. Pulling dependencies
          // into this chunk implicitly would include lazy views' Lucide exports.
          const seen = new Set<string>();
          function fromApp(source: string): boolean {
            if (!source.startsWith(sourceRoot) || seen.has(source)) return false;
            if (source === sourceRoot + 'App.tsx') return true;
            seen.add(source);
            return getModuleInfo(source)?.importers.some(fromApp) ?? false;
          }
          if (fromApp(id)) return 'workbench';
        },
      },
    },
    emptyOutDir: true,
  },
  test: {
    environment: 'jsdom',
    globals: true,
    setupFiles: ['./src/__tests__/setup.ts'],
  },
});
