/**
 * The snippet registry: a table in, a completion item out.
 *
 * This module is the mechanism rather than an extension of one, so the two
 * properties worth pinning are the ones a second mechanism would get wrong:
 *
 *   * One provider per language. monaco merges every provider registered for a
 *     language into one suggest widget with no de-duplication, so a provider per
 *     table would show every row twice the moment two tables overlapped.
 *   * `replaceSnippetSource` is a whole-source swap. That is what lets an
 *     extension be disabled mid-session: monaco cannot unregister a language,
 *     but a completion provider hands back a disposable, and the rows have to go
 *     with it.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const h = vi.hoisted(() => ({
  providers: new Map<string, unknown>(),
  registerCalls: [] as string[],
  disposed: [] as string[],
}));

vi.mock('monaco-editor', () => ({
  languages: {
    registerCompletionItemProvider: (id: string, provider: unknown) => {
      h.registerCalls.push(id);
      h.providers.set(id, provider);
      return {
        dispose: () => {
          h.disposed.push(id);
          h.providers.delete(id);
        },
      };
    },
    CompletionItemKind: { Snippet: 15, Text: 1 },
    CompletionItemInsertTextRule: { None: 0, InsertAsSnippet: 4 },
  },
}));

import type * as Monaco from 'monaco-editor';
import {
  parseSnippetTable,
  replaceSnippetSource,
  snippetsForLanguage,
  snippetLanguages,
  clearSnippets,
  type SnippetDefinition,
} from '../snippets';

const POSITION = { lineNumber: 4, column: 10 } as Monaco.Position;

// The enum values the double hands back, so the test does not depend on monaco's
// own numeric values (and does not need the type-only import at runtime).
const MonacoKind = { Snippet: 15, InsertAsSnippet: 4 };

/** A file whose line 4 holds `let x = fo`, caret after `fo`. */
function model(): Monaco.editor.ITextModel {
  return {
    uri: { scheme: 'file', path: '/C:/proj/src/a.rs', toString: () => 'file:///C:/proj/src/a.rs' },
    getLanguageId: () => 'rust',
    // monaco measured `fo` at columns 10..12.
    getWordUntilPosition: () => ({ word: 'fo', startColumn: 10, endColumn: 12 }),
  } as unknown as Monaco.editor.ITextModel;
}

function snippets(...definitions: Partial<SnippetDefinition>[]): Map<string, SnippetDefinition[]> {
  const out = new Map<string, SnippetDefinition[]>();
  for (const [i, d] of definitions.entries()) {
    const list = [{ name: `s${i}`, prefix: 'p', body: 'b', ...d }];
    const existing = out.get('rust');
    if (existing) existing.push(...list);
    else out.set('rust', list);
  }
  return out;
}

async function suggest(languageId = 'rust'): Promise<Monaco.languages.CompletionItem[]> {
  const provider = h.providers.get(languageId) as
    | Monaco.languages.CompletionItemProvider
    | undefined;
  if (!provider) throw new Error(`no snippet provider was registered for ${languageId}`);
  const list = await provider.provideCompletionItems(model(), POSITION, {} as never, {} as never);
  return (list as Monaco.languages.CompletionList).suggestions;
}

beforeEach(() => {
  clearSnippets();
  h.providers.clear();
  h.registerCalls.length = 0;
  h.disposed.length = 0;
});

describe('parseSnippetTable', () => {
  it('reads the VS Code object-map shape and joins a line-array body', () => {
    const parsed = parseSnippetTable({
      'For Loop': {
        prefix: 'for',
        body: ['for (${1:index} = 0; ${1:index} < ${2:length}; ${1:index}++) {', '\t$0', '}'],
        description: 'A for loop.',
      },
    });
    expect(parsed).toHaveLength(1);
    expect(parsed[0]).toEqual({
      name: 'For Loop',
      prefix: 'for',
      body: 'for (${1:index} = 0; ${1:index} < ${2:length}; ${1:index}++) {\n\t$0\n}',
      description: 'A for loop.',
    });
  });

  /// VS Code treats a prefix list as one snippet with several triggers. Reading
  /// only the first would leave a table half-wired for no visible reason.
  it('expands a prefix list into one definition per trigger', () => {
    const parsed = parseSnippetTable({ Main: { prefix: ['main', 'entry'], body: 'fn main() {}' } });
    expect(parsed.map((s) => s.prefix)).toEqual(['main', 'entry']);
    expect(parsed.every((s) => s.name === 'Main')).toBe(true);
  });

  it('reads a bare array of entries as well', () => {
    const parsed = parseSnippetTable([{ prefix: 'mod', body: ['mod ${1:name} {', '\t$0', '}'] }]);
    expect(parsed.map((s) => s.prefix)).toEqual(['mod']);
  });

  /// An entry with no prefix can never be invoked and one with no body inserts
  /// nothing — offering either puts a dead row in the suggest widget.
  it('drops an entry that could never be invoked', () => {
    const parsed = parseSnippetTable({
      'No Prefix': { body: 'x' },
      'No Body': { prefix: 'nb' },
      'Empty Prefix': { prefix: '   ', body: 'x' },
      Good: { prefix: 'good', body: 'x' },
    });
    expect(parsed.map((s) => s.name)).toEqual(['Good']);
  });

  /// A malformed table is a file a stranger can edit; it must cost its own rows,
  /// never the sync that read it.
  it('yields nothing for a shape it does not understand, without throwing', () => {
    for (const bad of [null, 42, 'text', { 'A': 'not an object' }, { A: { prefix: 'a' } }]) {
      expect(parseSnippetTable(bad)).toEqual([]);
    }
  });
});

describe('replaceSnippetSource', () => {
  it('registers one provider for a language however many tables land in it', async () => {
    replaceSnippetSource('extensions', snippets({ prefix: 'for' }));
    replaceSnippetSource('acme.other', snippets({ prefix: 'fn' }));

    expect(h.registerCalls).toEqual(['rust']);
    const items = await suggest();
    expect(items.map((i) => i.label)).toEqual(['for', 'fn']);
  });

  it('is idempotent: the same call twice leaves the same rows and no second provider', async () => {
    const table = snippets({ prefix: 'for' });
    replaceSnippetSource('extensions', table);
    replaceSnippetSource('extensions', table);
    replaceSnippetSource('extensions', table);

    expect(h.registerCalls).toEqual(['rust']);
    expect(snippetsForLanguage('rust')).toHaveLength(1);
  });

  /// The item is only a snippet because it is flagged. Without
  /// `InsertAsSnippet` monaco inserts `${1:name}` as literal text.
  it('emits an item monaco expands, replacing the prefix at the caret', async () => {
    replaceSnippetSource('extensions', snippets({ name: 'For Loop', prefix: 'for', body: 'for $0 {}', description: 'A loop.' }));

    const [item] = await suggest();
    expect(item.label).toBe('for');
    expect(item.detail).toBe('For Loop');
    expect(item.insertText).toBe('for $0 {}');
    expect(item.insertTextRules).toBe(MonacoKind.InsertAsSnippet);
    expect(item.kind).toBe(MonacoKind.Snippet);
    expect(item.range).toEqual({ startLineNumber: 4, endLineNumber: 4, startColumn: 10, endColumn: 12 });
  });

  /// `source` is stamped by the contributor, not by the registry: the registry's
  /// own key is a withdrawal namespace ("every table the extensions contribute"),
  /// which would be a useless thing to show a user in a tooltip.
  it('shows the contributor on the row', async () => {
    replaceSnippetSource(
      'extensions',
      snippets({ prefix: 'for', description: 'A loop.', source: 'acme.rust-lang' }),
    );
    const [item] = await suggest();
    expect(String((item.documentation as { value: string }).value)).toContain('A loop.');
    expect(String((item.documentation as { value: string }).value)).toContain('acme.rust-lang');
  });

  /// Withdrawing is what makes disabling an extension take effect without a
  /// window reload — the provider is disposed, so nothing is offered at all.
  it('withdraws a source’s rows and gives the provider back', async () => {
    replaceSnippetSource('extensions', snippets({ prefix: 'for' }));
    replaceSnippetSource('extensions', new Map());

    expect(snippetsForLanguage('rust')).toEqual([]);
    expect(snippetLanguages()).toEqual([]);
    expect(h.disposed).toEqual(['rust']);
    await expect(suggest()).rejects.toThrow(/no snippet provider/);
  });

  /// Two extensions contributing the same language: one going away must not
  /// take the other's rows with it.
  it('leaves another source’s rows alone when one source is withdrawn', async () => {
    replaceSnippetSource('extensions', snippets({ prefix: 'for' }));
    replaceSnippetSource('acme.other', snippets({ prefix: 'fn' }));
    replaceSnippetSource('extensions', new Map());

    expect(snippetsForLanguage('rust').map((s) => s.prefix)).toEqual(['fn']);
    expect(snippetLanguages()).toEqual(['rust']);
  });

  it('ignores an empty table rather than registering a provider with no rows', () => {
    replaceSnippetSource('extensions', new Map([['rust', []]]));
    expect(snippetLanguages()).toEqual([]);
    expect(h.registerCalls).toEqual([]);
  });
});
