// Whole-line selection geometry, shared by the Monaco surface and the
// palette commands.
//
// Why this exists: Monaco paints a selection as per-line pieces sized to the
// selected GLYPH extents (`selections.js` creates each piece with the
// segment's `left` + `width`), and HARU's `.selected-text` CSS can only colour
// those pieces. A selection that covers a whole line therefore stops at the
// last character — trailing space, the tail of a wrapped line and the rest of
// a horizontally scrolled row stay unpainted, so "select line" reads as
// "select the text on the line". The cure is a whole-line decoration behind
// the character selection: Monaco renders each `isWholeLine` decoration as a
// `left:0;width:100%` piece per VIEW line, so every wrapped segment and every
// scrolled-to portion of a long line paints edge to edge, while the model's
// selection (what copy/cut see) stays exact. These helpers compute the model
// ranges; MonacoEditor turns `wholeLineSpansForSelections` into decorations.
//
// The ranges mirror Monaco core's own line-selection dispatch
// (`viewController.js`): a gutter line-number press and a triple-click both
// run LineSelect, which selects (line,1) → (next line,1), or the end of the
// last line when there is no next line. Ctrl+L runs the equivalent expand.

/** Decoration class painted behind a fully covered line (editor-overlays.css). */
export const SELECTED_LINE_CLASS_NAME = 'haru-selected-line';

/** A range in Monaco model coordinates (1-based lines and columns). */
export interface SelectionRangeLike {
  startLineNumber: number;
  startColumn: number;
  endLineNumber: number;
  endColumn: number;
}

export interface LineSelectionModel {
  getLineCount(): number;
  getLineMaxColumn(lineNumber: number): number;
}

/** A run of model lines a selection covers completely, first..last inclusive. */
export interface WholeLineSpan {
  startLineNumber: number;
  endLineNumber: number;
}

function lineCountOf(model: LineSelectionModel): number {
  const n = model.getLineCount();
  return Number.isFinite(n) && n > 0 ? Math.floor(n) : 1;
}

function maxColumnOf(model: LineSelectionModel, line: number): number {
  const c = model.getLineMaxColumn(line);
  return Number.isFinite(c) && c > 0 ? Math.floor(c) : 1;
}

function clampLine(model: LineSelectionModel, line: number): number {
  if (!Number.isFinite(line)) return 1;
  return Math.min(Math.max(1, Math.floor(line)), lineCountOf(model));
}

/** The entire line including its newline (the last line has none to include). */
export function wholeLineRange(model: LineSelectionModel, lineNumber: number): SelectionRangeLike {
  const line = clampLine(model, lineNumber);
  if (line < lineCountOf(model)) {
    return { startLineNumber: line, startColumn: 1, endLineNumber: line + 1, endColumn: 1 };
  }
  return {
    startLineNumber: line,
    startColumn: 1,
    endLineNumber: line,
    endColumn: maxColumnOf(model, line),
  };
}

function normalizeRange(model: LineSelectionModel, range: SelectionRangeLike): SelectionRangeLike {
  const a = {
    line: clampLine(model, range.startLineNumber),
    column: Math.max(1, Math.floor(range.startColumn) || 1),
  };
  const b = {
    line: clampLine(model, range.endLineNumber),
    column: Math.max(1, Math.floor(range.endColumn) || 1),
  };
  const [first, last] = a.line < b.line || (a.line === b.line && a.column <= b.column) ? [a, b] : [b, a];
  return {
    startLineNumber: first.line,
    startColumn: first.column,
    endLineNumber: last.line,
    endColumn: last.column,
  };
}

function isEmpty(range: SelectionRangeLike): boolean {
  return range.startLineNumber === range.endLineNumber && range.startColumn === range.endColumn;
}

/**
 * Grow a selection to whole lines: from column 1 of its first line to column
 * 1 of the line after its last selected line (or the end of the last line).
 * An empty selection (a bare caret) selects the caret's line. Pressing it
 * again on an already-full selection grows by one more line, matching
 * Monaco's `expandLineSelection` core command.
 */
export function expandSelectionRange(
  model: LineSelectionModel,
  selection: SelectionRangeLike | null | undefined,
  caret?: { lineNumber: number; column: number } | null,
): SelectionRangeLike {
  let range = selection ?? null;
  if (!range && caret) {
    range = {
      startLineNumber: caret.lineNumber,
      startColumn: caret.column,
      endLineNumber: caret.lineNumber,
      endColumn: caret.column,
    };
  }
  if (!range) range = { startLineNumber: 1, startColumn: 1, endLineNumber: 1, endColumn: 1 };
  const norm = normalizeRange(model, range);
  if (isEmpty(norm)) return wholeLineRange(model, norm.startLineNumber);
  const { startLineNumber: startLine, endLineNumber: endLine } = norm;
  if (endLine < lineCountOf(model)) {
    return { startLineNumber: startLine, startColumn: 1, endLineNumber: endLine + 1, endColumn: 1 };
  }
  return {
    startLineNumber: startLine,
    startColumn: 1,
    endLineNumber: endLine,
    endColumn: maxColumnOf(model, endLine),
  };
}

/** Expand every cursor's selection; duplicate results collapse to one. */
export function expandSelectionRanges(
  model: LineSelectionModel,
  selections: readonly SelectionRangeLike[],
  caret?: { lineNumber: number; column: number } | null,
): SelectionRangeLike[] {
  const source = selections.length > 0 ? selections : [];
  const expanded = source.length > 0
    ? source.map((s) => expandSelectionRange(model, s, caret))
    : [expandSelectionRange(model, null, caret)];
  const seen = new Set<string>();
  return expanded.filter((r) => {
    const key = `${r.startLineNumber}:${r.startColumn}-${r.endLineNumber}:${r.endColumn}`;
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}

/**
 * The spans of lines a selection covers COMPLETELY — the only lines that get
 * the whole-row paint. A line counts when the selection starts at its column
 * 1 and reaches its last column (or, for its final line in the selection, the
 * next line's column 1, which is how a covered line's newline is selected).
 * Partial first/last lines are never promoted: a selection ending mid-line
 * does not paint that line, and a selection ending at (line,1) covers only
 * the lines before it. Bounds are purely model-line based, so a very long
 * line and a wrapped line are each exactly one span line.
 */
export function wholeLineSpansForSelections(
  model: LineSelectionModel,
  selections: readonly SelectionRangeLike[],
): WholeLineSpan[] {
  const spans: WholeLineSpan[] = [];
  for (const raw of selections) {
    const s = normalizeRange(model, raw);
    if (isEmpty(s)) continue;
    const first = s.startColumn <= 1 ? s.startLineNumber : s.startLineNumber + 1;
    let last: number;
    if (s.endColumn <= 1 && s.endLineNumber > s.startLineNumber) {
      last = s.endLineNumber - 1;
    } else if (Math.min(s.endColumn, maxColumnOf(model, s.endLineNumber)) >= maxColumnOf(model, s.endLineNumber)) {
      last = s.endLineNumber;
    } else {
      last = s.endLineNumber - 1;
    }
    if (first <= last) spans.push({ startLineNumber: first, endLineNumber: last });
  }
  spans.sort((a, b) => a.startLineNumber - b.startLineNumber);
  const merged: WholeLineSpan[] = [];
  for (const span of spans) {
    const prev = merged[merged.length - 1];
    if (prev && span.startLineNumber <= prev.endLineNumber + 1) {
      prev.endLineNumber = Math.max(prev.endLineNumber, span.endLineNumber);
    } else {
      merged.push({ ...span });
    }
  }
  return merged;
}
