// Token hygiene: the shared packages are the layer every surface copies from,
// so they stay free of colour literals. The theme contract itself
// (`packages/ui/tokens`) is the one allowed source.
// @ts-expect-error - @types/node is not installed; vitest runs in node so fs/path are available at runtime
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
// @ts-expect-error - as above
import path from 'node:path';
import { describe, expect, it } from 'vitest';

declare const process: { cwd(): string };

function findFrontendRoot(start = process.cwd()): string {
  let dir = start;
  for (;;) {
    if (existsSync(path.join(dir, 'src/packages/ui/registry.ts'))) return dir;
    if (existsSync(path.join(dir, 'frontend/src/packages/ui/registry.ts'))) {
      return path.join(dir, 'frontend');
    }
    const parent = path.dirname(dir);
    if (parent === dir) throw new Error(`frontend root not found from ${start}`);
    dir = parent;
  }
}

const SRC_ROOT = path.join(findFrontendRoot(), 'src');
const PACKAGES = ['packages/ui', 'packages/settings', 'packages/commands'];
const LITERAL = /#(?:[0-9a-fA-F]{3,8})\b|rgba?\(/;

function walk(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const full = path.join(dir, name);
    if (statSync(full).isDirectory()) {
      if (name === 'node_modules' || name === '__tests__') continue;
      walk(full, out);
    } else if (/\.(ts|tsx|css)$/.test(name) && !/\.test\./.test(name)) {
      out.push(full);
    }
  }
  return out;
}

describe('shared package colour hygiene', () => {
  it('has no raw hex/rgba outside the theme contract', () => {
    const violations: string[] = [];
    for (const pkg of PACKAGES) {
      for (const file of walk(path.join(SRC_ROOT, pkg))) {
        if (file.split(path.sep).join('/').includes('/packages/ui/tokens/')) continue;
        const source = readFileSync(file, 'utf8');
        if (LITERAL.test(source)) violations.push(path.relative(SRC_ROOT, file).split(path.sep).join('/'));
      }
    }
    expect(violations).toEqual([]);
  });
});

describe('structural radius contract', () => {
  // `var(--radius-pill)` / `var(--radius-circle)` are referenced by dozens of
  // call sites across the app. They have to exist in the theme contract or
  // every one of those declarations is invalid at computed-value time (and
  // silently renders a square).
  it('declares the pill and circle radii in foundation', () => {
    const foundation = readFileSync(
      path.join(SRC_ROOT, 'packages/ui/tokens/foundation.css'),
      'utf8',
    );
    expect(foundation).toMatch(/--radius-pill:\s*999px;/);
    expect(foundation).toMatch(/--radius-circle:\s*50%;/);
  });
});
