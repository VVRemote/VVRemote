import { readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import type { Plugin } from 'vite';

const limit = 350_000;

// Count emitted bytes before compression. Include public scripts (appearance.js)
// and module preloads. Exclude import() edges, including the selected locale.
export function initialScripts(html: string, importsOf: (file: string) => string[]) {
  const files = new Set<string>();
  for (const [, file] of html.matchAll(/<(?:script|link)\b[^>]*?\s(?:src|href)\s*=\s*["'](?:\.\/|\/)?([^"']+?\.m?js)(?:[?#][^"']*)?["']/gi)) {
    files.add(file);
  }
  for (const file of files) {
    for (const dependency of importsOf(file)) files.add(dependency);
  }
  return files;
}

export function initialJsBudget(): Plugin {
  return {
    name: 'workbench-initial-js-budget',
    apply: 'build',
    writeBundle({ dir }, bundle) {
      if (!dir) this.error('Expected a workbench output directory');
      const html = readFileSync(path.join(dir, 'index.html'), 'utf8');
      const files = initialScripts(html, file => {
        const item = bundle[file];
        return item?.type === 'chunk' ? item.imports : [];
      });
      if (!Object.values(bundle).some(item => item.type === 'chunk' && item.isEntry && files.has(item.fileName))) {
        this.error('Could not find the workbench JS entry in index.html');
      }
      let bytes = 0;
      for (const file of files) bytes += statSync(path.join(dir, file)).size;
      const message = `Initial static JS: ${bytes} / ${limit} bytes (${files.size} scripts)`;
      if (bytes > limit) this.error(message);
      this.info(message);
    },
  };
}
