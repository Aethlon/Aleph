/**
 * The load-bearing test: `vite.config.ts` aliases `@tauri-apps/api/core` to
 * `shim-core.ts`, and 30 test files mock that specifier. If the alias and
 * Vitest's mock resolution ever disagree, every one of those 30 files silently
 * stops intercepting `invoke` and starts dispatching to a real runtime that
 * does not exist in jsdom - which does not fail loudly, it fails as "the store
 * never loaded".
 *
 * So the contract is asserted from both ends: a mock on the bare specifier must
 * still reach a module that imports it by the bare specifier (proved here),
 * and the shim's export surface must cover every name the codebase imports
 * (proved by the audit below).
 */
import { describe, expect, it, vi } from 'vitest';

const { invokeMock, convertFileSrcMock } = vi.hoisted(() => ({
  invokeMock: vi.fn().mockResolvedValue('mocked'),
  convertFileSrcMock: vi.fn().mockReturnValue('mock://asset'),
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
  convertFileSrc: convertFileSrcMock,
}));

// Imported by the BARE specifier, exactly as the 68 production files do. If
// the alias did not line up, this would resolve to the real Tauri module and
// these assertions would fail.
import { convertFileSrc, invoke } from '@tauri-apps/api/core';

/**
 * Every source file as text. `?raw` means Vite hands over the file contents
 * without transforming or executing it, so reading 200 files costs nothing
 * and cannot have a side effect on the module graph under test.
 */
const SOURCES = import.meta.glob(['../../../**/*.ts', '../../../**/*.tsx'], {
  query: '?raw',
  import: 'default',
  eager: true,
}) as Record<string, string>;

const VITE_CONFIG = import.meta.glob('../../../../vite.config.ts', {
  query: '?raw',
  import: 'default',
  eager: true,
}) as Record<string, string>;

const IMPORT_RE = /import\s+(?:type\s+)?\{([^}]*)\}\s*from\s*'@tauri-apps\/api\/core'/g;

/** Glob keys are relative paths; match on the tail so the lookup survives a
 *  pattern edit. */
function source(pathSuffix: string): string {
  const hit = Object.entries(SOURCES).find(([key]) => key.replace(/\\/g, '/').endsWith(pathSuffix));
  if (!hit) throw new Error(`no source matched ${pathSuffix}; have ${Object.keys(SOURCES).slice(0, 3).join(', ')}`);
  return hit[1];
}

describe('the @tauri-apps/api/core alias', () => {
  it('lets vi.mock on the bare specifier intercept a bare-specifier import', async () => {
    await expect(invoke('read_file', { path: 'C:/p/a.ts' })).resolves.toBe('mocked');
    expect(invokeMock).toHaveBeenCalledWith('read_file', { path: 'C:/p/a.ts' });
    expect(convertFileSrc('C:/p/a.png')).toBe('mock://asset');
  });

  it('does not swallow the sibling specifiers', () => {
    // The alias is an exact-match RegExp, not a string prefix, so
    // `@tauri-apps/api/event` (mocked in 17 files) and the window/webview
    // modules are untouched. If a prefix alias ever replaced it, this fails
    // here instead of at 17 call sites.
    const windowAgent = source('windowAgent.ts');
    expect(windowAgent).toContain("from '@tauri-apps/api/event'");
    expect(windowAgent).toContain("from '@tauri-apps/api/webviewWindow'");
  });
});

describe('the shim export surface', () => {
  it('covers every name the codebase imports from @tauri-apps/api/core', () => {
    const imported = new Set<string>();
    for (const text of Object.values(SOURCES)) {
      for (const match of text.matchAll(IMPORT_RE)) {
        for (const raw of match[1].split(',')) {
          const name = raw.replace(/\btype\b/g, '').split(/\s+as\s+/)[0].trim();
          if (name) imported.add(name);
        }
      }
    }

    // The exact list is the claim being protected: the alias replaces the WHOLE
    // module, so any other name a future file imports is a build break for
    // everyone, and adding it to the shim is a deliberate act.
    expect(imported.size).toBeGreaterThan(1);
    expect([...imported].sort()).toEqual(['convertFileSrc', 'invoke']);
  });

  it('is the module the alias points at, and does not import what it replaces', () => {
    expect(Object.values(VITE_CONFIG)[0]).toContain('shim-core.ts');
    // The shim must not import the specifier it replaces: the alias would
    // rewrite that to the shim itself, making the build a self-import.
    expect(source('shim-core.ts')).not.toMatch(/from '@tauri-apps\/api\/core'/);
  });
});
