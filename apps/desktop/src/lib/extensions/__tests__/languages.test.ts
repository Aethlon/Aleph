/**
 * Extension-contributed languages reaching monaco.
 *
 * The claim under test is the one `docs/EXTENSIONS.md` makes: a manifest that
 * declares `contributes.languages` does something. That is only true if the id is
 * registered *and* HARU routes the file extension to it — HARU resolves language
 * ids by hand through `extToLangId`, so a registered id nothing routes to is an
 * id no file ever opens as.
 *
 * monaco is a double whose language registry is real state rather than a
 * permanent empty array, because three of these tests are about the registry's
 * contents. The built-in registrations are deliberately NOT mocked away: the
 * built-in-protection test needs `zig` to actually be registered by
 * `extraLanguages.ts` before an extension claims it.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const h = vi.hoisted(() => ({
  languages: [] as Array<{ id: string; extensions?: string[]; aliases?: string[] }>,
  registerCalls: [] as string[],
  error: vi.spyOn(console, 'error').mockImplementation(() => {}),
}));

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));

vi.mock('../../editor/workers/editor.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../../editor/workers/ts.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../../editor/workers/json.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../../editor/workers/css.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../../editor/workers/html.worker?worker&url', () => ({ default: 'w' }));
vi.mock('@monaco-editor/react', () => ({ loader: { config: vi.fn() }, default: vi.fn() }));

vi.mock('../../lsp/lspClient', () => ({
  getLspClient: () => ({
    startServer: async () => null,
    getWorkspaceRoot: () => 'C:/proj',
    sendSafeRequest: async () => null,
  }),
  LSP_SEMANTIC_TOKEN_TYPES: [],
  SEMANTIC_TOKEN_LEGEND: { tokenTypes: [], tokenModifiers: [] },
  SEMANTIC_TOKEN_THEME_VARS: {},
  semanticTokenSaturate: () => 0,
}));

vi.mock('monaco-editor', () => {
  const disposable = () => ({ dispose: () => {} });
  return {
    Emitter: class {
      event = () => ({ dispose: () => {} });
      fire = () => {};
    },
    Uri: { parse: (s: string) => ({ toString: () => s, path: s, scheme: 'file' }) },
    MarkerSeverity: { Error: 8, Warning: 4, Info: 2, Hint: 1 },
    editor: {
      defineTheme: vi.fn(),
      setTheme: vi.fn(),
      getModel: () => null,
      getModels: () => [],
      setModelMarkers: vi.fn(),
      onDidCreateModel: () => disposable(),
    },
    languages: {
      getLanguages: () => h.languages,
      register: (language: { id: string }) => {
        h.registerCalls.push(language.id);
        h.languages.push(language);
        return disposable();
      },
      setMonarchTokensProvider: () => disposable(),
      setLanguageConfiguration: () => disposable(),
      CompletionItemKind: { Snippet: 15, Text: 1 },
      CompletionItemInsertTextRule: { None: 0, InsertAsSnippet: 4 },
    },
  };
});

import { syncExtensionLanguages } from '../languages';
import { languageIdFor, registeredExtensionLanguages } from '../../editor/monacoSetup';
import type { MergedExtensions } from '../api';

/** A merged listing with only languages in it. */
function merged(languages: MergedExtensions['languages']): MergedExtensions {
  return { languages, lsp_servers: [], commands: [], snippets: [], keybindings: [] };
}

function contribution(id: string, extensions: string[], extensionId = 'acme.things') {
  return { extension_id: extensionId, value: { id, extensions, aliases: [] } };
}

/** How many times monaco was asked to register `id` since the last reset. */
function registrationsOf(id: string): number {
  return h.registerCalls.filter((call) => call === id).length;
}

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(merged([]));
  // The module-scope built-in registrations happen once, before any test runs;
  // the calls are cleared so a count below is about this sync and not those.
  h.registerCalls.length = 0;
  h.error.mockClear();
});

describe('syncExtensionLanguages', () => {
  it('registers a declared language and routes its file extension to it', async () => {
    invokeMock.mockResolvedValue(merged([contribution('acme-lang', ['.acme'])]));

    const result = await syncExtensionLanguages();
    expect(result).toEqual({ registered: 1, conflicts: [], withdrawn: [], error: null });
    expect(h.languages.some((l) => l.id === 'acme-lang')).toBe(true);
    // The half that is easy to forget: registered is not the same as reachable.
    expect(languageIdFor('src/main.acme')).toBe('acme-lang');
    expect(registeredExtensionLanguages()).toContain('acme-lang');
  });

  /// The backend drops a disabled extension's contributions before they are
  /// merged, so "not contributed" and "not registered" are the same outcome.
  it('registers nothing when the extension is disabled', async () => {
    invokeMock.mockResolvedValue(merged([]));

    const result = await syncExtensionLanguages();
    expect(result.registered).toBe(0);
    expect(registeredExtensionLanguages()).not.toContain('acme-lang');
    expect(h.registerCalls).not.toContain('acme-lang');
  });

  /// React effects, the palette's per-open refresh and hot reload all call this
  /// more than once, and monaco throws on a duplicate language id — so the
  /// idempotence is a crash guard, not a nicety.
  it('does not register the same language twice across syncs', async () => {
    invokeMock.mockResolvedValue(merged([contribution('acme-idem', ['.idem'])]));

    await syncExtensionLanguages();
    await syncExtensionLanguages();
    await syncExtensionLanguages();

    expect(registrationsOf('acme-idem')).toBe(1);
    expect(h.languages.filter((l) => l.id === 'acme-idem')).toHaveLength(1);
  });

  /// Decision 6: extensions add, they do not subtract. monaco's own bundle and
  /// `extraLanguages.ts` own these ids, and a manifest shipping the design doc's
  /// example (`rust`, `zig`, `toml`) must not be able to replace the grammar
  /// with an empty wordlist — silently, because nothing else would say so.
  it('never replaces a built-in language, and reports the collision', async () => {
    const builtin = h.languages.find((l) => l.id === 'zig');
    expect(builtin?.extensions).toEqual(['.zig']);
    invokeMock.mockResolvedValue(merged([contribution('zig', ['.zigx'])]));

    const result = await syncExtensionLanguages();

    expect(result.registered).toBe(0);
    expect(result.conflicts).toEqual([{ id: 'zig', extension_id: 'acme.things' }]);
    expect(registrationsOf('zig')).toBe(0);
    // Untouched: same id, same extensions as before the sync.
    expect(h.languages.find((l) => l.id === 'zig')?.extensions).toEqual(['.zig']);
    // And the collision is not silent.
    expect(h.error).toHaveBeenCalled();
    expect(String(h.error.mock.calls[0][0])).toContain('already a Aleph language');
  });

  /// The built-in table answers first, so an extension cannot take over a file
  /// extension HARU already routes even when its own id is new.
  it('leaves a file extension HARU already routes alone', async () => {
    invokeMock.mockResolvedValue(merged([contribution('acme-toml', ['.toml'])]));

    await syncExtensionLanguages();

    // The language itself is added — that is the additive half.
    expect(registrationsOf('acme-toml')).toBe(1);
    // But `.toml` keeps routing to HARU's own toml.
    expect(languageIdFor('Cargo.toml')).toBe('toml');
  });

  /// Disabling an extension has to take effect without a window reload. monaco
  /// cannot unregister a language, so what is withdrawn is HARU's routing of the
  /// extension's file extensions — which is the half that decides anything.
  it('stops routing a withdrawn language and says which id it dropped', async () => {
    invokeMock.mockResolvedValue(merged([contribution('acme-gone', ['.gone'])]));
    await syncExtensionLanguages();
    expect(languageIdFor('main.gone')).toBe('acme-gone');

    invokeMock.mockResolvedValue(merged([]));
    const result = await syncExtensionLanguages();

    expect(result.withdrawn).toEqual(['acme-gone']);
    expect(languageIdFor('main.gone')).toBe('plaintext');
    expect(registeredExtensionLanguages()).not.toContain('acme-gone');
  });

  it('reports a failed read instead of taking the refresh down with it', async () => {
    invokeMock.mockRejectedValue(new Error('extensions_contributions exploded'));

    const result = await syncExtensionLanguages();
    expect(result).toEqual({ registered: 0, conflicts: [], withdrawn: [], error: 'extensions_contributions exploded' });
  });

  it('never rejects, whatever the rejection is', async () => {
    invokeMock.mockRejectedValue('not even an Error');
    await expect(syncExtensionLanguages()).resolves.toMatchObject({ registered: 0 });
  });

  /// A language with no id cannot be registered and can never be matched again,
  /// so counting it as wanted would keep a stale language alive for the session.
  it('skips a contribution with no id rather than registering it', async () => {
    invokeMock.mockResolvedValue(merged([contribution('   ', ['.nope'])]));

    const result = await syncExtensionLanguages();
    expect(result.registered).toBe(0);
    expect(languageIdFor('main.nope')).toBe('plaintext');
  });
});
