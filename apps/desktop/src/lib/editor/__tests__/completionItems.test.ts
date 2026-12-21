/**
 * The completion *provider* — what happens to a completion item between the
 * server's JSON and monaco's suggest widget.
 *
 * Three things were being thrown away, and all three corrupt the file rather
 * than merely looking wrong:
 *
 *   * the server's own `textEdit.range`. A range computed by monaco from
 *     `getWordUntilPosition` is a guess; for a snippet the server sent, the
 *     `${1:name}` placeholders then land at the wrong offsets.
 *   * `additionalTextEdits`. That is how an auto-import suggestion arrives — the
 *     item inserts the symbol and an additional edit adds the `import` line.
 *     Dropping it inserts a symbol the file cannot compile.
 *   * `sortText` / `filterText` / `preselect`, i.e. the server's ranking.
 *
 * The harness mirrors `codeLensProvider.test.ts`: monaco is a double that
 * captures registered providers, so the real `registerLspProviders` runs.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const h = vi.hoisted(() => ({
  registered: new Map<string, Map<string, unknown>>(),
  completions: [] as unknown[],
  getCompletionsTyped: vi.fn(),
  resolveCompletionItem: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue(null) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));

vi.mock('../workers/editor.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../workers/ts.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../workers/json.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../workers/css.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../workers/html.worker?worker&url', () => ({ default: 'w' }));
vi.mock('@monaco-editor/react', () => ({ loader: { config: vi.fn() }, default: vi.fn() }));
vi.mock('../languages/toml', () => ({ registerTomlLanguage: vi.fn() }));
vi.mock('../languages/extraLanguages', () => ({ registerExtraLanguages: vi.fn() }));

vi.mock('../../lsp/lspClient', () => ({
  getLspClient: () => ({
    startServer: async () => 'ts-1',
    getWorkspaceRoot: () => 'C:/proj',
    sendSafeRequest: async () => null,
    getSemanticTokens: async () => null,
    getFoldingRanges: async () => null,
    getCompletionsTyped: h.getCompletionsTyped,
    resolveCompletionItem: h.resolveCompletionItem,
    completionResolveSupport: () => true,
    getHover: async () => null,
    getDefinition: async () => null,
    getReferences: async () => null,
    getDeclaration: async () => null,
    getTypeDefinition: async () => null,
    getImplementation: async () => null,
    getDocumentHighlight: async () => null,
    getDocumentSymbolsTyped: async () => [],
    getSignatureHelpTyped: async () => null,
    getCodeActions: async () => [],
    rename: async () => null,
    formatDocument: async () => [],
  }),
  LSP_SEMANTIC_TOKEN_TYPES: ['function', 'variable'],
  SEMANTIC_TOKEN_LEGEND: { tokenTypes: ['function', 'variable'], tokenModifiers: [] },
  SEMANTIC_TOKEN_THEME_VARS: { function: ['--sem-function'], variable: ['--sem-variable'] },
  semanticTokenSaturate: () => 0.7,
}));

vi.mock('monaco-editor', () => {
  class Emitter<T> {
    private listeners: ((e: T) => void)[] = [];
    event = (listener: (e: T) => void) => {
      this.listeners.push(listener);
      return { dispose: () => {} };
    };
    fire = (e: T) => this.listeners.forEach((l) => l(e));
  }
  const registrar = (key: string) => (id: string, provider: unknown) => {
    const byLang = h.registered.get(key) ?? new Map<string, unknown>();
    byLang.set(id, provider);
    h.registered.set(key, byLang);
    return { dispose: () => {} };
  };
  const disposable = () => ({ dispose: () => {} });
  return {
    Emitter,
    Uri: { parse: (s: string) => ({ toString: () => s, path: s.replace(/^file:\/\//, ''), scheme: 'file' }) },
    MarkerSeverity: { Error: 8, Warning: 4, Info: 2, Hint: 1 },
    KeyMod: { CtrlCmd: 0, Shift: 0, Alt: 0 },
    KeyCode: { KeyS: 0, KeyD: 0, KeyL: 0, KeyI: 0, Equal: 0, Minus: 0, Digit0: 0, NumpadAdd: 0, NumpadSubtract: 0 },
    editor: {
      defineTheme: vi.fn(),
      setTheme: vi.fn(),
      getModel: vi.fn(() => null),
      getModels: () => [],
      setModelMarkers: vi.fn(),
      onDidCreateModel: () => disposable(),
      onWillDisposeModel: () => disposable(),
    },
    languages: {
      getLanguages: () => [],
      CompletionItemKind: {
        Text: 1, Method: 2, Function: 3, Constructor: 4, Field: 5, Variable: 6, Class: 7,
        Interface: 8, Module: 9, Property: 10, Unit: 11, Value: 12, Enum: 13, Keyword: 14,
        Snippet: 15, File: 16, Reference: 17, Constant: 21, Struct: 22,
      },
      CompletionItemInsertTextRule: { None: 0, InsertAsSnippet: 4 },
      SymbolKind: { Module: 1, Namespace: 2, Class: 4, Method: 5, Variable: 13 },
      DocumentHighlightKind: { Text: 0, Read: 1, Write: 2 },
      FoldingRangeKind: { Comment: 1, Imports: 2, Region: 3 },
      InlayHintKind: { Type: 1, Parameter: 2 },
      registerCompletionItemProvider: registrar('completion'),
      registerHoverProvider: registrar('hover'),
      registerDefinitionProvider: registrar('definition'),
      registerReferenceProvider: registrar('reference'),
      registerDeclarationProvider: registrar('declaration'),
      registerTypeDefinitionProvider: registrar('typeDefinition'),
      registerImplementationProvider: registrar('implementation'),
      registerDocumentHighlightProvider: registrar('documentHighlight'),
      registerFoldingRangeProvider: registrar('folding'),
      registerDocumentSemanticTokensProvider: registrar('semanticTokens'),
      registerDocumentSymbolProvider: registrar('documentSymbol'),
      registerSignatureHelpProvider: registrar('signatureHelp'),
      registerInlayHintsProvider: registrar('inlayHints'),
      registerCodeActionProvider: registrar('codeAction'),
      registerRenameProvider: registrar('rename'),
      registerDocumentFormattingEditProvider: registrar('formatting'),
      registerCodeLensProvider: registrar('codeLens'),
    },
  };
});

import type * as Monaco from 'monaco-editor';
import { registerLspProviders, resetProviderRegistry } from '../monacoSetup';

type CompletionProvider = Monaco.languages.CompletionItemProvider;
type TextModel = Monaco.editor.ITextModel;

// The enum values the provider hands back, read off the double above so the test
// does not depend on monaco's numeric enum values.
const MonacoKind = { None: 0, InsertAsSnippet: 4 };

const POSITION = { lineNumber: 3, column: 12 } as Monaco.Position;

/** A file whose line 3 holds `const val = rea`, caret after `rea`. */
function model(): TextModel {
  const line = 'const val = rea';
  return {
    uri: { scheme: 'file', path: '/C:/proj/src/a.ts', toString: () => 'file:///C:/proj/src/a.ts' },
    getLanguageId: () => 'typescript',
    getVersionId: () => 1,
    getLineCount: () => 1,
    getLineContent: () => line,
    getLineMaxColumn: () => line.length + 1,
    isDisposed: () => false,
    // monaco measured `rea` at columns 13..16.
    getWordUntilPosition: () => ({ word: 'rea', startColumn: 13, endColumn: 16 }),
    onDidChangeContent: () => ({ dispose: () => {} }),
    onWillDispose: () => ({ dispose: () => {} }),
  } as unknown as TextModel;
}

function provider(): CompletionProvider {
  const p = h.registered.get('completion')?.get('typescript');
  if (!p) throw new Error('completion provider was not registered');
  return p as CompletionProvider;
}

async function suggest(...items: unknown[]): Promise<Monaco.languages.CompletionItem[]> {
  h.completions = items;
  const list = await provider().provideCompletionItems(model(), POSITION, {} as never, {} as never);
  return (list as Monaco.languages.CompletionList).suggestions;
}

beforeEach(() => {
  h.registered.clear();
  h.completions = [];
  h.getCompletionsTyped.mockReset();
  h.getCompletionsTyped.mockImplementation(async () => h.completions);
  h.resolveCompletionItem.mockReset();
  resetProviderRegistry();
  registerLspProviders('typescript', 'ts');
});

describe('the server’s own completion data', () => {
  it('honours a server-supplied textEdit range over monaco’s measured word', async () => {
    // The server knows the item replaces `val.re` on line 2 — a range monaco's
    // `getWordUntilPosition` can never produce, because it only sees the caret.
    const [item] = await suggest({
      label: 'readFile',
      kind: 3,
      textEdit: {
        newText: 'readFileSync',
        range: { start: { line: 1, character: 12 }, end: { line: 1, character: 20 } },
      },
    });
    expect(item.range).toEqual({
      startLineNumber: 2,
      startColumn: 13,
      endLineNumber: 2,
      endColumn: 21,
    });
    // `textEdit.newText` is the insert text, ahead of a bare `insert_text`.
    expect(item.insertText).toBe('readFileSync');
  });

  it('falls back to the measured word when the server sends no range', async () => {
    const [item] = await suggest({ label: 'ready', kind: 6 });
    expect(item.range).toEqual({
      startLineNumber: 3,
      endLineNumber: 3,
      startColumn: 13,
      endColumn: 16,
    });
    expect(item.insertText).toBe('ready');
  });

  it('keeps a snippet item a snippet, at the server’s offsets', async () => {
    // `${1:...}` is only expanded when the item is flagged, and only lands on
    // the right text when the range came with it. Both halves are the server's.
    const [item] = await suggest({
      label: 'for',
      kind: 15,
      textEdit: {
        newText: 'for (const ${1:item} of ${2:list}) {\n\t$0\n}',
        range: { start: { line: 1, character: 0 }, end: { line: 1, character: 4 } },
      },
    });
    expect(item.insertTextRules).toBe(MonacoKind.InsertAsSnippet);
    expect(item.range).toEqual({
      startLineNumber: 2,
      startColumn: 1,
      endLineNumber: 2,
      endColumn: 5,
    });
  });

  it('carries additionalTextEdits, which is how an auto-import arrives', async () => {
    // Without the import edit the suggestion inserts a symbol the file cannot
    // compile — the failure mode, not a cosmetic one.
    const [item] = await suggest({
      label: 'useHaruStore',
      kind: 3,
      sortText: '0001',
      filterText: 'haruStore',
      preselect: true,
      textEdit: { newText: 'useHaruStore', range: { start: { line: 1, character: 12 }, end: { line: 1, character: 15 } } },
      additionalTextEdits: [
        {
          range: { start: { line: 0, character: 0 }, end: { line: 0, character: 0 } },
          newText: "import { useHaruStore } from '../../store/haruStore';\n",
        },
      ],
    });
    expect(item.additionalTextEdits).toEqual([
      {
        range: { startLineNumber: 1, startColumn: 1, endLineNumber: 1, endColumn: 1 },
        text: "import { useHaruStore } from '../../store/haruStore';\n",
      },
    ]);
    // The server's ranking survives too.
    expect(item.sortText).toBe('0001');
    expect(item.filterText).toBe('haruStore');
    expect(item.preselect).toBe(true);
  });

  it('leaves the optional fields unset rather than inventing empty ones', async () => {
    // `preselect: false` and `filterText: ''` are what a server sends when it has
    // no opinion; monaco treats an empty filterText as "match nothing".
    const [item] = await suggest({ label: 'read', kind: 3, preselect: false, filterText: '', sortText: '' });
    expect('preselect' in item).toBe(false);
    expect('filterText' in item).toBe(false);
    expect('sortText' in item).toBe(false);
    expect(item.additionalTextEdits).toBeUndefined();
  });

  it('reads the snake_case spellings the backend proxy may emit', async () => {
    // `field()` is used throughout this file because the proxy can serialise
    // either way; completion is no exception.
    const [item] = await suggest({
      label: 'ready',
      kind: 6,
      sort_text: '0002',
      text_edit: { new_text: 'ready', range: { start: { line: 0, character: 4 }, end: { line: 0, character: 7 } } },
      additional_text_edits: [
        { range: { start: { line: 0, character: 0 }, end: { line: 0, character: 0 } }, new_text: '// x\n' },
      ],
    });
    expect(item.insertText).toBe('ready');
    expect(item.range).toEqual({ startLineNumber: 1, startColumn: 5, endLineNumber: 1, endColumn: 8 });
    expect(item.sortText).toBe('0002');
    expect(item.additionalTextEdits).toEqual([
      { range: { startLineNumber: 1, startColumn: 1, endLineNumber: 1, endColumn: 1 }, text: '// x\n' },
    ]);
  });

  it('ignores a malformed range or edit rather than inserting somewhere random', async () => {
    const [item] = await suggest({
      label: 'ready',
      kind: 6,
      textEdit: { newText: 'ready', range: { start: { line: 'two', character: 0 }, end: { line: 0, character: 3 } } },
      additionalTextEdits: [{ range: { start: { line: -1, character: 0 }, end: { line: 0, character: 0 } }, newText: 'x' }],
    });
    // Falls back to the measured word, and drops the bad additional edit.
    expect(item.range).toEqual({ startLineNumber: 3, endLineNumber: 3, startColumn: 13, endColumn: 16 });
    expect(item.additionalTextEdits).toBeUndefined();
  });

  it('drops an item with no label instead of rendering a blank row', async () => {
    const items = await suggest({ label: '', kind: 3 }, { label: 'read', kind: 3 });
    expect(items.map((i) => i.label)).toEqual(['read']);
  });

  it('passes the raw LSP item back to completionItem/resolve', async () => {
    const raw = { label: 'readFile', kind: 3, data: { entry: 7 } };
    h.resolveCompletionItem.mockResolvedValueOnce({ label: 'readFile' });
    const [item] = await suggest(raw);
    const resolve = provider().resolveCompletionItem;
    if (!resolve) throw new Error('resolveCompletionItem was not registered');
    await resolve(item, {} as never);
    expect(h.resolveCompletionItem).toHaveBeenCalledWith('ts', raw);
  });

  it('merges documentation, detail and deferred edits from completionItem/resolve', async () => {
    h.resolveCompletionItem.mockResolvedValueOnce({
      label: 'readFile',
      detail: 'fs.readFile(path: string): Promise<Buffer>',
      documentation: { kind: 'markdown', value: 'Reads the file at `path`.' },
      additionalTextEdits: [
        {
          range: { start: { line: 0, character: 0 }, end: { line: 0, character: 0 } },
          newText: "import { readFile } from 'node:fs/promises';\n",
        },
      ],
    });
    const [item] = await suggest({ label: 'readFile', kind: 3, data: { entry: 7 } });
    const resolve = provider().resolveCompletionItem;
    if (!resolve) throw new Error('resolveCompletionItem was not registered');
    const resolved = await resolve(item, {} as never);
    if (!resolved || Array.isArray(resolved)) throw new Error('expected one completion item');
    expect(h.resolveCompletionItem).toHaveBeenCalledWith(
      'ts',
      expect.objectContaining({ label: 'readFile', data: { entry: 7 } }),
    );
    expect(resolved.detail).toBe('fs.readFile(path: string): Promise<Buffer>');
    expect(resolved.documentation).toEqual({ value: 'Reads the file at `path`.' });
    expect(resolved.additionalTextEdits).toEqual([
      {
        range: { startLineNumber: 1, startColumn: 1, endLineNumber: 1, endColumn: 1 },
        text: "import { readFile } from 'node:fs/promises';\n",
      },
    ]);
  });

  it('uses a resolved text edit and snippet rule', async () => {
    h.resolveCompletionItem.mockResolvedValueOnce({
      label: 'for',
      textEdit: {
        newText: 'for (const ${1:item} of ${2:list}) {\n\t$0\n}',
        range: { start: { line: 1, character: 0 }, end: { line: 1, character: 4 } },
      },
    });
    const [item] = await suggest({ label: 'for', kind: 15, data: { entry: 8 } });
    const resolve = provider().resolveCompletionItem;
    if (!resolve) throw new Error('resolveCompletionItem was not registered');
    const resolved = await resolve(item, {} as never);
    if (!resolved || Array.isArray(resolved)) throw new Error('expected one completion item');
    expect(resolved.insertText).toContain('${1:item}');
    expect(resolved.insertTextRules).toBe(MonacoKind.InsertAsSnippet);
    expect(resolved.range).toEqual({
      startLineNumber: 2,
      startColumn: 1,
      endLineNumber: 2,
      endColumn: 5,
    });
  });

  it('leaves the item alone when the server has no resolve or no data', async () => {
    h.resolveCompletionItem.mockResolvedValue(null);
    const [item] = await suggest({ label: 'read', kind: 3, data: { entry: 9 } });
    const resolve = provider().resolveCompletionItem;
    if (!resolve) throw new Error('resolveCompletionItem was not registered');
    const resolved = await resolve(item, {} as never);
    expect(resolved).toBe(item);
    // An item without `data` must not ask at all.
    const [plain] = await suggest({ label: 'plain', kind: 3 });
    h.resolveCompletionItem.mockClear();
    await resolve(plain, {} as never);
    expect(h.resolveCompletionItem).not.toHaveBeenCalled();
  });
});