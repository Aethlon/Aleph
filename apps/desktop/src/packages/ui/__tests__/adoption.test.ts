// Adoption guard: a primitive only counts as wired when a real consumer
// imports it. Update this table (and the report in packages/ui/README) when a
// surface starts or stops using a canonical primitive.
// @ts-expect-error - @types/node is not installed; vitest runs in node so fs/path are available at runtime
import { existsSync, readFileSync } from 'node:fs';
// @ts-expect-error - as above
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import { getRegistryEntry } from '../registry';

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

const FRONTEND_ROOT = findFrontendRoot();

interface Adoption {
  primitive: string;
  /** Repo-relative to frontend/, e.g. `src/components/settings/ThemePicker.tsx`. */
  consumers: string[];
  /** The import path fragment the consumer must contain. */
  module: string;
}

const ADOPTION: Adoption[] = [
  {
    primitive: 'Button',
    consumers: ['src/components/settings/tabs/AppearanceTab.tsx', 'src/packages/settings/shared.tsx'],
    module: '/button',
  },
  {
    primitive: 'ButtonGroup',
    consumers: ['src/components/settings/tabs/AppearanceTab.tsx'],
    module: '/button-group',
  },
  {
    primitive: 'Badge',
    consumers: ['src/components/settings/ThemePicker.tsx'],
    module: '/Badge',
  },
  {
    primitive: 'Input',
    consumers: ['src/components/settings/ThemePicker.tsx'],
    module: '/Input',
  },
  {
    primitive: 'DropdownMenu',
    consumers: [
      'src/components/settings/ThemePicker.tsx',
      'src/components/settings/tabs/AppearanceTab.tsx',
    ],
    module: '/DropdownMenu',
  },
  {
    primitive: 'ScrollArea',
    consumers: ['src/components/ThemePicker.tsx'],
    module: '/scroll-area',
  },
  {
    primitive: 'Separator',
    consumers: ['src/packages/settings/SettingsPage.tsx'],
    module: '/separator',
  },
  {
    primitive: 'Tooltip',
    consumers: ['src/components/ui/tooltip.tsx'],
    module: '/primitives/tooltip',
  },
];

describe('@haru/ui adoption', () => {
  it.each(ADOPTION)('$primitive is imported by its consumer', ({ primitive, consumers, module }) => {
    const entry = getRegistryEntry(primitive);
    expect(entry, `${primitive} must exist in the registry`).toBeDefined();
    expect(entry?.file, `${primitive} must have a canonical file`).toBeTruthy();
    expect(existsSync(path.join(FRONTEND_ROOT, 'src/packages/ui', entry?.file ?? ''))).toBe(true);

    for (const consumer of consumers) {
      const source = readFileSync(path.join(FRONTEND_ROOT, consumer), 'utf8');
      const importRe = new RegExp(
        `(?:from|import)\\s*['"][^'"]*${module.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}['"]`,
      );
      expect(importRe.test(source), `${consumer} must import ${primitive} from ${module}`).toBe(true);
    }
  });

  it('keeps the theme menu on the canonical dropdown instead of a second popover', () => {
    const source = readFileSync(
      path.join(FRONTEND_ROOT, 'src/components/settings/ThemePicker.tsx'),
      'utf8',
    );
    expect(source).not.toMatch(/\/popover['"]/);
    expect(source).toMatch(/\/DropdownMenu['"]/);
  });

  it('keeps the IDE toast host on the shadcn Sonner toaster', () => {
    const source = readFileSync(path.join(FRONTEND_ROOT, 'src/components/Toasts.tsx'), 'utf8');
    expect(source).toMatch(/from 'sonner'/);
    expect(source).toMatch(/ui\/sonner/);
  });
});
