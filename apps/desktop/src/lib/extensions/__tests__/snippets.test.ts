/**
 * Snippet tables a manifest contributes, reaching the snippet registry.
 *
 * The seam being pinned is the one between the backend's merged contributions
 * and `lib/editor/snippets.ts`. Three things have to be true for the design
 * doc's `{"language": "rust", "path": "snippets/rust.json"}` to mean anything:
 *
 *   * the path resolves inside the extension's *folder*, which is not its id —
 *     the doc's own example ships `acme.rust-lang` in a folder called `my-lang`;
 *   * a disabled extension contributes nothing, which is why the listing is read
 *     as well as the contributions;
 *   * a second sync neither duplicates the rows nor re-registers the provider,
 *     because the palette-open refresh calls this again every time.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const h = vi.hoisted(() => ({
  providers: new Map<string, unknown>(),
  registerCalls: [] as string[],
  error: vi.spyOn(console, 'error').mockImplementation(() => {}),
}));

const { invokeMock, readFileMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  readFileMock: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('../../api/files', () => ({ readFile: readFileMock }));

vi.mock('monaco-editor', () => ({
  languages: {
    registerCompletionItemProvider: (id: string, provider: unknown) => {
      h.registerCalls.push(id);
      h.providers.set(id, provider);
      return { dispose: () => { h.providers.delete(id); } };
    },
    CompletionItemKind: { Snippet: 15, Text: 1 },
    CompletionItemInsertTextRule: { None: 0, InsertAsSnippet: 4 },
  },
}));

import { syncExtensionSnippets } from '../snippets';
import { snippetsForLanguage, snippetLanguages, clearSnippets } from '../../editor/snippets';
import type { ExtensionListing, MergedExtensions } from '../api';

const FOLDER = 'C:/Users/u/.haru/extensions/my-lang';

const TABLE = JSON.stringify({
  'For Loop': {
    prefix: 'for',
    body: ['for (${1:index} = 0; ${1:index} < ${2:length}; ${1:index}++) {', '\t$0', '}'],
    description: 'A for loop.',
  },
  'Main Function': { prefix: 'main', body: 'fn main() {\n\t$0\n}' },
});

function listing(enabled = true): ExtensionListing {
  return oneExtension('acme.rust-lang', 'my-lang', FOLDER, enabled);
}

function oneExtension(
  id: string,
  folder: string,
  path: string,
  enabled: boolean,
): ExtensionListing {
  return {
    root: 'C:/Users/u/.haru/extensions',
    installed: 1,
    broken: 0,
    state_error: null,
    extensions: [
      {
        folder,
        path,
        valid: true,
        error: null,
        enabled,
        manifest: {
          id,
          name: 'Rust language support',
          version: '1.0.0',
          activation_events: ['onLanguage:rust'],
          capabilities: ['snippets'],
          contributes: { languages: [], lsp_servers: [], commands: [], snippets: [], keybindings: [] },
        },
      },
    ],
  };
}

/** Both enabled extensions, each with its own folder. */
function twoExtensions(): ExtensionListing {
  const first = oneExtension('acme.rust-lang', 'my-lang', FOLDER, true);
  const second = oneExtension('acme.other', 'other-lang', 'C:/Users/u/.haru/extensions/other-lang', true);
  return { ...first, installed: 2, extensions: [...first.extensions, ...second.extensions] };
}

function merged(snippets: MergedExtensions['snippets']): MergedExtensions {
  return { languages: [], lsp_servers: [], commands: [], snippets, keybindings: [] };
}

const contribution = {
  extension_id: 'acme.rust-lang',
  value: { language: 'rust', path: 'snippets/rust.json' },
};

beforeEach(() => {
  invokeMock.mockReset();
  readFileMock.mockReset();
  invokeMock.mockImplementation(async (command: string) => {
    if (command === 'extensions_contributions') return merged([]);
    if (command === 'extensions_list') return listing();
    return null;
  });
  readFileMock.mockResolvedValue(TABLE);
  clearSnippets();
  h.providers.clear();
  h.registerCalls.length = 0;
  h.error.mockClear();
});

describe('syncExtensionSnippets', () => {
  it('feeds a manifest table into the snippet source for the declared language', async () => {
    invokeMock.mockImplementation(async (command: string) =>
      command === 'extensions_contributions' ? merged([contribution]) : listing(),
    );

    const result = await syncExtensionSnippets();

    expect(result).toEqual({ sources: 1, snippets: 2, errors: [], error: null });
    // Resolved against the folder, which is not the manifest id.
    expect(readFileMock).toHaveBeenCalledWith(`${FOLDER}/snippets/rust.json`);
    const snippets = snippetsForLanguage('rust');
    expect(snippets.map((s) => s.prefix)).toEqual(['for', 'main']);
    expect(snippets[0].body).toBe('for (${1:index} = 0; ${1:index} < ${2:length}; ${1:index}++) {\n\t$0\n}');
    // Every row is attributable to the extension that shipped it.
    expect(snippets.every((s) => s.source === 'acme.rust-lang')).toBe(true);
    expect(snippetLanguages()).toEqual(['rust']);
  });

  /// Enabled-only is the backend's job, but the folder path comes from the
  /// listing — so a disabled record has to be filtered here or its table would be
  /// read anyway.
  it('contributes nothing while the extension is disabled', async () => {
    invokeMock.mockImplementation(async (command: string) =>
      command === 'extensions_contributions'
        ? merged([contribution])
        : listing(false),
    );

    const result = await syncExtensionSnippets();

    expect(result.snippets).toBe(0);
    expect(readFileMock).not.toHaveBeenCalled();
    expect(snippetsForLanguage('rust')).toEqual([]);
  });

  it('does not duplicate rows or re-register the provider on a second sync', async () => {
    invokeMock.mockImplementation(async (command: string) =>
      command === 'extensions_contributions' ? merged([contribution]) : listing(),
    );

    await syncExtensionSnippets();
    await syncExtensionSnippets();
    await syncExtensionSnippets();

    expect(h.registerCalls).toEqual(['rust']);
    expect(snippetsForLanguage('rust')).toHaveLength(2);
  });

  /// Disabling mid-session has to take effect with no window reload. Snippets are
  /// the contribution monaco *can* withdraw — it cannot unregister a language.
  it('withdraws the snippets when the extension is disabled at runtime', async () => {
    invokeMock.mockImplementation(async (command: string) =>
      command === 'extensions_contributions' ? merged([contribution]) : listing(),
    );
    await syncExtensionSnippets();
    expect(snippetsForLanguage('rust')).toHaveLength(2);

    invokeMock.mockImplementation(async (command: string) =>
      command === 'extensions_contributions' ? merged([contribution]) : listing(false),
    );
    const result = await syncExtensionSnippets();

    expect(result.snippets).toBe(0);
    expect(snippetsForLanguage('rust')).toEqual([]);
    expect(snippetLanguages()).toEqual([]);
  });

  it('merges two extensions contributing the same language', async () => {
    invokeMock.mockImplementation(async (command: string) =>
      command === 'extensions_contributions'
        ? merged([
            contribution,
            { extension_id: 'acme.other', value: { language: 'rust', path: 'snippets/more.json' } },
          ])
        : twoExtensions(),
    );

    await syncExtensionSnippets();

    // One provider for the language, both extensions' rows in it.
    expect(h.registerCalls).toEqual(['rust']);
    expect(snippetsForLanguage('rust').map((s) => s.source)).toEqual([
      'acme.rust-lang',
      'acme.rust-lang',
      'acme.other',
      'acme.other',
    ]);
  });

  /// A snippet table is a file a stranger can edit. `path` is confined to the
  /// extension folder the same way an uninstall target is confined on the Rust
  /// side — no absolute path, no drive letter, no `..`.
  it('refuses a path that leaves the extension folder', async () => {
    invokeMock.mockImplementation(async (command: string) =>
      command === 'extensions_contributions'
        ? merged([{ extension_id: 'acme.rust-lang', value: { language: 'rust', path: '../../../secrets.json' } }])
        : listing(),
    );

    const result = await syncExtensionSnippets();

    expect(readFileMock).not.toHaveBeenCalled();
    expect(result.errors).toHaveLength(1);
    expect(result.errors[0]).toContain('leaves the extension folder');
  });

  it('reports an unreadable table without dropping the others', async () => {
    invokeMock.mockImplementation(async (command: string) =>
      command === 'extensions_contributions'
        ? merged([
            { extension_id: 'acme.rust-lang', value: { language: 'rust', path: 'missing.json' } },
            { extension_id: 'acme.other', value: { language: 'go', path: 'snippets/go.json' } },
          ])
        : twoExtensions(),
    );
    readFileMock.mockImplementation(async (path: string) => {
      if (path.endsWith('missing.json')) throw new Error('File does not exist');
      return TABLE;
    });

    const result = await syncExtensionSnippets();

    expect(result.errors).toEqual(['acme.rust-lang: missing.json — File does not exist']);
    expect(snippetsForLanguage('rust')).toEqual([]);
    expect(snippetsForLanguage('go')).toHaveLength(2);
  });

  it('reports a table that is not JSON rather than throwing', async () => {
    invokeMock.mockImplementation(async (command: string) =>
      command === 'extensions_contributions' ? merged([contribution]) : listing(),
    );
    readFileMock.mockResolvedValue('{ not json');

    const result = await syncExtensionSnippets();

    expect(result.snippets).toBe(0);
    expect(result.errors[0]).toContain('acme.rust-lang: snippets/rust.json');
  });

  /// A failed sync must not leave the previous run's snippets being offered.
  it('drops the previous snippets and reports the failure when the read fails', async () => {
    invokeMock.mockImplementation(async (command: string) =>
      command === 'extensions_contributions' ? merged([contribution]) : listing(),
    );
    await syncExtensionSnippets();

    invokeMock.mockRejectedValue(new Error('extensions_list exploded'));
    const result = await syncExtensionSnippets();

    expect(result.error).toBe('extensions_list exploded');
    expect(snippetsForLanguage('rust')).toEqual([]);
  });

  it('never rejects, whatever the rejection is', async () => {
    invokeMock.mockRejectedValue('not even an Error');
    await expect(syncExtensionSnippets()).resolves.toMatchObject({ snippets: 0 });
  });
});
