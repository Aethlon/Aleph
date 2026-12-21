/**
 * Cross-file references, normalised for display.
 *
 * `getLspClient().getReferences` returns whatever the server sent, and servers
 * disagree: `Location[]`, `LocationLink[]`, a bare `null`, or a
 * `Location | Location[]` from a proxy that stringised on the way through.
 * `monacoSetup.locationsFromLsp` already absorbs that for the monaco providers;
 * this is the same absorption for the results list, so the two agree on what a
 * reference IS - and so a server quirk shows up as one malformed row rather
 * than as a thrown render.
 *
 * The preview text is read from the FILE, not from the reference's `context`
 * (which most servers omit). A read that fails costs one missing preview, never
 * a missing result.
 */
import type * as monaco from 'monaco-editor';
import { getLspClient } from '../../lib/lsp/lspClient';
import { readFile } from '../../lib/api/files';
import { extForName, pathToUri } from '../../lib/editor/monacoSetup';

export interface UsageHit {
  /** 1-based, as monaco and the `haru:goto-line` event both expect. */
  line: number;
  column: number;
  /** The source line, trimmed. Empty when the file could not be read. */
  preview: string;
}

export interface UsageGroup {
  /** Absolute path, with the `file://` scheme and its percent-encoding gone. */
  path: string;
  hits: UsageHit[];
}

interface LspRangeLike {
  start?: { line?: number; character?: number };
  end?: { line?: number; character?: number };
}

function int(value: unknown, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value) ? Math.trunc(value) : fallback;
}

/** Strip `file://` and the percent-encoding a monaco-side `Uri` carries, and
 *  put a Windows drive letter back where the URI's leading slash hid it. */
export function pathFromUri(uri: string): string {
  if (!uri) return '';
  const raw = uri.startsWith('file://') ? decodeURIComponent(uri.slice('file://'.length)) : uri;
  return raw.replace(/^\/([A-Za-z]:)/, '$1');
}

interface NormalisedLocation {
  path: string;
  line: number;
  column: number;
}

function normalise(raw: unknown): NormalisedLocation[] {
  if (!Array.isArray(raw)) return [];
  const out: NormalisedLocation[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const rec = item as Record<string, unknown>;
    // LocationLink carries the range on `targetSelectionRange` and the file on
    // `targetUri`; a Location carries both on the top level. And a link's
    // `originSelectionRange` is a range in ANOTHER file, which is never what a
    // user means by "a reference".
    const uri = rec.uri ?? rec.targetUri;
    const range = (rec.range ?? rec.targetSelectionRange) as LspRangeLike | undefined;
    if (typeof uri !== 'string' || !range?.start) continue;
    const path = pathFromUri(uri);
    if (!path) continue;
    out.push({ path, line: int(range.start.line, 0) + 1, column: int(range.start.character, 0) + 1 });
  }
  return out;
}

/** Cap on the preview text kept per row: a minified bundle's 40 000-character
 *  line renders as one truncated span either way, and keeping it whole would
 *  put the whole file into the DOM once per result. */
const PREVIEW_CHARS = 200;

/** The word under the caret, from the model. */
export function symbolAt(
  model: monaco.editor.ITextModel | null | undefined,
  line: number,
  column: number,
): string {
  const word = model?.getWordUntilPosition?.({ lineNumber: line, column } as monaco.Position);
  return typeof word?.word === 'string' ? word.word : '';
}

export interface CollectReferencesInput {
  /** The file the caret is in. */
  path: string;
  /** The caret, 1-based as monaco counts. */
  line: number;
  column: number;
}

export interface CollectedReferences {
  groups: UsageGroup[];
  /** The word under the caret, used as the list's title. */
  symbol: string;
  /** False when the server did not answer - which the list must show
   *  differently from "the server answered that there are none". */
  ok: boolean;
}

/**
 * Ask the server for every reference to the symbol at the caret and shape the
 * answer for the list. The symbol itself is read off the live model at the same
 * position, so the title and the query can never disagree about what is being
 * counted.
 */
export async function collectReferences(
  input: CollectReferencesInput,
  model?: monaco.editor.ITextModel | null,
): Promise<CollectedReferences> {
  const ext = extForName(input.path);
  const symbol = symbolAt(model, input.line, input.column);
  if (!ext) return { groups: [], symbol, ok: false };
  try {
    const raw = await getLspClient().getReferences(
      ext,
      pathToUri(input.path),
      input.line - 1,
      input.column - 1,
    );
    const locations = normalise(raw);
    if (locations.length === 0) return { groups: [], symbol, ok: true };
    const byPath = new Map<string, UsageHit[]>();
    for (const loc of locations) {
      const hit: UsageHit = { line: loc.line, column: loc.column, preview: '' };
      const list = byPath.get(loc.path);
      if (list) list.push(hit);
      else byPath.set(loc.path, [hit]);
    }
    // One read per FILE, issued together: a 200-reference search across eight
    // files is eight reads. Reading per HIT (the old shape) was 200 reads of the
    // same file for a search that lands in one generated bundle.
    const groups = await Promise.all(
      [...byPath.entries()].map(async ([path, hits]) => {
        let lines: string[] | null = null;
        try {
          const content = await readFile(path);
          if (typeof content === 'string') lines = content.split('\n');
        } catch {
          // A failed read costs the previews, never the results.
        }
        return {
          path,
          hits: hits.map((hit) => ({
            ...hit,
            preview: (lines?.[hit.line - 1] ?? '').trim().slice(0, PREVIEW_CHARS),
          })),
        };
      }),
    );
    return { groups, symbol, ok: true };
  } catch {
    return { groups: [], symbol, ok: false };
  }
}
