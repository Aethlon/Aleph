/**
 * The code lens *provider* — registration through `registerOptional`, the
 * per-language guard, and the property that matters most: an uncached version
 * answers immediately with no lenses and resolves in the background, so an index
 * that is missing, slow or dead can never stand between the user and a keystroke.
 *
 * Everything below the provider is the real code (`codeLens.ts` and its `invoke`
 * are not mocked), so this also covers the fetch contract end to end.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const h = vi.hoisted(() => ({
  invoke: vi.fn(),
  registered: new Map<string, Map<string, unknown>>(),
  getWorkspaceRoot: vi.fn(() => 'C:/proj'),
  startServer: vi.fn(async () => 'ts-1'),
  models: [] as unknown[],
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: (...a: unknown[]) => h.invoke(...a) }));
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
    startServer: h.startServer,
    getWorkspaceRoot: h.getWorkspaceRoot,
    sendSafeRequest: async () => null,
    getSemanticTokens: async () => null,
    getFoldingRanges: async () => null,
    getCompletionsTyped: async () => [],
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
      getModels: () => h.models,
      setModelMarkers: vi.fn(),
      onDidCreateModel: () => disposable(),
      onWillDisposeModel: () => disposable(),
    },
    languages: {
      getLanguages: () => [],
      CompletionItemKind: { Text: 0, Method: 1, Function: 2, Constructor: 3, Field: 4, Variable: 5 },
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
import * as monacoApi from 'monaco-editor';
import { registerLspProviders, resetProviderRegistry, pathToUri } from '../monacoSetup';
import { uriToFsPath } from '../../lsp/workspaceEdit';

type CodeLensProvider = Monaco.languages.CodeLensProvider;
type TextModel = Monaco.editor.ITextModel;

const SYMBOLS = [
  { name: 'readConfig', kind: 'function', line: 2, column: 10, dependents: 3, dependentFiles: 2, importers: 2, testFiles: 1, inCycle: false },
  { name: 'hidden', kind: 'function', line: 4, column: 3, dependents: 0, dependentFiles: 0, importers: 0, testFiles: 0, inCycle: false },
];

function fakeModel(text: string, path = '/C:/proj/src/a.ts'): TextModel {
  const lines = text.split('\n');
  let version = 1;
  const listeners: (() => void)[] = [];
  return {
    uri: { scheme: 'file', path, toString: () => `file://${path}` },
    getLanguageId: () => 'typescript',
    getVersionId: () => version,
    getLineCount: () => lines.length,
    getLineContent: (n: number) => lines[n - 1] ?? '',
    getLineMaxColumn: (n: number) => (lines[n - 1] ?? '').length + 1,
    isDisposed: () => false,
    onDidChangeContent: (fn: () => void) => {
      listeners.push(fn);
      return { dispose: () => {} };
    },
    onWillDispose: () => ({ dispose: () => {} }),
    bump: () => {
      version += 1;
      listeners.forEach((fn) => fn());
    },
  } as unknown as TextModel;
}

function provider(): CodeLensProvider {
  const p = h.registered.get('codeLens')?.get('typescript');
  if (!p) throw new Error('code lens provider was not registered');
  return p as CodeLensProvider;
}

const text = ['// header', 'function readConfig() {}', '', 'function hidden() {}', ''].join('\n');

beforeEach(() => {
  h.invoke.mockReset();
  h.registered.clear();
  h.models.length = 0;
  resetProviderRegistry();
  h.invoke.mockImplementation(async (cmd: string) => {
    if (cmd === 'get_code_lens_metrics') return SYMBOLS;
    return null;
  });
});

describe('code lens provider registration', () => {
  it('registers through the optional registrar with the other providers', () => {
    registerLspProviders('typescript', 'ts');
    const byLang = h.registered.get('codeLens');
    expect(byLang?.has('typescript')).toBe(true);
    // Registered alongside, not instead of, the rest.
    for (const key of ['completion', 'hover', 'definition', 'folding', 'semanticTokens', 'codeAction']) {
      expect(h.registered.get(key)?.has('typescript'), key).toBe(true);
    }
  });

  it('honours the per-language guard', () => {
    registerLspProviders('typescript', 'ts');
    const first = provider();
    registerLspProviders('typescript', 'ts');
    expect(provider()).toBe(first);
  });

  it('costs one feature, not the language, in a build without the registrar', () => {
    // A trimmed monaco build (or an older one) has no registerCodeLensProvider.
    // That must drop the lens and nothing else - every other provider still
    // registers, and registering must not throw.
    const languages = (monacoApi.languages as unknown as Record<string, unknown>);
    const saved = languages.registerCodeLensProvider;
    delete languages.registerCodeLensProvider;
    try {
      expect(() => registerLspProviders('typescript', 'ts')).not.toThrow();
      expect(h.registered.get('codeLens')).toBeUndefined();
      for (const key of ['completion', 'hover', 'definition', 'folding', 'semanticTokens', 'codeAction']) {
        expect(h.registered.get(key)?.has('typescript'), key).toBe(true);
      }
    } finally {
      languages.registerCodeLensProvider = saved;
    }
  });
});

describe('code lens provider behaviour', () => {
  beforeEach(() => {
    registerLspProviders('typescript', 'ts');
  });

  it('answers an uncached version immediately, before the index does', async () => {
    // The strongest form of "never block typing": the backend never answers, and
    // the provider still returns.
    let release: (value: unknown) => void = () => {};
    const gate = new Promise((resolve) => {
      release = resolve;
    });
    h.invoke.mockImplementation(async (cmd: string) => {
      if (cmd !== 'get_code_lens_metrics') return null;
      await gate;
      return SYMBOLS;
    });
    const model = fakeModel(text);
    const list = await provider().provideCodeLenses(model, {} as never);
    expect(list?.lenses).toEqual([]);
    // The fetch is in flight behind the answer.
    expect(h.invoke).toHaveBeenCalled();
    release(SYMBOLS);
  });

  it('serves the lens from cache on the next request for the same version', async () => {
    const model = fakeModel(text);
    const p = provider();
    await p.provideCodeLenses(model, {} as never);
    // Let the background fetch land, then ask again.
    await new Promise((r) => setTimeout(r, 0));
    const second = await p.provideCodeLenses(model, {} as never);
    expect(second?.lenses).toHaveLength(1);
    const lens = second?.lenses[0];
    expect(lens?.range.startLineNumber).toBe(2);
    // `id: ''` is what makes monaco render text rather than a dead button.
    expect(lens?.command?.id).toBe('');
    expect(lens?.command?.title).toBe('3 refs · 1 test file');
    expect(lens?.command?.tooltip).toContain('indexed');
  });

  it('asks the backend once per version, not once per keystroke', async () => {
    const model = fakeModel(text);
    const p = provider();
    await p.provideCodeLenses(model, {} as never);
    await p.provideCodeLenses(model, {} as never);
    await new Promise((r) => setTimeout(r, 0));
    const calls = h.invoke.mock.calls.filter(([cmd]) => cmd === 'get_code_lens_metrics');
    expect(calls).toHaveLength(1);
  });

  it('ignores a non-file model entirely', async () => {
    const model = { ...fakeModel(text), uri: { scheme: 'output', path: '/x', toString: () => 'output:/x' } };
    const list = await provider().provideCodeLenses(model as TextModel, {} as never);
    expect(list?.lenses).toEqual([]);
    expect(h.invoke).not.toHaveBeenCalled();
  });

  it('degrades to nothing when there is no project root', async () => {
    h.getWorkspaceRoot.mockReturnValueOnce('');
    const p = provider();
    const model = fakeModel(text);
    await p.provideCodeLenses(model, {} as never);
    await new Promise((r) => setTimeout(r, 0));
    expect(h.invoke).not.toHaveBeenCalled();
    expect((await p.provideCodeLenses(model, {} as never))?.lenses).toEqual([]);
  });

  it('degrades to nothing when the index answers with an error', async () => {
    h.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'get_code_lens_metrics') throw new Error('outside the project sandbox');
      return null;
    });
    const p = provider();
    const model = fakeModel(text);
    await p.provideCodeLenses(model, {} as never);
    await new Promise((r) => setTimeout(r, 0));
    expect((await p.provideCodeLenses(model, {} as never))?.lenses).toEqual([]);
  });

  it('never throws out of the provider', async () => {
    h.invoke.mockImplementation(async () => {
      throw new Error('boom');
    });
    const p = provider();
    await expect(
      Promise.resolve(p.provideCodeLenses(fakeModel(text), {} as never)).then((l) => l?.lenses),
    ).resolves.toBeDefined();
  });

  it('looks the model up by the same uri the document was announced with', async () => {
    const p = provider();
    const model = fakeModel(text);
    await p.provideCodeLenses(model, {} as never);
    await new Promise((r) => setTimeout(r, 0));
    expect(h.invoke).toHaveBeenCalledWith('get_code_lens_metrics', {
      dir: 'C:/proj',
      // The drive-letter form the index is keyed on, not the URI form.
      filePath: uriToFsPath(pathToUri(model.uri.path)),
    });
    expect(h.invoke.mock.calls[0]?.[1]).toMatchObject({ filePath: 'C:/proj/src/a.ts' });
  });
});
