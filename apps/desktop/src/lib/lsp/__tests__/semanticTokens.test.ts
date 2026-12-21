/**
 * Pure-function + client coverage for semantic highlighting:
 *   - the legend is the LSP 3.17 spec order (the index IS the wire value),
 *   - every legend type has a theme mapping onto the same `--syntax-*` tokens
 *     the Monarch rules use, so the two colour systems agree,
 *   - the relative-encoded payload decodes to absolute spans with resolved
 *     type/modifier names (i.e. to theme keys),
 *   - a server with no semantic support degrades to "no tokens, no error",
 *     and is asked exactly once.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const mockInvoke = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: () => Promise.resolve(() => {}),
}));

vi.mock('monaco-editor', () => ({
  editor: { getModels: () => [] },
}));

import {
  decodeSemanticTokens,
  LspClient,
  LSP_SEMANTIC_TOKEN_MODIFIERS,
  LSP_SEMANTIC_TOKEN_TYPES,
  SEMANTIC_TOKEN_LEGEND,
  SEMANTIC_TOKEN_THEME_VARS,
  semanticTokenSaturate,
} from '../lspClient';
import { getLanguageRegistry } from '../languages';

// The relative-encoded payload of a snippet: `const { data, resultId }` from a
// two-line answer. Modifier bits are a bitmask over the legend order, so
// 1 << 4 (deprecated) | 1 << 5 (abstract) = 48.
const RELATIVE_TOKENS = [
  0, 0, 5, 12, 0, // line 0 col 0 len 5  type 12 (function)
  0, 7, 5, 8, 0, //        col 7 len 5  type 8  (variable)
  1, 0, 4, 1, 48, // line 1 col 0 len 4  type 1  (type) + deprecated + abstract
];

beforeEach(() => {
  mockInvoke.mockReset();
  // The registry is normally filled from `lsp_get_default_configs`; the client
  // refuses to start a language it has no config for.
  const registry = getLanguageRegistry();
  for (const [languageId, exts] of [
    ['typescript', ['ts']],
    ['python', ['py']],
    ['rust', ['rs']],
    ['go', ['go']],
  ] as const) {
    registry.register({
      name: languageId,
      language_id: languageId,
      command: `${languageId}-server`,
      args: [],
      file_extensions: [...exts],
      enabled: true,
    });
  }
});

describe('legend', () => {
  it('is the LSP 3.17 order - the index is the wire value', () => {
    expect(LSP_SEMANTIC_TOKEN_TYPES).toHaveLength(23);
    expect(LSP_SEMANTIC_TOKEN_TYPES[0]).toBe('namespace');
    expect(LSP_SEMANTIC_TOKEN_TYPES[12]).toBe('function');
    expect(LSP_SEMANTIC_TOKEN_TYPES[22]).toBe('decorator');
    expect(LSP_SEMANTIC_TOKEN_MODIFIERS).toHaveLength(10);
    expect(LSP_SEMANTIC_TOKEN_MODIFIERS[4]).toBe('deprecated');
    expect(SEMANTIC_TOKEN_LEGEND.tokenTypes).toEqual([...LSP_SEMANTIC_TOKEN_TYPES]);
    expect(SEMANTIC_TOKEN_LEGEND.tokenModifiers).toEqual([...LSP_SEMANTIC_TOKEN_MODIFIERS]);
  });

  it('has a theme mapping for every token type, and no extras', () => {
    // A type with no mapping gets no colour at all - monaco reports NO_STYLING
    // and the token renders as flat body text.
    expect(Object.keys(SEMANTIC_TOKEN_THEME_VARS).sort()).toEqual([...LSP_SEMANTIC_TOKEN_TYPES].sort());
  });

  it('gives every type a resolvable theme token', () => {
    for (const type of LSP_SEMANTIC_TOKEN_TYPES) {
      const vars = SEMANTIC_TOKEN_THEME_VARS[type];
      expect(vars.length, `${type} has no theme token`).toBeGreaterThan(0);
      for (const v of vars) expect(v.startsWith('--'), `${type}  ${v}`).toBe(true);
    }
    // A keyword IS the keyword colour and a string IS the string colour, from
    // whichever system classified it.
    expect(SEMANTIC_TOKEN_THEME_VARS.comment).toContain('--syntax-comment');
    expect(SEMANTIC_TOKEN_THEME_VARS.string).toContain('--syntax-string');
    expect(SEMANTIC_TOKEN_THEME_VARS.number).toContain('--syntax-number');
    expect(SEMANTIC_TOKEN_THEME_VARS.keyword).toContain('--syntax-keyword');
    // But the roles a server can tell apart must be told apart here too. This
    // once asserted method and function were identical, which is precisely the
    // complaint that a receiver and a plain call looked the same.
    expect(SEMANTIC_TOKEN_THEME_VARS.method).not.toEqual(SEMANTIC_TOKEN_THEME_VARS.function);
    for (const role of ['parameter', 'property', 'variable', 'type', 'enumMember'] as const) {
      expect(SEMANTIC_TOKEN_THEME_VARS[role][0], `${role} leads with a --sem-* slot`).toMatch(
        /^--sem-/,
      );
    }
    // Flat text is only allowed where the design says so.
    expect(semanticTokenSaturate('variable')).toBeUndefined();
    expect(semanticTokenSaturate('function')).toBeGreaterThan(0);
    expect(semanticTokenSaturate('nonsense')).toBeUndefined();
  });
});

describe('decodeSemanticTokens', () => {
  it('turns relative deltas into absolute spans with resolved legend names', () => {
    expect(decodeSemanticTokens(RELATIVE_TOKENS)).toEqual([
      { line: 0, startChar: 0, length: 5, tokenType: 'function', modifiers: [] },
      { line: 0, startChar: 7, length: 5, tokenType: 'variable', modifiers: [] },
      { line: 1, startChar: 0, length: 4, tokenType: 'type', modifiers: ['deprecated', 'abstract'] },
    ]);
  });

  it('names the theme key each span resolves to', () => {
    const spans = decodeSemanticTokens(RELATIVE_TOKENS);
    for (const span of spans) {
      expect(SEMANTIC_TOKEN_THEME_VARS).toHaveProperty(span.tokenType);
    }
  });

  it('treats the first token of a line as absolute and the rest as relative', () => {
    const spans = decodeSemanticTokens([4, 10, 2, 8, 0, 0, 3, 3, 8, 0, 0, 1, 1, 8, 0]);
    expect(spans.map((s) => [s.line, s.startChar])).toEqual([
      [4, 10],
      [4, 13],
      [4, 14],
    ]);
  });

  it('survives a truncated, empty or out-of-range payload', () => {
    expect(decodeSemanticTokens([])).toEqual([]);
    expect(decodeSemanticTokens([0, 0, 4])).toEqual([]);
    // An unknown type index must not produce a span that resolves to nothing.
    const [span] = decodeSemanticTokens([0, 0, 4, 999, 0]);
    expect(span?.tokenType).toBe('variable');
    // A zero-length token paints nothing and is dropped.
    expect(decodeSemanticTokens([0, 0, 0, 12, 0])).toEqual([]);
  });
});

describe('LspClient.getSemanticTokens', () => {
  it('returns the raw payload for a server that supports it', async () => {
    const client = new LspClient();
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'lsp_start') return 'typescript-1';
      if (cmd === 'lsp_list') return [{ server_id: 'typescript-1', capabilities: { semanticTokensProvider: { legend: {}, full: true } } }];
      if (cmd === 'lsp_send_request') return { data: RELATIVE_TOKENS, resultId: 'r1' };
      return null;
    });
    await client.startServer('ts', 'C:/proj');

    const res = await client.getSemanticTokens('ts', 'file:///C:/proj/a.ts', '7');
    expect(res?.resultId).toBe('r1');
    expect([...(res?.data ?? [])]).toEqual(RELATIVE_TOKENS);
    expect(client.supportsSemanticTokens('ts')).toBe(true);
  });

  it('sends the active workspace root with the start request', async () => {
    const client = new LspClient();
    const calls: unknown[][] = [];
    mockInvoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      calls.push([cmd, args]);
      if (cmd === 'lsp_list') return [];
      return 'typescript-1';
    });
    await client.startServer('ts', 'C:/proj');
    const start = calls.find(([cmd]) => cmd === 'lsp_start');
    expect(start?.[1]).toMatchObject({ rootUri: 'C:/proj' });
    expect(client.getWorkspaceRoot()).toBe('C:/proj');
  });

  it('falls back cleanly when the server has no semantic tokens', async () => {
    const client = new LspClient();
    let semanticRequests = 0;
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'lsp_start') return 'python-1';
      if (cmd === 'lsp_list') return [{ server_id: 'python-1', capabilities: {} }];
      if (cmd === 'lsp_send_request') {
        semanticRequests += 1;
        throw new Error('Method not found');
      }
      return null;
    });
    await client.startServer('py', 'C:/proj');
    expect(client.supportsSemanticTokens('py')).toBe(false);

    expect(await client.getSemanticTokens('py', 'file:///C:/proj/a.py', '1')).toBeNull();
    // Asked once: a server that cannot answer must not cost a round trip per
    // keystroke, and the editor simply keeps its tokenizer colours.
    expect(await client.getSemanticTokens('py', 'file:///C:/proj/a.py', '2')).toBeNull();
    expect(semanticRequests).toBe(1);
  });

  it('rejects a reply that is not a token array instead of colouring garbage', async () => {
    const client = new LspClient();
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'lsp_start') return 'rs-1';
      if (cmd === 'lsp_list') return [];
      if (cmd === 'lsp_send_request') return { data: 'not-an-array' };
      return null;
    });
    await client.startServer('rs', 'C:/proj');
    expect(await client.getSemanticTokens('rs', 'file:///C:/proj/a.rs', '1')).toBeNull();
  });

  it('retries after a transient failure instead of giving up on the server', async () => {
    const client = new LspClient();
    let calls = 0;
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'lsp_start') return 'go-1';
      if (cmd === 'lsp_list') return [];
      if (cmd === 'lsp_send_request') {
        calls += 1;
        if (calls === 1) throw new Error('LSP request timed out');
        return { data: [0, 0, 2, 12, 0] };
      }
      return null;
    });
    await client.startServer('go', 'C:/proj');
    // A 30 s timeout while gopls is still indexing is not a missing feature.
    expect(await client.getSemanticTokens('go', 'file:///C:/proj/a.go', '1')).toBeNull();
    expect((await client.getSemanticTokens('go', 'file:///C:/proj/a.go', '2'))?.data.length).toBe(5);
  });

  it('returns null for an extension with no running server', async () => {
    const client = new LspClient();
    expect(await client.getSemanticTokens('zig', 'file:///a.zig', '1')).toBeNull();
  });

  it('falls back to the model version when the server sends no resultId', async () => {
    const client = new LspClient();
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'lsp_start') return 'go-1';
      if (cmd === 'lsp_list') return [];
      if (cmd === 'lsp_send_request') return { data: [0, 0, 2, 12, 0] };
      return null;
    });
    await client.startServer('go', 'C:/proj');
    const res = await client.getSemanticTokens('go', 'file:///C:/proj/a.go', '42');
    expect(res?.resultId).toBe('42');
  });
});
