/**
 * The migration guard: every backend call in `lib/api` (and `lib/agent`) goes
 * through the transport facade, never the Tauri specifier directly.
 *
 * Test files are excluded on purpose: they mock
 * `@tauri-apps/api/core`/`event`, which is exactly how the 30 existing test
 * files keep intercepting calls - the facade re-exports the shim, and a mock is
 * keyed by resolved module id.
 *
 * If this fails, the offender list is the fix list. Keep the fix to the import
 * line (and the payload adapter, when moving off Tauri's event envelope).
 */
import { describe, expect, it } from 'vitest';

const SOURCES = import.meta.glob(['../../api/**/*.ts', '../../agent/**/*.ts'], {
  query: '?raw',
  import: 'default',
  eager: true,
}) as Record<string, string>;

/** A real import, static or dynamic - not a mention in a comment. */
const CORE_IMPORT = /from\s*['"]@tauri-apps\/api\/core['"]|import\(\s*['"]@tauri-apps\/api\/core['"]/;
const EVENT_IMPORT = /from\s*['"]@tauri-apps\/api\/event['"]|import\(\s*['"]@tauri-apps\/api\/event['"]/;

const isTest = (path: string) => /[\\/]__tests__[\\/]/.test(path) || /\.test\.[^.]+$/.test(path);

/**
 * Documented hold-outs, each with the reason it cannot move yet.
 *
 * Both listeners are registered by call sites whose behaviour is asserted from
 * non-owned tests that mock the RAW event module:
 *   - `lspAdmin.ts` -> `lib/lsp/__tests__/installProgressWiring.test.ts`
 *   - `workspaceSearch.ts` -> `features/search/__tests__/SearchPanel.test.tsx`
 *
 * The transport refuses to listen outside Tauri (`tauri.test.ts` pins that), so
 * each call site has to move in the same change as its test.
 */
const EVENT_HOLDOUTS = ['api/lspAdmin.ts', 'api/workspaceSearch.ts'];

const production = Object.entries(SOURCES).filter(([path]) => !isTest(path));
const normalised = (path: string) => path.replace(/\\/g, '/');

const coreOffenders = production.filter(([, text]) => CORE_IMPORT.test(text)).map(([path]) => normalised(path));

const eventOffenders = production
  .filter(([, text]) => EVENT_IMPORT.test(text))
  .map(([path]) => normalised(path))
  .filter((path) => !EVENT_HOLDOUTS.some((holdout) => path.endsWith(holdout)));

describe('direct Tauri imports', () => {
  it('never imports @tauri-apps/api/core from lib/api or lib/agent', () => {
    expect(coreOffenders).toEqual([]);
  });

  it('only leaves the documented event hold-out importing @tauri-apps/api/event', () => {
    expect(eventOffenders).toEqual([]);
  });

  it('scanned the whole tree, so an empty result means clean and not blind', () => {
    // 66 lib/api files plus the lib/agent ones were migrated; a pattern typo
    // that matched nothing would otherwise pass the guard silently.
    expect(production.length).toBeGreaterThan(70);
  });
});
