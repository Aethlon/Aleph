// The settings surface must inherit the user's text scale. It previously
// redeclared the whole --font-* ladder in fixed pixels, which silently ignored
// the 13–22px base size set in Appearance.
// @ts-expect-error - @types/node is not installed; vitest runs in node so fs/path are available at runtime
import { existsSync, readFileSync } from 'node:fs';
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

const SETTINGS_CSS = path.join(
  findFrontendRoot(),
  'src/components/settings/settings.css',
);

describe('settings typography', () => {
  it('does not redeclare the type scale', () => {
    const css = readFileSync(SETTINGS_CSS, 'utf8');
    expect(css).not.toMatch(/--font-(?:3xs|2xs|xs|sm|md|lg|xl|2xl|3xl|4xl)\s*:/);
  });

  it('does not pin a root font size on the settings screen', () => {
    const css = readFileSync(SETTINGS_CSS, 'utf8');
    const screenBlock = /\.haru-settings-screen\s*\{([^}]*)\}/.exec(css)?.[1] ?? '';
    expect(screenBlock).not.toMatch(/font-size\s*:/);
  });
});
