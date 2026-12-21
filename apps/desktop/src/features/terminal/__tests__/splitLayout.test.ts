// The split tree - the pure model behind TerminalSplitView.
//
// The interesting properties are all invariants that a mutator can break if it
// is careless: a malformed tree makes react-resizable-panels throw, a duplicate
// pane id makes focus and close ambiguous, and a group whose `sizes` do not sum
// to 100 renders a layout that does not fill the dock.
import { describe, it, expect, beforeEach, vi } from 'vitest';
import {
  MAX_TERMINAL_PANES,
  PRIMARY_PANE_ID,
  clearStoredLayout,
  closePane,
  coerceNode,
  collectPanes,
  collectSplits,
  findPanePath,
  getPane,
  hasPane,
  leaf,
  loadLayout,
  normalizeLayout,
  normalizeSizes,
  paneCount,
  saveLayout,
  setSizesAtPath,
  splitOf,
  splitPane,
  type TerminalNode,
} from '../splitLayout';

const tree = (): TerminalNode => leaf(PRIMARY_PANE_ID);

beforeEach(() => {
  localStorage.clear();
  clearStoredLayout();
});

describe('invariants', () => {
  it('starts as a single primary leaf', () => {
    expect(collectPanes(tree())).toEqual([PRIMARY_PANE_ID]);
    expect(paneCount(tree())).toBe(1);
    expect(collectSplits(tree())).toHaveLength(0);
  });

  it('every group sums to 100 and has one size per child', () => {
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, 'a', 'col', 'b');
    t = splitPane(t, PRIMARY_PANE_ID, 'row', 'c');
    for (const { node } of collectSplits(t)) {
      expect(node.sizes).toHaveLength(node.children.length);
      const sum = node.sizes.reduce((x, y) => x + y, 0);
      expect(sum).toBeCloseTo(100, 6);
      expect(node.children.length).toBeGreaterThanOrEqual(2);
    }
  });

  it('no pane id appears twice', () => {
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, 'a', 'col', 'b');
    const ids = collectPanes(t);
    expect(new Set(ids).size).toBe(ids.length);
  });
});

describe('splitPane', () => {
  it('repeated splits in one direction build ONE row, not a nest of groups', () => {
    // The real flow: split the FOCUSED pane, which becomes the new focus, so
    // each split follows the previous one and the row grows left to right.
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, 'a', 'row', 'b');
    t = splitPane(t, 'b', 'row', 'c');
    expect(collectSplits(t)).toHaveLength(1);
    expect(collectPanes(t)).toEqual([PRIMARY_PANE_ID, 'a', 'b', 'c']);
  });

  it('inserts the newcomer immediately after its target', () => {
    // Splitting the PRIMARY every time inserts next to the primary, so later
    // panes end up to its right in reverse order. That is the documented rule
    // ("after the target"), not an accident.
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, PRIMARY_PANE_ID, 'row', 'b');
    expect(collectPanes(t)).toEqual([PRIMARY_PANE_ID, 'b', 'a']);
  });

  it('a split in a DIFFERENT direction nests', () => {
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, 'a', 'col', 'b');
    // Two groups: the outer row, and a column nested under child 1.
    expect(collectSplits(t)).toHaveLength(2);
    expect(collectPanes(t)).toEqual([PRIMARY_PANE_ID, 'a', 'b']);
    expect(findPanePath(t, 'b')).toEqual([1, 1]);
  });

  it('halves the target share so the rest of the layout does not jump', () => {
    const t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    const group = collectSplits(t)[0].node;
    expect(group.sizes).toEqual([50, 50]);
    // A third pane in the same group takes half of the target's share again.
    const grown = splitPane(t, PRIMARY_PANE_ID, 'row', 'b');
    const sizes = collectSplits(grown)[0].node.sizes;
    expect(sizes[0]).toBeCloseTo(25, 6);
    expect(sizes[1]).toBeCloseTo(25, 6);
    expect(sizes[2]).toBeCloseTo(50, 6);
  });

  it('no-ops for an unknown target, a duplicate id, and the pane cap', () => {
    const base = tree();
    expect(splitPane(base, 'nope', 'row', 'a')).toBe(base);
    expect(splitPane(base, PRIMARY_PANE_ID, 'row', PRIMARY_PANE_ID)).toBe(base);

    let t = base;
    for (let i = 0; i < MAX_TERMINAL_PANES - 1; i++) t = splitPane(t, PRIMARY_PANE_ID, 'row', `p${i}`);
    expect(paneCount(t)).toBe(MAX_TERMINAL_PANES);
    const atCap = splitPane(t, PRIMARY_PANE_ID, 'row', 'overflow');
    expect(atCap).toBe(t);
    expect(paneCount(atCap)).toBe(MAX_TERMINAL_PANES);
  });
});

describe('closePane', () => {
  it('never closes the primary pane', () => {
    const t = tree();
    expect(closePane(t, PRIMARY_PANE_ID)).toBe(t);
  });

  it('collapses a group that drops below two children', () => {
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = closePane(t, 'a');
    expect(paneCount(t)).toBe(1);
    expect(collectSplits(t)).toHaveLength(0);
    expect(collectPanes(t)).toEqual([PRIMARY_PANE_ID]);
  });

  it('rebalances the survivors so the group still fills the dock', () => {
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, PRIMARY_PANE_ID, 'row', 'b');
    t = closePane(t, 'a');
    const group = collectSplits(t)[0].node;
    expect(group.children).toHaveLength(2);
    expect(group.sizes.reduce((x, y) => x + y, 0)).toBeCloseTo(100, 6);
  });

  it('is a no-op for an unknown pane or the last leaf', () => {
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    expect(closePane(t, 'ghost')).toBe(t);
    t = closePane(t, 'a');
    expect(closePane(t, 'a')).toBe(t);
  });
});

describe('setSizesAtPath', () => {
  it('records a drag on the addressed group only', () => {
    // `row[ primary, col[ a, b ] ]` — the root group is at path [], the nested
    // column at [1]. A drag on the column must leave the row alone.
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, 'a', 'col', 'b');
    const next = setSizesAtPath(t, [1], [70, 30]);
    expect(collectSplits(next)[1].node.sizes).toEqual([70, 30]);
    // The root group keeps the shares the split gave it.
    expect(collectSplits(next)[0].node.sizes).toEqual([50, 50]);
  });

  it('an empty path addresses the ROOT group, which is what a drag on the outer seam sends', () => {
    const t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    const next = setSizesAtPath(t, [], [70, 30]);
    if (next.kind === 'split') expect(next.sizes).toEqual([70, 30]);
    expect(collectSplits(next)).toHaveLength(1);
  });

  it('reaches a group two levels down without touching either ancestor', () => {
    // Regression: an earlier version applied the sizes at every level it
    // walked through, so a drag inside a nested group also resized the groups
    // above it - and a drag on the outer seam did nothing at all.
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, 'a', 'col', 'b');
    t = splitPane(t, 'b', 'row', 'c');
    const before = collectSplits(t).map((s) => [...s.node.sizes]);
    const next = setSizesAtPath(t, [1, 1], [80, 20]);
    const after = collectSplits(next).map((s) => [...s.node.sizes]);
    expect(after[2]).toEqual([80, 20]);
    expect(after[0]).toEqual(before[0]);
    expect(after[1]).toEqual(before[1]);
  });

  it('ignores an unknown path and a size array that does not match the children', () => {
    const t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    expect(setSizesAtPath(t, [9], [50, 50])).toBe(t);
    expect(setSizesAtPath(t, [], [50, 50, 50])).toBe(t);
    // A path that lands on a leaf has no group to resize.
    expect(setSizesAtPath(t, [0], [50, 50])).toBe(t);
  });

  it('rejects a non-positive or non-finite size rather than poisoning the group', () => {
    const t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    expect(setSizesAtPath(t, [], [Number.NaN, 50])).toBe(t);
    expect(setSizesAtPath(t, [], [0, 100])).toBe(t);
  });
});

describe('normalizeSizes', () => {
  it('rescales an otherwise-valid array back to 100', () => {
    expect(normalizeSizes([30, 30], 2)).toEqual([50, 50]);
  });

  it('degrades a bad array to equal shares rather than failing', () => {
    expect(normalizeSizes([10], 3)).toEqual([100 / 3, 100 / 3, 100 / 3]);
    expect(normalizeSizes([-1, 5], 2)).toEqual([50, 50]);
    expect(normalizeSizes([Number.POSITIVE_INFINITY, 1], 2)).toEqual([50, 50]);
  });

  it('absorbs the rounding residue so the sum is exact', () => {
    const sizes = normalizeSizes([1, 1, 1], 3);
    expect(sizes.reduce((a, b) => a + b, 0)).toBe(100);
  });
});

describe('coerceNode', () => {
  it('rejects a duplicate pane id rather than rendering a broken tree', () => {
    expect(coerceNode({ kind: 'split', direction: 'row', sizes: [50, 50], children: [leaf('a'), leaf('a')] })).toBeNull();
  });

  it('rejects a one-child group and anything that is not a node', () => {
    expect(coerceNode({ kind: 'split', direction: 'row', sizes: [100], children: [leaf('a')] })).toBeNull();
    expect(coerceNode(null)).toBeNull();
    expect(coerceNode('nope')).toBeNull();
    expect(coerceNode({ kind: 'leaf' })).toBeNull();
  });

  it('repairs a missing sizes array with equal shares', () => {
    const node = coerceNode({ kind: 'split', direction: 'col', children: [leaf('a'), leaf('b')] });
    expect(node?.kind).toBe('split');
    if (node?.kind === 'split') {
      expect(node.direction).toBe('col');
      expect(node.sizes[0]).toBeCloseTo(50, 6);
    }
  });
});

describe('normalizeLayout', () => {
  it('drops leaves the store no longer has and keeps the primary', () => {
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, 'a', 'col', 'b');
    const pruned = normalizeLayout(t, []);
    expect(collectPanes(pruned)).toEqual([PRIMARY_PANE_ID]);
  });

  it('keeps the leaves the store still has', () => {
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, PRIMARY_PANE_ID, 'row', 'b');
    expect(collectPanes(normalizeLayout(t, ['a']))).toEqual([PRIMARY_PANE_ID, 'a']);
  });
});

describe('persistence', () => {
  it('round-trips a tree, including directions and sizes', () => {
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, 'a', 'col', 'b');
    saveLayout(t);

    const loaded = loadLayout(['a', 'b']);
    expect(collectPanes(loaded)).toEqual([PRIMARY_PANE_ID, 'a', 'b']);
    expect(collectSplits(loaded)).toHaveLength(2);
    expect(collectSplits(loaded).map((s) => s.node.direction).sort()).toEqual(['col', 'row']);
  });

  it('drops a stored leaf the store does not know about', () => {
    let t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    t = splitPane(t, PRIMARY_PANE_ID, 'row', 'gone');
    saveLayout(t);
    expect(collectPanes(loadLayout(['a']))).toEqual([PRIMARY_PANE_ID, 'a']);
  });

  it('falls back to a bare primary leaf on junk, a version bump, or a quota throw', () => {
    expect(collectPanes(loadLayout([]))).toEqual([PRIMARY_PANE_ID]);

    saveLayout(splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a'));
    const stored = localStorage.getItem('haru:terminal-split-layout')!;
    const bumped = JSON.parse(stored);
    bumped.version = 99;
    localStorage.setItem('haru:terminal-split-layout', JSON.stringify(bumped));
    expect(collectPanes(loadLayout(['a']))).toEqual([PRIMARY_PANE_ID]);

    localStorage.setItem('haru:terminal-split-layout', '{not json');
    expect(collectPanes(loadLayout(['a']))).toEqual([PRIMARY_PANE_ID]);

    // Quota / private-mode: the layout is still correct in memory.
    const setItem = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('QuotaExceededError');
    });
    expect(() => saveLayout(splitOf('row', [leaf(PRIMARY_PANE_ID), leaf('a')]))).not.toThrow();
    setItem.mockRestore();
  });

  it('clearStoredLayout forgets it', () => {
    saveLayout(splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a'));
    clearStoredLayout();
    expect(collectPanes(loadLayout(['a']))).toEqual([PRIMARY_PANE_ID]);
  });
});

describe('queries', () => {
  it('hasPane and findPanePath agree with collectPanes', () => {
    const t = splitPane(tree(), PRIMARY_PANE_ID, 'row', 'a');
    expect(hasPane(t, 'a')).toBe(true);
    expect(hasPane(t, 'ghost')).toBe(false);
    expect(findPanePath(t, 'ghost')).toBeNull();
    expect(getPane(t, 'ghost')).toBeNull();
  });
});
