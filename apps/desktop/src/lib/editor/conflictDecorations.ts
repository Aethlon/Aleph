/**
 * Merge conflicts, as editor decorations.
 *
 * The regions come from the backend (`git_conflicts` in `lib/api/git.ts`), which
 * reads them off the index stages and the markers in the working copy — see
 * `backend/src/git/conflicts.rs`. Nothing here re-derives a conflict, and nothing
 * here decides one: this module only turns `ConflictRegion[]` into the
 * `IModelDeltaDecoration` shapes monaco already understands, and keeps them in
 * sync with the store.
 *
 * Three bands per region, because a conflict block has three readers: the block
 * as a whole (`haru-conflict-region`), the current branch's lines
 * (`haru-conflict-ours`) and the incoming branch's lines
 * (`haru-conflict-theirs`). The marker lines get their own class so a
 * `<<<<<<<` line reads as chrome rather than as content.
 *
 * A region's lines are addressed against the WORKING COPY, which is the text in
 * the editor — and `buildConflictDecorations` clamps every line to the model's
 * line count, because a stale region (the file moved under the last scan) would
 * otherwise decorate lines that no longer exist.
 *
 * Structurally typed against monaco rather than importing it: the builder is pure
 * and therefore testable without an editor, and the registry only ever calls
 * `getModel()` / `deltaDecorations()`, both of which a test can stand in for.
 */

import type { ConflictRegion } from '../api/git';

// -- Types --------------------------------------------------------------------

export interface ConflictRange {
  startLineNumber: number;
  startColumn: number;
  endLineNumber: number;
  endColumn: number;
}

export interface ConflictDecorationOptions {
  isWholeLine: boolean;
  className: string;
  lineNumberClassName?: string;
  linesDecorationsClassName?: string;
}

/** Structurally an `IModelDeltaDecoration`. */
export interface ConflictDecoration {
  range: ConflictRange;
  options: ConflictDecorationOptions;
}

/** The part of `IStandaloneCodeEditor` this module touches. */
export interface ConflictDecorationHost {
  getModel(): { getLineCount(): number } | null;
  deltaDecorations(oldDecorations: string[], newDecorations: ConflictDecoration[]): string[];
}

export const CONFLICT_REGION_CLASS = 'haru-conflict-region';
export const CONFLICT_OURS_CLASS = 'haru-conflict-ours';
export const CONFLICT_THEIRS_CLASS = 'haru-conflict-theirs';
export const CONFLICT_MARKER_CLASS = 'haru-conflict-marker';
export const CONFLICT_LINE_NUMBER_CLASS = 'haru-conflict-line-number';

// -- Decoration building ------------------------------------------------------

/**
 * Clamp a 1-based line into `[1, lineCount]`. An empty side (`start > end`) and a
 * line outside the document both come back as `null`, so no band is drawn for
 * them — a decoration monaco silently drops is a decoration that leaves no trace
 * in our own count, which is how a stale conflict goes missing without anyone
 * noticing.
 */
function band(
  startLine: number,
  endLine: number,
  last: number,
): { startLineNumber: number; endLineNumber: number } | null {
  if (!(startLine >= 1) || !(endLine >= startLine)) return null;
  const clamp = (line: number) => Math.min(Math.max(1, line), Math.max(1, last));
  return { startLineNumber: clamp(startLine), endLineNumber: clamp(endLine) };
}

/**
 * Every decoration for `regions`, for a document of `lineCount` lines. Pure: the
 * same regions always produce the same list, in document order, so two scans of
 * an unchanged file decorate identically.
 */
export function buildConflictDecorations(
  regions: readonly ConflictRegion[],
  lineCount: number,
): ConflictDecoration[] {
  const decorations: ConflictDecoration[] = [];
  const line = (start: number, end: number, options: ConflictDecorationOptions) => {
    const range = band(start, end, lineCount);
    if (!range) return;
    decorations.push({
      range: {
        startLineNumber: range.startLineNumber,
        startColumn: 1,
        endLineNumber: range.endLineNumber,
        endColumn: 1,
      },
      options,
    });
  };

  for (const region of regions ?? []) {
    if (!region) continue;
    // The block, with its line numbers marked so a narrow pane still shows it.
    line(region.start_line, region.end_line, {
      isWholeLine: true,
      className: CONFLICT_REGION_CLASS,
      lineNumberClassName: CONFLICT_LINE_NUMBER_CLASS,
    });
    // The two sides. An empty side contributes no band, which is exactly right:
    // there is nothing of that side left in the file.
    line(region.ours_start_line, region.ours_end_line, {
      isWholeLine: true,
      className: CONFLICT_OURS_CLASS,
    });
    line(region.theirs_start_line, region.theirs_end_line, {
      isWholeLine: true,
      className: CONFLICT_THEIRS_CLASS,
    });
    // The markers themselves, including the ancestor line under diff3 style.
    // Sorted so the bands come out in document order whatever order the backend
    // listed the lines in.
    const markerLines = [
      ...new Set(
        [region.start_line, region.separator_line, region.base_line, region.end_line].filter(
          (value): value is number => typeof value === 'number',
        ),
      ),
    ].sort((left, right) => left - right);
    for (const markerLine of markerLines) {
      line(markerLine, markerLine, {
        isWholeLine: true,
        className: CONFLICT_MARKER_CLASS,
        linesDecorationsClassName: CONFLICT_MARKER_CLASS,
      });
    }
  }

  return decorations;
}

// -- Editor registry ----------------------------------------------------------

const hostsByPath = new Map<string, Set<ConflictDecorationHost>>();
const decorationIdsByHost = new Map<ConflictDecorationHost, Map<string, string[]>>();
const regionsByPath = new Map<string, ConflictRegion[]>();

function idsFor(host: ConflictDecorationHost): Map<string, string[]> {
  let byPath = decorationIdsByHost.get(host);
  if (!byPath) {
    byPath = new Map();
    decorationIdsByHost.set(host, byPath);
  }
  return byPath;
}

function apply(host: ConflictDecorationHost, path: string): void {
  const regions = regionsByPath.get(path);
  const model = host.getModel();
  if (!model) return;
  const byPath = idsFor(host);
  const previous = byPath.get(path) ?? [];
  // An empty list is a real instruction — it clears whatever was there — so a
  // path whose conflicts are gone loses its bands instead of keeping stale ones.
  const next = buildConflictDecorations(regions ?? [], model.getLineCount());
  const ids = host.deltaDecorations(previous, next);
  if (next.length === 0) {
    byPath.delete(path);
    return;
  }
  byPath.set(path, ids);
}

/** Register an editor instance for `path`. Existing regions apply immediately. */
export function registerConflictEditor(path: string, host: ConflictDecorationHost): void {
  let hosts = hostsByPath.get(path);
  if (!hosts) {
    hosts = new Set();
    hostsByPath.set(path, hosts);
  }
  hosts.add(host);
  apply(host, path);
}

/**
 * Drop an editor instance. Its decorations go with it — a disposed instance in
 * this registry is a crash, not a leak, exactly as in `agentDecorations`.
 */
export function unregisterConflictEditor(path: string, host: ConflictDecorationHost): void {
  const hosts = hostsByPath.get(path);
  if (!hosts) return;
  hosts.delete(host);
  if (hosts.size === 0) hostsByPath.delete(path);
  idsFor(host).delete(path);
}

/**
 * The regions for `path` as the store last reported them, or `null` to clear.
 * This is the only way decorations enter an editor, so a path the store has
 * stopped reporting cannot keep a conflict painted.
 */
export function setFileConflicts(path: string, regions: ConflictRegion[] | null): void {
  if (!path) return;
  if (regions === null || regions.length === 0) {
    regionsByPath.delete(path);
  } else {
    regionsByPath.set(path, regions);
  }
  for (const host of hostsByPath.get(path) ?? []) {
    apply(host, path);
  }
}

/** Regions currently painted for `path`. Exported for tests. */
export function fileConflictRegions(path: string): ConflictRegion[] | undefined {
  return regionsByPath.get(path);
}

/** Forget every registration and region. Exported for tests. */
export function _resetConflictDecorationsForTesting(): void {
  hostsByPath.clear();
  decorationIdsByHost.clear();
  regionsByPath.clear();
}