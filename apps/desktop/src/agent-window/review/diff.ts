/**
 * Review-pane ADAPTER over the canonical diff model.
 *
 * This file used to own a second unified-diff parser. It no longer does: every
 * function here projects `packages/markdown/diff` into the flat line list that
 * the review pane's comment anchors were built around. The projection keeps its
 * historical vocabulary (`context`, `oldLine`, `newLine`, a `hunk` row) so the
 * stored review notes and their side:line anchors stay valid.
 *
 * Nothing in this file walks patch text with a regex or builds an LCS table -
 * `__tests__/singleParser.test.ts` enforces that.
 */
import {
  diffDocumentLines,
  diffLineAnchor,
  lineStats,
  parseUnifiedDiff,
  type DiffLine as CanonicalDiffLine,
  type DiffStats,
  type ParsedDiff,
} from '../../packages/markdown/diff';

/** Review projection: canonical kinds renamed, plus synthetic header rows. */
export type DiffLineKind = 'add' | 'del' | 'context' | 'meta' | 'hunk';

export interface DiffLine {
  kind: DiffLineKind;
  text: string;
  oldLine?: number;
  newLine?: number;
}

function projectLine(line: CanonicalDiffLine): DiffLine {
  return {
    kind: line.kind === 'ctx' ? 'context' : line.kind,
    text: line.text,
    oldLine: line.oldNo,
    newLine: line.newNo,
  };
}

/** Flatten a canonical diff into review rows (file meta, hunk header, lines). */
export function reviewLines(parsed: ParsedDiff): DiffLine[] {
  const out: DiffLine[] = [];
  for (const file of parsed.files) {
    out.push({
      kind: 'meta',
      text: file.path ? `${file.status}: ${file.path}` : file.binary ? 'binary' : 'diff',
    });
    for (const hunk of file.hunks) {
      out.push({ kind: 'hunk', text: hunk.header });
      for (const line of hunk.lines) out.push(projectLine(line));
    }
  }
  return out;
}

/**
 * Parse a patch into renderable review lines with both line numbers. Only hunk
 * bodies carry numbers; headers stay as meta so the reader can see
 * file/rename/binary markers.
 */
export function parsePatch(patch: string): DiffLine[] {
  return reviewLines(parseUnifiedDiff(patch));
}

/**
 * Full-document before/after projection for the snapshot fallback. The
 * canonical engine owns the LCS; this only renames the rows.
 */
export function diffTexts(original: string, current: string): DiffLine[] {
  return diffDocumentLines(original, current).map(projectLine);
}

/** Comment anchor for a projected line. */
export function commentAnchor(line: DiffLine): { line: number; side: 'new' | 'old' } | null {
  if (line.kind === 'add' || line.kind === 'context') {
    return line.newLine ? { line: line.newLine, side: 'new' } : null;
  }
  if (line.kind === 'del') {
    return line.oldLine ? { line: line.oldLine, side: 'old' } : null;
  }
  return null;
}

/**
 * Multiset line stats - not a parser. The implementation lives in the canonical
 * module so the review pane and any other surface count the same way.
 */
export const lineStat = lineStats;

/**
 * Cumulative +/- for snapshot-only threads. Each batch is one session, in
 * chronological order. The first session's `original` and the last session's
 * `current` describe the whole thread change; taking the first snapshot alone
 * under-reports a file that was created and then edited again.
 *
 * This aggregation is review-specific (it knows `SnapshotSource`'s shape), so
 * it stays here while the per-file counting is canonical.
 */
export function snapshotStats(
  batches: Array<
    Array<{ path: string; original: string | null; current: string | null; binary: boolean; too_large: boolean }>
  >,
): Record<string, DiffStats> {
  const first = new Map<string, { original: string | null; binary: boolean; too_large: boolean }>();
  const last = new Map<string, { current: string | null; binary: boolean; too_large: boolean }>();
  for (const batch of batches) {
    for (const source of batch) {
      if (!first.has(source.path)) {
        first.set(source.path, {
          original: source.original,
          binary: source.binary,
          too_large: source.too_large,
        });
      }
      last.set(source.path, {
        current: source.current,
        binary: source.binary,
        too_large: source.too_large,
      });
    }
  }
  const out: Record<string, DiffStats> = {};
  for (const [path, start] of first) {
    const end = last.get(path) ?? { current: start.original, binary: start.binary, too_large: start.too_large };
    if (start.binary || start.too_large || end.binary || end.too_large) continue;
    out[path] = lineStat(start.original, end.current);
  }
  return out;
}

/** Canonical anchor helper re-exported for callers holding canonical lines. */
export { diffLineAnchor };
