import { describe, it, expect, beforeEach } from 'vitest';
import {
  _resetConflictDecorationsForTesting,
  buildConflictDecorations,
  fileConflictRegions,
  registerConflictEditor,
  setFileConflicts,
  unregisterConflictEditor,
  CONFLICT_LINE_NUMBER_CLASS,
  CONFLICT_MARKER_CLASS,
  CONFLICT_OURS_CLASS,
  CONFLICT_REGION_CLASS,
  CONFLICT_THEIRS_CLASS,
  type ConflictDecoration,
  type ConflictDecorationHost,
} from '../conflictDecorations';
import type { ConflictRegion } from '../../api/git';

// Mirrors backend::git::conflicts::ConflictRegion. Built field by field rather
// than cast, so a wire rename here fails the test instead of the editor.
function region(over: Partial<ConflictRegion> = {}): ConflictRegion {
  return {
    index: 0,
    start_line: 2,
    end_line: 6,
    separator_line: 4,
    base_line: null,
    ours_start_line: 3,
    ours_end_line: 3,
    theirs_start_line: 5,
    theirs_end_line: 5,
    ours_label: 'HEAD',
    theirs_label: 'feature',
    ours_text: 'OURS2',
    theirs_text: 'THEIRS2',
    base_text: null,
    ...over,
  };
}

/** A two-region file, as the backend reports one 12-line merge. */
const TWO_REGIONS: ConflictRegion[] = [
  region(),
  region({
    index: 1,
    start_line: 15,
    end_line: 19,
    separator_line: 17,
    ours_start_line: 16,
    ours_end_line: 16,
    theirs_start_line: 18,
    theirs_end_line: 18,
    ours_text: 'OURS11',
    theirs_text: 'THEIRS11',
  }),
];

interface FakeHost {
  host: ConflictDecorationHost;
  calls: Array<{ old: string[]; next: ConflictDecoration[] }>;
}

function makeHost(lineCount: number): FakeHost {
  const calls: FakeHost['calls'] = [];
  return {
    calls,
    host: {
      getModel: () => ({ getLineCount: () => lineCount }),
      deltaDecorations: (old, next) => {
        calls.push({ old, next });
        return next.map((_, i) => `d${calls.length}-${i}`);
      },
    },
  };
}

const spans = (decorations: ConflictDecoration[], className: string) =>
  decorations.filter((d) => d.options.className === className)
    .map((d) => [d.range.startLineNumber, d.range.endLineNumber]);

beforeEach(() => {
  _resetConflictDecorationsForTesting();
});

describe('buildConflictDecorations', () => {
  it('renders every band of a two-region file', () => {
    const decorations = buildConflictDecorations(TWO_REGIONS, 20);

    expect(spans(decorations, CONFLICT_REGION_CLASS)).toEqual([[2, 6], [15, 19]]);
    expect(spans(decorations, CONFLICT_OURS_CLASS)).toEqual([[3, 3], [16, 16]]);
    expect(spans(decorations, CONFLICT_THEIRS_CLASS)).toEqual([[5, 5], [18, 18]]);
    // Three markers per block: <<<<<<<, ======= and >>>>>>> (no diff3 base line).
    expect(spans(decorations, CONFLICT_MARKER_CLASS)).toEqual([[2, 2], [4, 4], [6, 6], [15, 15], [17, 17], [19, 19]]);

    const block = decorations.find((d) => d.options.className === CONFLICT_REGION_CLASS);
    expect(block?.options.lineNumberClassName).toBe(CONFLICT_LINE_NUMBER_CLASS);
    expect(block?.options.isWholeLine).toBe(true);
    expect(block?.range).toEqual({ startLineNumber: 2, startColumn: 1, endLineNumber: 6, endColumn: 1 });
  });

  it('marks the ancestor line too when the merge recorded one', () => {
    const decorations = buildConflictDecorations(
      [region({ base_line: 3, ours_start_line: 4, ours_end_line: 4, end_line: 7 })],
      20,
    );
    expect(spans(decorations, CONFLICT_MARKER_CLASS)).toEqual([[2, 2], [3, 3], [4, 4], [7, 7]]);
    expect(spans(decorations, CONFLICT_OURS_CLASS)).toEqual([[4, 4]]);
  });

  it('draws no band for an empty side', () => {
    // Ours deleted the lines: the block is ours_start(6) > ours_end(5).
    const decorations = buildConflictDecorations(
      [region({ ours_start_line: 6, ours_end_line: 5 })],
      20,
    );
    expect(spans(decorations, CONFLICT_OURS_CLASS)).toEqual([]);
    expect(spans(decorations, CONFLICT_THEIRS_CLASS)).toEqual([[5, 5]]);
    // The block and its markers are still painted - the conflict is still open.
    expect(spans(decorations, CONFLICT_REGION_CLASS)).toEqual([[2, 6]]);
  });

  it('clamps to the document so a stale region cannot paint past the end', () => {
    // The buffer is 8 lines now; the second region still claims lines 15-19.
    const decorations = buildConflictDecorations(TWO_REGIONS, 8);
    expect(spans(decorations, CONFLICT_REGION_CLASS)).toEqual([[2, 6], [8, 8]]);
    for (const decoration of decorations) {
      expect(decoration.range.startLineNumber).toBeLessThanOrEqual(8);
      expect(decoration.range.endLineNumber).toBeLessThanOrEqual(8);
    }
  });

  it('produces nothing for no regions', () => {
    expect(buildConflictDecorations([], 20)).toEqual([]);
  });
});

describe('the decoration registry', () => {
  it('paints a file when it is registered with regions already known', () => {
    setFileConflicts('f.txt', TWO_REGIONS);
    const { host, calls } = makeHost(20);

    registerConflictEditor('f.txt', host);

    expect(calls).toHaveLength(1);
    expect(spans(calls[0].next, CONFLICT_REGION_CLASS)).toEqual([[2, 6], [15, 19]]);
  });

  it('keeps a half-resolved file painted with only the regions still open', () => {
    const { host, calls } = makeHost(20);
    const last = () => calls[calls.length - 1];
    registerConflictEditor('f.txt', host);
    setFileConflicts('f.txt', TWO_REGIONS);
    expect(spans(last().next, CONFLICT_REGION_CLASS)).toEqual([[2, 6], [15, 19]]);
    const paintedIds = last().next.map((_, i) => `d${calls.length}-${i}`);

    // One region resolved: the file is STILL conflicted, so it stays painted -
    // with the second region only, and the previous ids handed back for reuse.
    expect(last().next.length).toBeGreaterThan(0);
    setFileConflicts('f.txt', [TWO_REGIONS[1]]);

    const previous = calls[calls.length - 2];
    expect(last().old).toEqual(paintedIds);
    expect(previous.next.length).toBeGreaterThan(0);
    expect(spans(last().next, CONFLICT_REGION_CLASS)).toEqual([[15, 19]]);
    expect(spans(last().next, CONFLICT_OURS_CLASS)).toEqual([[16, 16]]);
    expect(fileConflictRegions('f.txt')).toEqual([TWO_REGIONS[1]]);
  });

  it('clears the paint when the backend stops reporting the path', () => {
    const { host, calls } = makeHost(20);
    registerConflictEditor('f.txt', host);
    setFileConflicts('f.txt', TWO_REGIONS);

    setFileConflicts('f.txt', null);

    const last = calls[calls.length - 1];
    expect(last.next).toEqual([]);
    expect(last.old.length).toBeGreaterThan(0);
    expect(fileConflictRegions('f.txt')).toBeUndefined();
  });

  it('repaints on an editor that registers later', () => {
    const { host, calls } = makeHost(20);
    registerConflictEditor('f.txt', host);
    setFileConflicts('f.txt', [TWO_REGIONS[0]]);

    const second = makeHost(20);
    registerConflictEditor('f.txt', second.host);

    expect(spans(second.calls[second.calls.length - 1].next, CONFLICT_REGION_CLASS)).toEqual([[2, 6]]);
    // The first editor was not touched by the second registration.
    expect(calls).toHaveLength(2);
  });

  it('stops tracking an editor that unregisters', () => {
    const { host, calls } = makeHost(20);
    registerConflictEditor('f.txt', host);
    unregisterConflictEditor('f.txt', host);

    setFileConflicts('f.txt', TWO_REGIONS);
    expect(calls).toHaveLength(1);
    // …but the regions are still recorded, so a fresh editor for the same file
    // picks them up.
    expect(fileConflictRegions('f.txt')).toEqual(TWO_REGIONS);
  });
});