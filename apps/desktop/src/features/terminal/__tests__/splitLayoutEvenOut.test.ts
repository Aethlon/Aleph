// "Even out the panes" - the focused-GROUP equaliser.
//
// This is a separate file from `splitLayout.test.ts` because it is a different
// claim. `rebalance` makes every group in the tree equal; `evenOutGroup` makes
// ONE group equal and leaves the rest exactly where the user dragged them. The
// distinction is invisible in a flat layout and obvious the moment a pane is
// split in the other direction, so it needs its own assertions.
import { describe, it, expect, beforeEach } from 'vitest';
import {
  MAX_TERMINAL_PANES,
  PRIMARY_PANE_ID,
  collectPanes,
  evenOutGroup,
  groupPathForPane,
  leaf,
  paneCount,
  setSizesAtPath,
  splitPane,
  type TerminalNode,
  type TerminalSplit,
} from '../splitLayout';

/**
 * A layout with a row above a nested column, all inside the four-pane cap:
 *
 *   row[ primary, col[ a, row[ b, c ] ] ]      sizes 25 / 75, then 30 / 70
 *
 * Three groups, so "which group did it touch" is actually observable.
 */
function nested(): TerminalNode {
  let tree = splitPane(leaf(PRIMARY_PANE_ID), PRIMARY_PANE_ID, 'row', 'a');
  tree = splitPane(tree, 'a', 'col', 'b');
  tree = splitPane(tree, 'b', 'row', 'c');
  tree = setSizesAtPath(tree, [0], [25, 75]);
  tree = setSizesAtPath(tree, [1], [30, 70]);
  tree = setSizesAtPath(tree, [1, 1], [70, 30]);
  return tree;
}

function groups(tree: TerminalNode): TerminalSplit[] {
  const out: TerminalSplit[] = [];
  const walk = (node: TerminalNode) => {
    if (node.kind === 'leaf') return;
    out.push(node);
    node.children.forEach(walk);
  };
  walk(tree);
  return out;
}

const shares = (group: TerminalSplit) => group.sizes.map((s) => Math.round(s * 100) / 100);

beforeEach(() => {
  localStorage.clear();
});

describe('groupPathForPane', () => {
  it('returns the index path of the group that directly holds the pane', () => {
    // The root group is at [], so a pane that is a direct child of it answers
    // with the empty path - not with a child index.
    expect(groupPathForPane(nested(), PRIMARY_PANE_ID)).toEqual([]);
    expect(groupPathForPane(nested(), 'a')).toEqual([1]);
    expect(groupPathForPane(nested(), 'b')).toEqual([1, 1]);
  });

  it('is null for the root leaf, which belongs to no group', () => {
    expect(groupPathForPane(leaf(PRIMARY_PANE_ID), PRIMARY_PANE_ID)).toBeNull();
  });

  it('is null for a pane that is not in the tree', () => {
    expect(groupPathForPane(nested(), 'ghost')).toBeNull();
  });
});

describe('evenOutGroup', () => {
  it('equalises the group the pane is in and leaves other groups alone', () => {
    const before = groups(nested());
    const after = groups(evenOutGroup(nested(), 'b'));
    // The outer row and the column both keep the drag the user made.
    expect(shares(after[0])).toEqual(shares(before[0]));
    expect(shares(after[1])).toEqual(shares(before[1]));
    // Only the innermost row of `b` and `c` becomes 50/50.
    expect(after[2].sizes[0]).toBeCloseTo(50, 6);
    expect(after[2].sizes[1]).toBeCloseTo(50, 6);
  });

  it('equalises the row when a pane in the row is the target', () => {
    const after = groups(evenOutGroup(nested(), PRIMARY_PANE_ID));
    expect(after[0].sizes).toEqual([50, 50]);
    // The nested groups are untouched.
    expect(shares(after[1])).toEqual([30, 70]);
    expect(shares(after[2])).toEqual([70, 30]);
  });

  it('keeps the sum at exactly 100 after equalising', () => {
    const after = groups(evenOutGroup(nested(), 'c'));
    for (const group of after) {
      expect(group.sizes.reduce((x, y) => x + y, 0)).toBeCloseTo(100, 6);
      expect(group.sizes).toHaveLength(group.children.length);
    }
  });

  it('does not change the number of panes, or their identity', () => {
    const tree = nested();
    const after = evenOutGroup(tree, 'b');
    expect(paneCount(after)).toBe(paneCount(tree));
    expect(paneCount(after)).toBe(4);
    expect(collectPanes(after)).toEqual(collectPanes(tree));
  });

  it('is already idempotent: evening out twice changes nothing', () => {
    const once = evenOutGroup(nested(), 'b');
    expect(evenOutGroup(once, 'b')).toBe(once);
  });

  it('falls back to a whole-tree rebalance for a pane that is not present', () => {
    // Silent no-op would be the alternative, and a button that does nothing is
    // worse than one that does the obvious thing.
    const after = groups(evenOutGroup(nested(), 'ghost'));
    expect(shares(after[0])).toEqual([50, 50]);
    expect(shares(after[1])).toEqual([50, 50]);
    expect(shares(after[2])).toEqual([50, 50]);
  });

  it('equalises a flat row of panes, which is the common case', () => {
    let tree = splitPane(leaf(PRIMARY_PANE_ID), PRIMARY_PANE_ID, 'row', 'a');
    tree = splitPane(tree, 'a', 'row', 'b');
    tree = setSizesAtPath(tree, [0], [60, 20, 20]);
    const after = evenOutGroup(tree, 'a');
    expect(after.kind).toBe('split');
    if (after.kind === 'split') {
      expect(after.sizes[0]).toBeCloseTo(100 / 3, 6);
      expect(after.sizes[1]).toBeCloseTo(100 / 3, 6);
      expect(after.sizes[2]).toBeCloseTo(100 / 3, 6);
    }
  });

  it('works on a full four-pane dock without breaking the cap', () => {
    let tree: TerminalNode = leaf(PRIMARY_PANE_ID);
    for (let i = 0; i < MAX_TERMINAL_PANES - 1; i++) {
      tree = splitPane(tree, PRIMARY_PANE_ID, 'row', `p${i}`);
    }
    tree = setSizesAtPath(tree, [0], [40, 20, 20, 20]);
    const after = evenOutGroup(tree, 'p0');
    expect(paneCount(after)).toBe(MAX_TERMINAL_PANES);
    expect(after.kind === 'split' && after.sizes.every((s) => Math.abs(s - 25) < 0.01)).toBe(true);
  });
});
