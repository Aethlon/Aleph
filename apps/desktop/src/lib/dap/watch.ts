// Watch expressions, as a pure reducer over the row list.
//
// Kept out of the store so the rules are testable without a zustand instance
// and without a live session:
//
//   - rows are identified by a stable `id`, never by array position, so a
//     re-evaluation storm cannot make a row's "remove" button remove a
//     different row;
//   - an expression is unique. Re-adding an expression edits the existing row
//     (and drops its stale result) instead of stacking duplicates, which is
//     what VS Code does and what a double-click on "Add watch" would
//     otherwise produce;
//   - a result is stamped with the frame it was computed in, so a late reply
//     from a previous stop is discarded rather than overwriting the current
//     one (`revision`).
//
// DAP mapping: a *value* lookup is `evaluate` with `context: 'watch'`; an
// *edit* of the watched value is `setExpression` with `context: 'watch'`
// (`lib/dap/capabilities.ts` records that the backend has neither
// `setExpression`; the store degrades).

export interface DebugWatchRow {
  id: string;
  expression: string;
  result?: string;
  error?: string;
  /** ISO-ish ms of the last evaluation, or undefined if never evaluated. */
  evaluatedAt?: number;
  /**
   * DAP frame the current `result`/`error` belongs to. A reply stamped with a
   * different frame is stale and dropped.
   */
  frameId?: number | null;
  /** Increments on every evaluation so out-of-order replies can be dropped. */
  revision: number;
  /** Milliseconds the evaluation took, when the caller measured it. */
  durationMs?: number;
  /** Truncation marker when the adapter's result was clipped for display. */
  truncated?: boolean;
}

/** The outcome of evaluating one watch. */
export interface WatchEvaluation {
  id: string;
  result?: string;
  error?: string;
  durationMs?: number;
  truncated?: boolean;
}

/** The two refusal reasons a watch edit can hit. */
export type WatchEditRefusal = 'empty' | 'not-found' | 'unsupported';

let seq = 0;

/** Monotonic row id. Not a UUID on purpose - it only has to be unique here. */
export function nextWatchId(): string {
  seq += 1;
  return `watch-${seq.toString(36)}`;
}

/** Test seam so ids are predictable across cases. */
export function resetWatchIds(): void {
  seq = 0;
}

/** The expression as it should be stored: trimmed, and never empty. */
export function normalizeWatchExpression(expression: string): string {
  return expression.trim();
}

export function findWatchRow(
  rows: readonly DebugWatchRow[],
  id: string,
): DebugWatchRow | undefined {
  return rows.find((r) => r.id === id);
}

export function findWatchByExpression(
  rows: readonly DebugWatchRow[],
  expression: string,
): DebugWatchRow | undefined {
  const expr = normalizeWatchExpression(expression);
  return rows.find((r) => r.expression === expr);
}

/**
 * Add an expression, or - when it is already watched - refresh the existing row
 * and clear its stale result. Returns the new list plus the id that the UI
 * should focus, and whether the row already existed.
 */
export function addWatch(
  rows: readonly DebugWatchRow[],
  expression: string,
  id: string = nextWatchId(),
): { rows: DebugWatchRow[]; id: string; added: boolean } {
  const expr = normalizeWatchExpression(expression);
  if (!expr) return { rows: [...rows], id: '', added: false };

  const existing = findWatchByExpression(rows, expr);
  if (existing) {
    return {
      rows: rows.map((r) =>
        r.id === existing.id
          ? { ...r, result: undefined, error: undefined, evaluatedAt: undefined, frameId: undefined }
          : r,
      ),
      id: existing.id,
      added: false,
    };
  }

  return { rows: [...rows, { id, expression: expr, revision: 0 }], id, added: true };
}

export function removeWatch(
  rows: readonly DebugWatchRow[],
  id: string,
): DebugWatchRow[] {
  return rows.filter((r) => r.id !== id);
}

/**
 * Commit an edited expression. Editing is distinct from evaluating: the row
 * keeps its identity so the UI does not lose focus, and its old result is
 * invalidated so a stale value is never shown against a new expression.
 */
export function editWatch(
  rows: readonly DebugWatchRow[],
  id: string,
  expression: string,
): { rows: DebugWatchRow[]; refusal: WatchEditRefusal | null; id: string } {
  const expr = normalizeWatchExpression(expression);
  if (!expr) return { rows: [...rows], refusal: 'empty', id };
  const row = findWatchRow(rows, id);
  if (!row) return { rows: [...rows], refusal: 'not-found', id };
  if (row.expression === expr) return { rows: [...rows], refusal: null, id };

  const clashing = rows.find((r) => r.id !== id && r.expression === expr);
  if (clashing) {
    // The target expression is already watched elsewhere. Merging would be
    // surprising (two rows, one expression), so this is refused rather than
    // silently duplicating.
    return { rows: [...rows], refusal: 'not-found', id };
  }

  return {
    rows: rows.map((r) =>
      r.id === id
        ? { ...r, expression: expr, result: undefined, error: undefined, evaluatedAt: undefined }
        : r,
    ),
    refusal: null,
    id,
  };
}

/**
 * Reorder by dragging. Out-of-range indices are clamped rather than throwing,
 * because a drag can finish after the list was re-sorted.
 */
export function moveWatch(
  rows: readonly DebugWatchRow[],
  from: number,
  to: number,
): DebugWatchRow[] {
  const next = [...rows];
  if (from < 0 || from >= next.length) return next;
  const target = Math.max(0, Math.min(next.length - 1, to));
  const [moved] = next.splice(from, 1);
  next.splice(target, 0, moved);
  return next;
}

/**
 * Fold evaluation replies back into the rows.
 *
 * `frameId` is the frame the evaluations were issued against. A reply whose
 * stamp differs is stale (the debuggee moved on) and leaves its row untouched
 * rather than showing a value from a different stop.
 */
export function applyWatchEvaluations(
  rows: readonly DebugWatchRow[],
  evaluations: readonly WatchEvaluation[],
  frameId: number | null,
  now: number,
): DebugWatchRow[] {
  const byId = new Map(evaluations.map((e) => [e.id, e]));
  if (byId.size === 0) return [...rows];
  return rows.map((r) => {
    const e = byId.get(r.id);
    if (!e) return r;
    return {
      ...r,
      result: e.result,
      error: e.error,
      evaluatedAt: now,
      frameId,
      revision: r.revision + 1,
      durationMs: e.durationMs,
      truncated: e.truncated,
    };
  });
}

/**
 * The state every watch is put into when there is nothing to evaluate against
 * (running, terminated, or no selected frame). `reason` is what the UI shows.
 */
export function markWatchesUnavailable(
  rows: readonly DebugWatchRow[],
  reason: string,
): DebugWatchRow[] {
  return rows.map((r) => ({ ...r, result: undefined, error: reason, evaluatedAt: undefined }));
}
