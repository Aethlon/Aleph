/**
 * Reading one language's last start failure out of an `lsp_list_servers` payload.
 *
 * The rendering is pinned in `serverRowDuplication.test.tsx`; what this file
 * pins is the join itself, because it is where a reason gets silently lost:
 *
 *  * the rows are keyed on `language_id`, not on `name` — a custom server
 *    registered under a display name is still one language, and two configs can
 *    share a language (`.yaml` and `.yml`, TypeScript and JavaScript both running
 *    `typescript-language-server`);
 *  * `null` for "nothing on record" must stay distinct from "no such row";
 *  * a reason is passed through verbatim. It is the backend's own words, and the
 *    one place they exist.
 */
import { describe, it, expect, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));
vi.mock('monaco-editor', () => ({ editor: { getModels: () => [] } }));

import { lastFailureFor } from '../lspStore';
import type { LspServerInfo } from '../../api/lspAdmin';

function row(over: Partial<LspServerInfo> & { language_id: string }): LspServerInfo {
  return {
    name: over.language_id,
    command: `${over.language_id}-language-server`,
    args: ['--stdio'],
    file_extensions: ['x'],
    initialization_options: null,
    enabled: true,
    builtin: true,
    // Always stated rather than spread in: a test whose fixture omits the
    // provenance would compile fine and then assert against `undefined`, which
    // is the exact "which source of truth is this?" question `source` exists to
    // answer.
    source: 'builtin',
    extension_id: null,
    running: false,
    server_id: null,
    last_error: null,
    last_error_at: null,
    ...over,
  };
}

const REASON = 'the server exited with exit code: 1 before answering initialize. Its output was:\nerror: component not installed';

describe('reading the last recorded failure for a language', () => {
  it('finds the row for that language and hands back the reason and the time', () => {
    const rows = [
      row({ language_id: 'go' }),
      row({ language_id: 'rust', last_error: REASON, last_error_at: 1_700_000_000_000 }),
    ];

    expect(lastFailureFor(rows, 'rust')).toEqual({ message: REASON, at: 1_700_000_000_000 });
  });

  it('keeps the reason exactly as the backend wrote it, newlines and all', () => {
    // The reason is not a label — the backend appends the server's own stderr to
    // it, so anything that collapses whitespace here would throw away the only
    // line that says what went wrong.
    const failure = lastFailureFor([row({ language_id: 'rust', last_error: REASON })], 'rust');
    expect(failure?.message).toBe(REASON);
    expect(failure?.message.split('\n')).toHaveLength(2);
  });

  it('is keyed on the language, not the display name', () => {
    // Two configs can serve one language, and a custom server can rename a row;
    // neither is a different server to look up.
    const rows = [
      row({ language_id: 'typescript', name: 'TypeScript', last_error: 'tsserver: cannot find module' }),
      row({ language_id: 'javascript', name: 'JavaScript' }),
    ];
    expect(lastFailureFor(rows, 'typescript')?.message).toBe('tsserver: cannot find module');
  });

  it('reports nothing for a language with no failure on record', () => {
    // The healthy case, and it has to be distinguishable from the broken one:
    // "has not failed" and "was never tried" are different states.
    const rows = [row({ language_id: 'go' }), row({ language_id: 'rust', last_error: REASON })];
    expect(lastFailureFor(rows, 'go')).toBeNull();
  });

  it('reports nothing for a language that is not in the list at all', () => {
    expect(lastFailureFor([row({ language_id: 'go' })], 'zig')).toBeNull();
    expect(lastFailureFor([], 'go')).toBeNull();
  });

  it('treats a blank reason as no reason rather than rendering an empty failure', () => {
    // A row with `last_error: ""` is not a server with something to say.
    expect(lastFailureFor([row({ language_id: 'go', last_error: '   ' })], 'go')).toBeNull();
  });

  it('reads a payload from a build that does not send the field', () => {
    // The key genuinely absent, as it is from a backend that predates it:
    // `undefined` rather than `null`. An older backend is not a server in
    // trouble, so it must not be rendered as one.
    const legacy = row({ language_id: 'go' });
    Reflect.deleteProperty(legacy, 'last_error');
    Reflect.deleteProperty(legacy, 'last_error_at');
    expect(lastFailureFor([legacy], 'go')).toBeNull();
  });

  it('reports the reason with no time when the backend sent no time', () => {
    const failure = lastFailureFor([row({ language_id: 'rust', last_error: REASON })], 'rust');
    expect(failure).toEqual({ message: REASON, at: null });
  });
});