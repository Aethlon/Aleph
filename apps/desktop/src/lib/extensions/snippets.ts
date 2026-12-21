// Snippet tables contributed by enabled extensions.
//
// `lib/editor/snippets.ts` is the mechanism — one completion provider per
// language, and the only snippet path in HARU. This file is the consumer: it
// resolves each manifest's `contributes.snippets[]` entry to a file inside that
// extension's own folder, reads it, and hands the parsed table to the registry
// under one withdrawal namespace with each row stamped with the extension it came
// from. Disabling the extension therefore withdraws its snippets on the next
// sync, with no window reload.
//
// Enabled-only is enforced on this side as well as the backend's. The merged
// contributions say *what* is contributed but not *where the file is*: `path` is
// relative to the extension folder, and a manifest id is not a folder name (the
// design doc's own example ships `acme.rust-lang` in a folder called
// `my-lang`). So the listing is needed for the folder path, and it is read for
// that purpose rather than as a second source of contributions.
//
// Never rejects: a sync that throws would take the refresh down with it, and the
// honest outcome for an unreadable table is that its snippets are absent.

import {
  listExtensions,
  mergedExtensions,
  extensionErrorText,
  type ExtensionListing,
  type MergedExtensions,
} from './api';
import { readFile } from '../api/files';
import {
  parseSnippetTable,
  replaceSnippetSource,
  type SnippetDefinition,
} from '../editor/snippets';

/**
 * The one source name extensions contribute under.
 *
 * A single name rather than one per extension id: a sync re-reads every enabled
 * extension, so "everything the extensions contribute, as of now" is one
 * replacement — which is also what makes a disabled extension's snippets go
 * away without tracking per-extension state.
 */
const EXTENSION_SOURCE = 'extensions';

/** What one sync did, and which tables it could not read. */
export interface SnippetSyncResult {
  /** Extension tables successfully parsed. */
  sources: number;
  /** Snippets those tables yielded. */
  snippets: number;
  /** One sentence per table that could not be read or parsed. */
  errors: string[];
  error: string | null;
}

/**
 * Resolve a manifest-relative snippet path inside an extension folder.
 *
 * `null` for anything that would read outside it. A manifest is a file a
 * stranger can edit and `path` is untrusted input, so it is confined here the
 * same way `extensions::uninstall` confines a delete target on the Rust side:
 * no absolute path, no drive letter, no `..`.
 */
function resolveInsideFolder(folder: string, relative: string): string | null {
  const rel = relative.trim().replace(/\\/g, '/');
  if (!rel) return null;
  if (rel.startsWith('/') || /^[a-z]:/i.test(rel)) return null;
  if (rel.split('/').some((part) => part === '..')) return null;
  const base = folder.replace(/[/\\]+$/, '');
  return base ? `${base}/${rel}` : null;
}

/**
 * Register every contributed snippet table.
 *
 * Called on mount and whenever the command palette opens, alongside the command,
 * keybinding and language syncs.
 */
export async function syncExtensionSnippets(): Promise<SnippetSyncResult> {
  let contributions: MergedExtensions;
  let listing: ExtensionListing;
  try {
    // Both are needed before anything is read: the contributions say which
    // language each table belongs to, the listing says which folder the file is
    // in. A half-answer would silently register nothing.
    [contributions, listing] = await Promise.all([mergedExtensions(), listExtensions()]);
  } catch (e: unknown) {
    // No snippets is the correct fallback: nothing is being contributed, so the
    // registry must not keep serving the previous run's rows.
    replaceSnippetSource(EXTENSION_SOURCE, new Map());
    return { sources: 0, snippets: 0, errors: [], error: extensionErrorText(e) };
  }

  // Enabled + valid records, by manifest id — the folder a contribution's
  // relative path resolves against.
  const folderById = new Map<string, string>();
  for (const record of listing.extensions) {
    if (!record.valid || !record.enabled || !record.manifest) continue;
    folderById.set(record.manifest.id, record.path);
  }

  const errors: string[] = [];
  // language id -> snippets, across every extension.
  const byLanguage = new Map<string, SnippetDefinition[]>();

  for (const contribution of contributions.snippets) {
    const label = `${contribution.extension_id}: ${contribution.value.path}`;
    const folder = folderById.get(contribution.extension_id);
    if (!folder) {
      errors.push(`${label} — the extension that contributed it is not enabled`);
      continue;
    }
    const language = contribution.value.language?.trim();
    if (!language) {
      errors.push(`${label} — contributes.snippets[].language is empty`);
      continue;
    }
    const path = resolveInsideFolder(folder, contribution.value.path);
    if (!path) {
      errors.push(`${label} — path leaves the extension folder`);
      continue;
    }

    let text: string;
    try {
      text = await readFile(path);
    } catch (e: unknown) {
      errors.push(`${label} — ${extensionErrorText(e)}`);
      continue;
    }

    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch (e: unknown) {
      errors.push(`${label} — ${extensionErrorText(e)}`);
      continue;
    }

    // Stamped here rather than by the parser, because this is the layer that
    // knows which extension a table came from — the folder it resolved out of is
    // what established that, and a row in the suggest widget has to be
    // attributable.
    const definitions = parseSnippetTable(parsed).map((snippet) => ({
      ...snippet,
      source: contribution.extension_id,
    }));
    if (definitions.length === 0) {
      errors.push(`${label} — no snippet in the file has both a prefix and a body`);
      continue;
    }
    const existing = byLanguage.get(language);
    if (existing) existing.push(...definitions);
    else byLanguage.set(language, definitions);
  }

  replaceSnippetSource(EXTENSION_SOURCE, byLanguage);

  let snippets = 0;
  for (const list of byLanguage.values()) snippets += list.length;

  // A table that could not be read is worth a line in the log and a sentence in
  // the result; a table nobody asked about is not worth either.
  for (const message of errors) console.error(`[extensions] snippet ${message}`);

  return { sources: contributions.snippets.length - errors.length, snippets, errors, error: null };
}
