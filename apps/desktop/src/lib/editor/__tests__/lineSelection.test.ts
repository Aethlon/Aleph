/**
 * Whole-line selection geometry (lineSelection.ts).
 *
 * The regression these guard: selecting a line painted only up to its last
 * glyph, because Monaco's `.selected-text` pieces are sized to glyph extents
 * and there was no whole-line paint behind them. The fix splits the job — the
 * model selection stays exact (so copy/cut see the newline), and
 * `wholeLineSpansForSelections` says which model lines are covered completely
 * so the surface can paint those rows edge to edge with an `isWholeLine`
 * decoration.
 *
 * The fake model implements the slice of the Monaco model contract these
 * helpers use, including `getValueInRange` joining selected lines with `\n` —
 * that is what makes the copy-exactness assertions real rather than a
 * restatement of the range arithmetic.
 */
import { describe, it, expect } from 'vitest';
import {
  wholeLineRange,
  expandSelectionRange,
  expandSelectionRanges,
  wholeLineSpansForSelections,
  type SelectionRangeLike,
} from '../lineSelection';

class FakeModel {
  readonly lines: string[];
  constructor(text: string) {
    this.lines = text.split('\n');
  }
  getLineCount(): number {
    return this.lines.length;
  }
  getLineMaxColumn(lineNumber: number): number {
    return (this.lines[lineNumber - 1] ?? '').length + 1;
  }
  getLineContent(lineNumber: number): string {
    return this.lines[lineNumber - 1] ?? '';
  }
  /** Monaco semantics for `\n` text: the text between the two positions,
   *  line breaks inside the range included, position columns exclusive. */
  getValueInRange(range: SelectionRangeLike): string {
    const parts: string[] = [];
    for (let line = range.startLineNumber; line <= range.endLineNumber; line++) {
      const content = this.getLineContent(line);
      const from = line === range.startLineNumber ? range.startColumn - 1 : 0;
      const to = line === range.endLineNumber ? range.endColumn - 1 : content.length;
      parts.push(content.slice(from, Math.max(from, to)));
    }
    return parts.join('\n');
  }
  copy(range: SelectionRangeLike): string {
    return this.getValueInRange(range);
  }
}

const TEXT = ['const a = 1;', '  const b = two;   ', '', 'const d = 4;'].join('\n');
const model = () => new FakeModel(TEXT);

const sel = (
  startLineNumber: number,
  startColumn: number,
  endLineNumber: number,
  endColumn: number,
): SelectionRangeLike => ({ startLineNumber, startColumn, endLineNumber, endColumn });

describe('wholeLineRange — the range a gutter click / triple-click produces', () => {
  it('selects a middle line from column 1 through its newline', () => {
    const m = model();
    const range = wholeLineRange(m, 2);
    expect(range).toEqual(sel(2, 1, 3, 1));
    // Copy exactness: the line, its trailing spaces and exactly one newline.
    expect(m.copy(range)).toBe('  const b = two;   \n');
  });

  it('selects the first line the same way', () => {
    const m = model();
    expect(wholeLineRange(m, 1)).toEqual(sel(1, 1, 2, 1));
    expect(m.copy(wholeLineRange(m, 1))).toBe('const a = 1;\n');
  });

  it('selects the last line to its end column, with no invented newline', () => {
    const m = model();
    const range = wholeLineRange(m, 4);
    expect(range).toEqual(sel(4, 1, 4, m.getLineMaxColumn(4)));
    expect(m.copy(range)).toBe('const d = 4;');
  });

  it('selects an empty middle line as just its newline', () => {
    const m = model();
    expect(wholeLineRange(m, 3)).toEqual(sel(3, 1, 4, 1));
    expect(m.copy(wholeLineRange(m, 3))).toBe('\n');
  });

  it('clamps out-of-range lines to the document', () => {
    const m = model();
    expect(wholeLineRange(m, 0)).toEqual(sel(1, 1, 2, 1));
    expect(wholeLineRange(m, 999)).toEqual(wholeLineRange(m, 4));
  });

  it('a single-line document selects to its max column', () => {
    const single = new FakeModel('only line');
    expect(wholeLineRange(single, 1)).toEqual(sel(1, 1, 1, 10));
    expect(single.copy(wholeLineRange(single, 1))).toBe('only line');
  });
});

describe('expandSelectionRange — Ctrl+L / Expand Selection', () => {
  it('expands a bare caret to its whole line including the newline', () => {
    const m = model();
    expect(expandSelectionRange(m, sel(2, 8, 2, 8))).toEqual(sel(2, 1, 3, 1));
    expect(expandSelectionRange(m, null, { lineNumber: 2, column: 8 })).toEqual(sel(2, 1, 3, 1));
    expect(expandSelectionRange(m, null, null)).toEqual(sel(1, 1, 2, 1));
  });

  it('expands a partial single-line selection to the whole line', () => {
    const m = model();
    const range = expandSelectionRange(m, sel(2, 5, 2, 12));
    expect(range).toEqual(sel(2, 1, 3, 1));
    expect(m.copy(range)).toBe('  const b = two;   \n');
  });

  it('expands a partial multi-line selection to whole lines at both ends', () => {
    const m = model();
    expect(expandSelectionRange(m, sel(1, 4, 2, 6))).toEqual(sel(1, 1, 3, 1));
  });

  it('grows by one more line when the selection already covers whole lines', () => {
    const m = model();
    expect(expandSelectionRange(m, sel(2, 1, 3, 1))).toEqual(sel(2, 1, 4, 1));
    expect(expandSelectionRange(m, sel(2, 1, 4, 1))).toEqual(sel(2, 1, 4, m.getLineMaxColumn(4)));
  });

  it('stops at the end of the last line instead of running past the model', () => {
    const m = model();
    expect(expandSelectionRange(m, sel(4, 3, 4, 9))).toEqual(sel(4, 1, 4, m.getLineMaxColumn(4)));
    expect(expandSelectionRange(m, sel(1, 1, 4, m.getLineMaxColumn(4)))).toEqual(
      sel(1, 1, 4, m.getLineMaxColumn(4)),
    );
  });

  it('expands a reversed selection to the same forward bounds', () => {
    const m = model();
    expect(expandSelectionRange(m, sel(2, 12, 2, 5))).toEqual(sel(2, 1, 3, 1));
  });

  it('expands every cursor and collapses duplicates', () => {
    const m = model();
    const ranges = expandSelectionRanges(m, [sel(1, 3, 1, 3), sel(4, 2, 4, 2), sel(1, 9, 1, 9)]);
    expect(ranges).toEqual([sel(1, 1, 2, 1), sel(4, 1, 4, m.getLineMaxColumn(4))]);
  });
});

describe('wholeLineSpansForSelections — which rows get the whole-line paint', () => {
  it('paints a fully covered line selected through its newline', () => {
    const m = model();
    expect(wholeLineSpansForSelections(m, [sel(2, 1, 3, 1)])).toEqual([{ startLineNumber: 2, endLineNumber: 2 }]);
  });

  it('paints a line whose text is fully selected without the newline', () => {
    const m = model();
    expect(wholeLineSpansForSelections(m, [sel(2, 1, 2, m.getLineMaxColumn(2))])).toEqual([
      { startLineNumber: 2, endLineNumber: 2 },
    ]);
  });

  it('paints an empty line when its newline is selected', () => {
    const m = model();
    expect(wholeLineSpansForSelections(m, [sel(3, 1, 4, 1)])).toEqual([{ startLineNumber: 3, endLineNumber: 3 }]);
  });

  it('does not promote a line the selection only starts part-way through', () => {
    const m = model();
    expect(wholeLineSpansForSelections(m, [sel(2, 2, 3, 1)])).toEqual([]);
    // The covered middle lines still paint; the partial first line does not.
    expect(wholeLineSpansForSelections(m, [sel(1, 3, 4, 1)])).toEqual([{ startLineNumber: 2, endLineNumber: 3 }]);
  });

  it('does not promote a line the selection ends part-way through', () => {
    const m = model();
    expect(wholeLineSpansForSelections(m, [sel(1, 1, 2, 5)])).toEqual([{ startLineNumber: 1, endLineNumber: 1 }]);
    expect(wholeLineSpansForSelections(m, [sel(2, 5, 2, 12)])).toEqual([]);
  });

  it('ending at (line, 1) covers the lines before it, not that line', () => {
    const m = model();
    expect(wholeLineSpansForSelections(m, [sel(1, 1, 3, 1)])).toEqual([{ startLineNumber: 1, endLineNumber: 2 }]);
  });

  it('paints nothing for a bare caret', () => {
    const m = model();
    expect(wholeLineSpansForSelections(m, [sel(2, 4, 2, 4)])).toEqual([]);
    expect(wholeLineSpansForSelections(m, [])).toEqual([]);
  });

  it('merges spans from multiple cursors', () => {
    const m = model();
    expect(
      wholeLineSpansForSelections(m, [sel(4, 1, 4, m.getLineMaxColumn(4)), sel(1, 1, 2, 1)]),
    ).toEqual([
      { startLineNumber: 1, endLineNumber: 1 },
      { startLineNumber: 4, endLineNumber: 4 },
    ]);
  });
});

describe('very long and wrapped lines', () => {
  const longLine = 'x'.repeat(100_000);
  const longModel = () => new FakeModel(['before', longLine, 'after'].join('\n'));

  it('a covered very long line is one span — model bounds are not viewport bounds', () => {
    const m = longModel();
    expect(m.getLineMaxColumn(2)).toBe(100_001);
    expect(wholeLineSpansForSelections(m, [sel(2, 1, 3, 1)])).toEqual([{ startLineNumber: 2, endLineNumber: 2 }]);
    // Horizontally scrolled or not, the span is the model line; Monaco's
    // isWholeLine piece is width:100% of the (scrolled) content, so the
    // visible portion paints without the selection needing viewport math.
    expect(wholeLineSpansForSelections(m, [sel(2, 1, 2, 99_999)])).toEqual([]);
  });

  it('expanding on a very long line selects all of it, copy-exact', () => {
    const m = longModel();
    const range = expandSelectionRange(m, sel(2, 50_000, 2, 50_010));
    expect(range).toEqual(sel(2, 1, 3, 1));
    expect(m.copy(range)).toBe(`${longLine}\n`);
  });

  it('a wrapped logical line stays one span (one paint piece per view segment)', () => {
    // Wrapping is a VIEW property: one model line renders as several view
    // lines, and Monaco emits the isWholeLine piece into each segment. The
    // span therefore names the single model line however it wraps.
    const m = longModel();
    const range = wholeLineRange(m, 2);
    expect(range).toEqual(sel(2, 1, 3, 1));
    expect(m.copy(range)).toBe(`${longLine}\n`);
    expect(wholeLineSpansForSelections(m, [range])).toEqual([{ startLineNumber: 2, endLineNumber: 2 }]);
  });
});
