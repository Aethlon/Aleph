// Editor code lens - the data layer and the projection, with no monaco import
// so both are testable on their own. `monacoSetup.ts` owns the registration.
//
// The numbers come from the index (`get_code_lens_metrics`,
// backend/src/code_lens.rs), not from `textDocument/codeLens`: the servers HARU
// runs each need a client setting switched on before they will emit a lens, and
// a lens that silently never appears is worse than none. The index is derived
// from the same ASTs the servers read, so it is the same answer with a fixed
// latency - one indexed query per file, not a server round trip on every
// keystroke.
//
// What the counts are, exactly (the backend documents this per field, and the
// labels here repeat it because a wrong number on screen is a lie):
//   dependents      indexed symbols that use this one
//   dependentFiles  the files those live in
//   importers       files that import it (resolved imports only)
//   testFiles       dependent files whose path looks like a test file
//
// `testFiles` is an *is-it-exercised* signal, not a run result: no table in the
// schema stores a test run, so nothing here can say how many tests pass.
import { invoke } from '@tauri-apps/api/core';

/** `CodeLensSymbol` in backend/src/code_lens.rs (serde camelCase). */
export interface CodeLensSymbol {
  name: string;
  kind: string;
  /** 1-based, matching the editor. */
  line: number;
  /** 1-based. Cosmetic - the lens is line-anchored. */
  column: number;
  dependents: number;
  dependentFiles: number;
  importers: number;
  testFiles: number;
  inCycle: boolean;
}

/**
 * Lens metrics for one file, or `[]` for every reason that has no answer:
 * no project root, no index for this project, a file the index never saw, or a
 * backend error. A code lens is decoration - it must never be the thing that
 * surfaces an error toast.
 */
export async function fetchCodeLensSymbols(dir: string, filePath: string): Promise<CodeLensSymbol[]> {
  if (!dir || !filePath) return [];
  try {
    const res = await invoke<unknown>('get_code_lens_metrics', { dir, filePath });
    if (!Array.isArray(res)) return [];
    return res.filter(isCodeLensSymbol);
  } catch {
    return [];
  }
}

function count(v: unknown): number {
  return typeof v === 'number' && Number.isFinite(v) && v > 0 ? Math.trunc(v) : 0;
}

function isCodeLensSymbol(value: unknown): value is CodeLensSymbol {
  if (typeof value !== 'object' || value === null) return false;
  const raw = value as Record<string, unknown>;
  return typeof raw.name === 'string' && typeof raw.line === 'number' && Number.isFinite(raw.line);
}

/** One lens, in monaco's 1-based coordinates. */
export interface HaruCodeLens {
  line: number;
  column: number;
  text: string;
  tooltip: string;
}

export interface BuildCodeLensesOptions {
  /** The model's current line count; a stale symbol line is dropped, not clamped. */
  lineCount: number;
  /** Optional blank-line veto (a lens floating over an empty line reads as noise). */
  isBlankLine?: (line: number) => boolean;
}

function plural(n: number, word: string): string {
  return `${n} ${word}${n === 1 ? '' : 's'}`;
}

/**
 * Index metrics ? lens lines.
 *
 * One lens per line: a file with a class and its ten methods on the same line
 * cannot render ten lenses, and the first (lowest column) symbol is the one a
 * reader sees. A symbol with nothing to report produces no lens at all - an
 * empty file, an unindexed file and a leaf function are indistinguishable on
 * screen, which is exactly the "degrade to nothing cleanly" the editor wants.
 */
export function buildCodeLenses(
  symbols: readonly CodeLensSymbol[],
  { lineCount, isBlankLine }: BuildCodeLensesOptions,
): HaruCodeLens[] {
  const seenLines = new Set<number>();
  const out: HaruCodeLens[] = [];
  for (const symbol of symbols) {
    const line = Math.trunc(symbol.line);
    if (!Number.isFinite(line) || line < 1 || line > lineCount) continue;
    if (seenLines.has(line)) continue;
    const dependents = count(symbol.dependents);
    const dependentFiles = count(symbol.dependentFiles);
    const importers = count(symbol.importers);
    const testFiles = count(symbol.testFiles);
    const inCycle = symbol.inCycle === true;
    if (dependents === 0 && importers === 0 && testFiles === 0) continue;
    if (isBlankLine?.(line)) continue;

    const parts: string[] = [];
    if (dependents > 0) parts.push(`${plural(dependents, 'ref')}`);
    // The index resolved an import but no call edge for it. Saying "0 refs"
    // here would be the truth and also useless, so name what is actually known.
    else if (importers > 0) parts.push(`imported by ${plural(importers, 'file')}`);
    if (testFiles > 0) parts.push(plural(testFiles, 'test file'));
    if (inCycle) parts.push('cycle');
    if (parts.length === 0) continue;

    const facts: string[] = [];
    if (dependents > 0) facts.push(`${plural(dependents, 'indexed symbol')} use this`);
    // "index-resolved" because the index attributes an import to the first
    // symbol of the target module when the import name matches nothing, so this
    // count is an attribution, not an observation.
    if (importers > 0) facts.push(`${plural(importers, 'file')} import it (index-resolved)`);
    if (dependentFiles > 0) facts.push(`across ${plural(dependentFiles, 'file')}`);
    if (testFiles > 0) facts.push(`${plural(testFiles, 'test file')} reference it`);
    const tooltip =
      `Haru index: ${facts.join(', ')}.` +
      (inCycle ? ' It is part of a dependency cycle, so it cannot change alone.' : '');

    seenLines.add(line);
    out.push({
      line,
      column: Math.max(1, Math.trunc(symbol.column) || 1),
      text: parts.join(' · '),
      tooltip,
    });
  }
  return out.sort((a, b) => a.line - b.line);
}
