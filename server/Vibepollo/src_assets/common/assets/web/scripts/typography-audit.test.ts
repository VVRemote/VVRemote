import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import { extname, join, relative } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const webRoot = fileURLToPath(new URL("../", import.meta.url));
const ignoredDirs = new Set(["node_modules", "dist", "e2e", "scripts", "generated", "docs"]);
const scannedExtensions = new Set([".css", ".vue", ".html"]);
const hardcodedPxTypographyPattern = /\b(font-size|line-height)\s*:\s*[0-9.]+\s*px\b/i;

async function collectFiles(directory: string, output: string[] = []): Promise<string[]> {
  const entries = await readdir(directory, { withFileTypes: true });
  for (const entry of entries) {
    if (entry.isDirectory()) {
      if (!ignoredDirs.has(entry.name)) {
        await collectFiles(join(directory, entry.name), output);
      }
      continue;
    }
    if (scannedExtensions.has(extname(entry.name).toLowerCase())) {
      output.push(join(directory, entry.name));
    }
  }
  return output;
}

test("styles/tokens.css emits rem font-size tokens and unitless line-height tokens", async () => {
  const tokensCss = await readFile(join(webRoot, "styles/tokens.css"), "utf8");
  const sizeMatches = [...tokensCss.matchAll(/--vs-type-size-([a-z-]+)\s*:\s*([^;]+);/g)];
  const lineHeightMatches = [
    ...tokensCss.matchAll(/--vs-type-line-height-([a-z-]+)\s*:\s*([^;]+);/g),
  ];

  assert.equal(sizeMatches.length, 7, "expected 7 semantic --vs-type-size-* tokens");
  assert.equal(lineHeightMatches.length, 7, "expected 7 semantic --vs-type-line-height-* tokens");

  for (const [, name, rawValue] of sizeMatches) {
    const value = rawValue.trim();
    assert.match(
      value,
      /^(?:\d+(?:\.\d+)?|\.\d+)rem$/,
      `--vs-type-size-${name} must use rem (found "${value}")`,
    );
  }

  for (const [, name, rawValue] of lineHeightMatches) {
    const value = rawValue.trim();
    assert.match(
      value,
      /^(?:\d+(?:\.\d+)?|\.\d+)$/,
      `--vs-type-line-height-${name} must be a unitless number (found "${value}")`,
    );
  }
});

test("no hardcoded px font-size or line-height declarations exist in Vibepollo web UI", async () => {
  const files = await collectFiles(webRoot);
  const violations: string[] = [];

  for (const filePath of files) {
    const contents = await readFile(filePath, "utf8");
    const lines = contents.split(/\r?\n/);
    for (let index = 0; index < lines.length; index++) {
      const line = lines[index]!;
      if (hardcodedPxTypographyPattern.test(line)) {
        violations.push(`${relative(webRoot, filePath)}:${index + 1}: ${line.trim()}`);
      }
    }
  }

  assert.deepEqual(
    violations,
    [],
    `Found hardcoded px typography declarations:\n${violations.join("\n")}`,
  );
});

test("styles/base.css does not lock html root font-size to a fixed px value", async () => {
  const baseCss = await readFile(join(webRoot, "styles/base.css"), "utf8");
  const htmlBlockMatch = baseCss.match(/\bhtml\s*\{([^}]*)\}/);
  assert.ok(htmlBlockMatch, "expected html rule in styles/base.css");
  assert.equal(
    /\bfont-size\s*:\s*[0-9.]+\s*px\b/i.test(htmlBlockMatch[1]!),
    false,
    "html rule in styles/base.css must not set a fixed px font-size",
  );
});
