// The dock command palette - which rows exist, how they rank, and what Enter
// does.
//
// The filtering is the whole feature: an action list that only matches whole
// words is useless for "split right", and one that reorders as you type moves
// the row you were about to press. Both are asserted here, on the model, with no
// DOM.
import { describe, it, expect } from 'vitest';
import {
  MAX_PALETTE_ROWS,
  PALETTE_GROUP_LABELS,
  actionableIndex,
  buildPaletteActions,
  clampPaletteResults,
  filterPalette,
  groupRank,
  moveSelection,
  scoreAction,
  type PaletteAction,
  type PaletteContext,
} from '../commandPalette';

const context = (over: Partial<PaletteContext> = {}): PaletteContext => ({
  paneCount: 1,
  focusPane: 'primary',
  runningTasks: [],
  profiles: [],
  ...over,
});

const ids = (actions: PaletteAction[]) => actions.map((a) => a.id);
const find = (actions: PaletteAction[], id: string) => actions.find((a) => a.id === id)!;

describe('buildPaletteActions', () => {
  it('offers the terminal actions with nothing split', () => {
    const actions = buildPaletteActions(context());
    expect(ids(actions)).toEqual(
      expect.arrayContaining(['pane.split-right', 'pane.split-down', 'terminal.new', 'terminal.clear']),
    );
  });

  it('disables the pane-only actions on a single-pane dock, with a reason', () => {
    const actions = buildPaletteActions(context());
    for (const id of ['pane.even-out', 'pane.close', 'pane.close-all', 'pane.focus']) {
      const action = find(actions, id);
      expect(action.enabled).toBe(false);
      // A reason is required: a greyed row with no explanation is a bug report.
      expect(action.disabledReason).toBeTruthy();
    }
  });

  it('enables them once the dock is split', () => {
    const actions = buildPaletteActions(context({ paneCount: 3, focusPane: 'tsplit-a' }));
    for (const id of ['pane.even-out', 'pane.close', 'pane.close-all', 'pane.focus']) {
      expect(find(actions, id).enabled).toBe(true);
    }
  });

  it('refuses a fifth pane and says why', () => {
    const actions = buildPaletteActions(context({ paneCount: 4 }));
    for (const id of ['pane.split-right', 'pane.split-down']) {
      const action = find(actions, id);
      expect(action.enabled).toBe(false);
      expect(action.disabledReason).toMatch(/four-pane limit/);
    }
  });

  it('names the focused pane on the even-out and close rows', () => {
    const actions = buildPaletteActions(context({ paneCount: 2, focusPane: 'tsplit-b' }));
    expect(find(actions, 'pane.even-out').detail).toContain('tsplit-b');
    expect(find(actions, 'pane.close').detail).toBe('tsplit-b');
  });

  it('adds one stop row per running task, keyed by the task key', () => {
    const actions = buildPaletteActions(
      context({
        runningTasks: [
          { key: 'terminal:pty-1', label: 'pwsh', killable: true },
          { key: 'command:91', label: 'npm run dev', killable: false },
        ],
      }),
    );
    const kill = actions.filter((a) => a.id.startsWith('task.kill:'));
    expect(ids(kill)).toEqual(['task.kill:terminal:pty-1', 'task.kill:command:91']);
    // A task with no kill handle shows greyed rather than vanishing.
    expect(find(actions, 'task.kill:command:91').enabled).toBe(false);
  });

  it('adds a run row per env profile, carrying the command as the detail', () => {
    const actions = buildPaletteActions(
      context({ profiles: [{ id: 'validator:cargo', name: 'Rust — cargo check', command: 'cargo check' }] }),
    );
    const run = find(actions, 'run.profile:validator:cargo');
    expect(run.label).toBe('Run Rust — cargo check');
    expect(run.detail).toBe('cargo check');
  });

  it('labels every group it uses', () => {
    const actions = buildPaletteActions(
      context({
        paneCount: 2,
        runningTasks: [{ key: 'terminal:p', label: 'p', killable: true }],
        profiles: [{ id: 'x', name: 'x', command: 'x' }],
      }),
    );
    const groups = new Set(actions.map((a) => a.group));
    for (const group of groups) expect(PALETTE_GROUP_LABELS[group]).toBeTruthy();
    // Pane actions come before task actions, so the list reads top-down.
    expect(groupRank('pane')).toBeLessThan(groupRank('task'));
    expect(groupRank('run')).toBeGreaterThan(groupRank('task'));
  });
});

describe('filterPalette', () => {
  const actions = buildPaletteActions(context({ paneCount: 2, focusPane: 'primary' }));

  it('returns everything for an empty query, in the caller’s order', () => {
    expect(ids(filterPalette(actions, ''))).toEqual(ids(actions));
    expect(ids(filterPalette(actions, '   '))).toEqual(ids(actions));
  });

  it('matches a fragment from the middle of a sentence', () => {
    const hits = ids(filterPalette(actions, 'even out'));
    expect(hits).toContain('pane.even-out');
    expect(hits).toContain('pane.even-out-all');
  });

  it('prefers the focused group over the whole dock when both match "even out"', () => {
    const hits = filterPalette(actions, 'even out');
    // Identical score, so the declared order decides - and the focused group is
    // declared first on purpose.
    expect(hits[0].id).toBe('pane.even-out');
    expect(hits[1].id).toBe('pane.even-out-all');
  });

  it('finds an action by a keyword the label never says', () => {
    expect(ids(filterPalette(actions, 'cls'))).toContain('terminal.clear');
    expect(ids(filterPalette(actions, 'rebalance'))).toContain('pane.even-out');
    expect(ids(filterPalette(actions, 'grep'))).toContain('terminal.search');
  });

  it('matches a subsequence of scattered characters', () => {
    // "spt" ? "Split the pane to the right"
    expect(ids(filterPalette(actions, 'spt'))).toContain('pane.split-right');
  });

  it('is case insensitive', () => {
    expect(ids(filterPalette(actions, 'EVEN OUT'))).toEqual(ids(filterPalette(actions, 'even out')));
  });

  it('returns nothing for a query that matches nothing, and says so with an empty list', () => {
    expect(filterPalette(actions, 'zzzzqqq')).toEqual([]);
  });

  it('never reorders on a tie, so a row does not move under the cursor', () => {
    const tied = buildPaletteActions(context());
    const first = ids(filterPalette(tied, 'terminal'));
    const second = ids(filterPalette(tied, 'terminal'));
    expect(second).toEqual(first);
  });

  it('keeps disabled rows in the results, greyed, so the user learns why', () => {
    const single = buildPaletteActions(context());
    const hits = filterPalette(single, 'close this pane');
    expect(hits.map((h) => h.id)).toContain('pane.close');
    expect(find(hits, 'pane.close').enabled).toBe(false);
  });
});

describe('scoreAction', () => {
  const action: PaletteAction = {
    id: 'a',
    label: 'Split the pane to the right',
    group: 'pane',
    icon: 'split-right',
    keywords: ['split', 'right', 'column'],
  };

  it('is zero for an empty query, which sorts below every real match', () => {
    expect(scoreAction(action, '')).toBe(0);
    expect(scoreAction(action, '  ')).toBe(0);
  });

  it('scores an exact keyword above a partial label match', () => {
    // The user typed the word the command is filed under, so that is the answer
    // they meant - even though the label is a longer, more descriptive sentence.
    const keyword = scoreAction(action, 'column') ?? 0;
    const label = scoreAction(action, 'split the pane') ?? 0;
    expect(keyword).toBeGreaterThan(label);
  });

  it('scores an exact label above a scattered subsequence', () => {
    expect(scoreAction(action, 'Split the pane to the right')).toBeGreaterThan(
      scoreAction(action, 'spt') ?? 0,
    );
  });

  it('scores a keyword that IS the query above a label match', () => {
    const withKeyword = scoreAction(action, 'column') ?? 0;
    const labelOnly = scoreAction(action, 'pane') ?? 0;
    expect(withKeyword).toBeGreaterThan(labelOnly);
  });

  it('returns null when the query is not a subsequence of label or keywords', () => {
    expect(scoreAction(action, 'zzz')).toBeNull();
  });
});

describe('clampPaletteResults', () => {
  it('caps the rows so a huge task list cannot build a thousand buttons', () => {
    const many = Array.from({ length: MAX_PALETTE_ROWS + 25 }, (_, i) => ({
      id: `t${i}`,
      label: `Task ${i}`,
      group: 'task' as const,
      icon: 'kill' as const,
    }));
    expect(clampPaletteResults(many)).toHaveLength(MAX_PALETTE_ROWS);
    expect(clampPaletteResults(many)[0].id).toBe('t0');
  });
});

describe('moveSelection', () => {
  it('moves and wraps in both directions', () => {
    expect(moveSelection(0, 1, 3)).toBe(1);
    expect(moveSelection(2, 1, 3)).toBe(0);
    expect(moveSelection(0, -1, 3)).toBe(2);
    expect(moveSelection(1, -1, 3)).toBe(0);
  });

  it('lands sensibly from an out-of-range selection', () => {
    expect(moveSelection(-1, 1, 3)).toBe(0);
    expect(moveSelection(-1, -1, 3)).toBe(2);
    expect(moveSelection(9, 1, 3)).toBe(1);
  });

  it('is 0 for an empty list rather than NaN', () => {
    expect(moveSelection(0, 1, 0)).toBe(0);
    expect(moveSelection(3, -1, 0)).toBe(0);
  });
});

describe('actionableIndex', () => {
  const on = (id: string, enabled?: boolean): PaletteAction => ({
    id,
    label: id,
    group: 'pane',
    icon: 'new',
    enabled,
  });

  it('runs the selected row when it is enabled', () => {
    expect(actionableIndex([on('a'), on('b')], 1)).toBe(1);
    // `enabled` absent means enabled - only an explicit false disables.
    expect(actionableIndex([on('a'), on('b')], 0)).toBe(0);
  });

  it('skips forward to the first enabled row when the selection is disabled', () => {
    expect(actionableIndex([on('a', false), on('b'), on('c', false)], 0)).toBe(1);
  });

  it('runs nothing when everything is disabled - Enter must not guess', () => {
    expect(actionableIndex([on('a', false), on('b', false)], 0)).toBe(-1);
    expect(actionableIndex([], 0)).toBeNull();
  });

  it('handles a selection past the end of a list the query just narrowed', () => {
    expect(actionableIndex([on('a', false), on('b', false)], 7)).toBe(-1);
  });
});
