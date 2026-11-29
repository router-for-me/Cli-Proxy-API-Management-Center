import { describe, expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';

const readProjectFile = (path: string) =>
  readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const packageJson = JSON.parse(readProjectFile('package.json')) as { packageManager: string };
const bunVersion = packageJson.packageManager.match(/^bun@(\d+\.\d+\.\d+)$/)?.[1];

describe('Bun toolchain version', () => {
  test('pins an exact Bun release', () => {
    expect(bunVersion).toBeDefined();
  });

  // release.yml builds the Rust Rune UI and does not install Bun.
  test('.github/workflows/ci.yml uses the pinned Bun release', () => {
    expect(readProjectFile('.github/workflows/ci.yml')).toContain(`bun-version: '${bunVersion}'`);
  });

  test.each(['README.md', 'README_CN.md'])('%s documents the pinned Bun release', (path) => {
    expect(readProjectFile(path)).toContain(`**Bun ${bunVersion}**`);
  });

  test('repository guidance documents the pinned Bun release', () => {
    expect(readProjectFile('AGENTS.md')).toContain(`\`bun@${bunVersion}\``);
  });
});
