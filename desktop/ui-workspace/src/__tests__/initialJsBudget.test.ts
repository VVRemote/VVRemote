import { expect, it } from 'vitest';
import { initialScripts } from '../../scripts/initialJsBudget';

it('counts public scripts, preloads and transitive static imports once across cycles', () => {
  const html = `
    <script src="/appearance.js"></script>
    <script type="module" crossorigin src="/assets/index.js"></script>
    <link rel="modulepreload" crossorigin href="./assets/shared.js">
    <link rel="modulepreload" crossorigin href="/assets/preloaded.js?v=1">
    <link rel="stylesheet" href="/assets/index.css">
  `;
  const chunks: Record<string, { imports: string[]; dynamicImports?: string[] }> = {
    'assets/index.js': { imports: ['assets/shared.js'], dynamicImports: ['assets/settings.js'] },
    'assets/shared.js': { imports: ['assets/icons.js'] },
    'assets/icons.js': { imports: ['assets/shared.js'] },
    'assets/settings.js': { imports: ['assets/settings-icons.js'] },
  };
  expect(initialScripts(html, file => chunks[file]?.imports ?? [])).toEqual(new Set([
    'appearance.js', 'assets/index.js', 'assets/shared.js', 'assets/preloaded.js', 'assets/icons.js',
  ]));
});
