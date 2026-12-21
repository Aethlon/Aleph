// Snippet registry — the one place a snippet table becomes a completion item.
//
// This is the mechanism, not an extension of one. `monacoSetup.ts` knows about
// snippets only in the sense that a *language server* may mark a completion item
// as a snippet and have its `${1:placeholder}` grammar expanded; that is a
// different thing from a table of snippets a user can invoke by prefix, and no
// such table existed before extensions. So there is exactly one snippet path in
// HARU and extensions feed it rather than adding a second.
//
// Two invariants the shape below exists to hold:
//
//   * One provider per language, not one per table. Registering per table would
//     put N copies of the same list into the suggest widget and duplicate every
//     row; monaco merges providers per language and has no de-duplication.
//   * Snippets are owned by *source*, so a source that stops contributing has
//     its snippets withdrawn without touching anybody else's. That is what lets
//     an extension be disabled mid-session: monaco cannot unregister a language
//     (see `pruneExtensionLanguages` in monacoSetup), but a completion provider
//     it registered hands back a disposable.
//
// Bodies are TextMate/VS Code grammar — `${1:name}`, `$0`, `\\$` — passed through
// verbatim, because monaco expands that grammar itself and rewriting it here
// would only be a second place for a snippet to go wrong.

import * as monaco from 'monaco-editor';

/** One invocable snippet. */
export interface SnippetDefinition {
  /** The key in the table, shown as the suggest row's detail. */
  name: string;
  /** What the user types. */
  prefix: string;
  /** Body with `body[]` already joined by newlines. */
  body: string;
  description?: string;
  /**
   * Which contributor the row came from. The contributor stamps it: the registry
   * keys rows by a withdrawal namespace it owns, which is not the same thing as
   * the name of whoever wrote them.
   */
  source?: string;
}

/** `body` as a manifest may write it: one string, or one per line. */
function snippetBody(raw: unknown): string | null {
  if (typeof raw === 'string') return raw;
  if (!Array.isArray(raw)) return null;
  const lines: string[] = [];
  for (const line of raw) {
    if (typeof line !== 'string') return null;
    lines.push(line);
  }
  return lines.join('\n');
}

/**
 * Read one table entry.
 *
 * `prefix` may be a list — VS Code treats that as one snippet with several
 * triggers — so an entry with two prefixes becomes two definitions rather than
 * one that only answers to the first. An entry without a prefix or without a
 * body is dropped: it could never be invoked, and offering it would put a row
 * in the suggest widget that inserts nothing.
 */
function readEntry(name: string, raw: unknown): SnippetDefinition[] {
  if (typeof raw !== 'object' || raw === null) return [];
  const entry = raw as Record<string, unknown>;
  const body = snippetBody(entry.body);
  if (body === null) return [];
  const prefixes = Array.isArray(entry.prefix) ? entry.prefix : [entry.prefix];
  const out: SnippetDefinition[] = [];
  for (const prefix of prefixes) {
    if (typeof prefix !== 'string' || !prefix.trim()) continue;
    const definition: SnippetDefinition = { name, prefix, body };
    if (typeof entry.description === 'string' && entry.description.trim()) {
      definition.description = entry.description;
    }
    out.push(definition);
  }
  return out;
}

/**
 * Parse a snippet table.
 *
 * Two shapes are accepted because both are in the wild and neither is wrong: the
 * VS Code / TextMate object map (`{ "For Loop": { prefix, body } }`) and a bare
 * array of the same entries. Anything else yields no snippets rather than an
 * exception — the file comes from a folder a stranger can edit, and a malformed
 * table must cost its own rows, not the sync.
 */
export function parseSnippetTable(raw: unknown): SnippetDefinition[] {
  const out: SnippetDefinition[] = [];
  if (Array.isArray(raw)) {
    for (const entry of raw) {
      const prefix = (entry as { prefix?: unknown })?.prefix;
      if (typeof prefix !== 'string') continue;
      out.push(...readEntry(prefix, entry));
    }
    return out;
  }
  if (typeof raw !== 'object' || raw === null) return out;
  for (const [name, entry] of Object.entries(raw as Record<string, unknown>)) {
    out.push(...readEntry(name, entry));
  }
  return out;
}

/** language id -> source -> that source's snippets. */
const tables = new Map<string, Map<string, SnippetDefinition[]>>();
/** language id -> the one completion provider registered for it. */
const providers = new Map<string, monaco.IDisposable>();

function snippetsFor(languageId: string): SnippetDefinition[] {
  const sources = tables.get(languageId);
  if (!sources) return [];
  const out: SnippetDefinition[] = [];
  for (const list of sources.values()) out.push(...list);
  return out;
}

function toCompletionItem(
  snippet: SnippetDefinition,
  range: monaco.IRange,
): monaco.languages.CompletionItem {
  const item: monaco.languages.CompletionItem = {
    label: snippet.prefix,
    kind: monaco.languages.CompletionItemKind.Snippet,
    detail: snippet.name,
    insertText: snippet.body,
    // Without this the placeholders land in the file as literal `${1:name}`
    // text — the same trap `insertTextRule` guards against for server items.
    insertTextRules: monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet,
    range,
  };
  const notes: string[] = [];
  if (snippet.description) notes.push(snippet.description);
  if (snippet.source) notes.push(`From ${snippet.source}`);
  if (notes.length > 0) item.documentation = { value: notes.join('\n\n') };
  return item;
}

/**
 * Register the language's completion provider, once per language.
 *
 * `registerCompletionItemProvider` is missing from some trimmed monaco builds and
 * from the test doubles, and a missing registrar must cost snippets rather than
 * the sync that asked for them.
 */
function ensureProvider(languageId: string): void {
  if (providers.has(languageId)) return;
  const register = monaco.languages.registerCompletionItemProvider;
  if (typeof register !== 'function') return;
  try {
    const handle = register(languageId, {
      provideCompletionItems: (model, position) => {
        const snippets = snippetsFor(languageId);
        if (snippets.length === 0) return { suggestions: [] };
        // The word monaco measured at the caret is what a prefix replaces.
        const word = model.getWordUntilPosition(position);
        const range: monaco.IRange = {
          startLineNumber: position.lineNumber,
          endLineNumber: position.lineNumber,
          startColumn: word.startColumn,
          endColumn: word.endColumn,
        };
        return { suggestions: snippets.map((s) => toCompletionItem(s, range)) };
      },
    });
    if (handle && typeof handle.dispose === 'function') {
      providers.set(languageId, handle as monaco.IDisposable);
    }
  } catch {
    /* registrar unavailable in this monaco build */
  }
}

/**
 * Replace everything `source` contributes, in one step.
 *
 * `source` is a withdrawal namespace, not a name to display: the registry owns
 * "drop everything this contributor added" and nothing else. Provenance for a
 * row comes from `SnippetDefinition.source`, which the contributor stamps.
 *
 * Whole-source replacement rather than per-snippet add/remove, because a sync
 * re-reads every enabled extension: whatever the previous run produced from this
 * source is now stale, including entries whose language the extension no longer
 * names.
 *
 * Idempotent by construction, and in both halves. Re-submitting an unchanged set
 * leaves the language populated, so its provider is never disposed and never
 * registered twice — which matters because this runs on every palette open.
 *
 * A language left with no sources at all gives its provider back, which is what
 * makes disabling an extension take effect with no window reload.
 */
export function replaceSnippetSource(
  source: string,
  contributed: ReadonlyMap<string, SnippetDefinition[]>,
): void {
  for (const sources of tables.values()) sources.delete(source);

  for (const [languageId, snippets] of contributed) {
    if (snippets.length === 0) continue;
    const sources = tables.get(languageId) ?? new Map<string, SnippetDefinition[]>();
    sources.set(source, [...snippets]);
    tables.set(languageId, sources);
    ensureProvider(languageId);
  }

  for (const languageId of [...tables.keys()]) {
    if ((tables.get(languageId)?.size ?? 0) > 0) continue;
    tables.delete(languageId);
    const provider = providers.get(languageId);
    if (!provider) continue;
    try {
      provider.dispose();
    } catch {
      /* provider already disposed with its editor */
    }
    providers.delete(languageId);
  }
}

/** Every snippet registered for a language, across all sources. For tests. */
export function snippetsForLanguage(languageId: string): SnippetDefinition[] {
  return snippetsFor(languageId);
}

/** Languages with at least one snippet provider. For tests and diagnostics. */
export function snippetLanguages(): string[] {
  return [...providers.keys()];
}

/** Drop everything. Tests only — snippets are per-install, not per-project. */
export function clearSnippets(): void {
  for (const languageId of [...providers.keys()]) {
    const provider = providers.get(languageId);
    try {
      provider?.dispose();
    } catch {
      /* already disposed */
    }
  }
  providers.clear();
  tables.clear();
}
