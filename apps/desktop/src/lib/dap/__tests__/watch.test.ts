import { describe, it, expect } from 'vitest';
import {
  addWatch,
  applyWatchEvaluations,
  editWatch,
  findWatchByExpression,
  findWatchRow,
  markWatchesUnavailable,
  moveWatch,
  normalizeWatchExpression,
  removeWatch,
  type DebugWatchRow,
} from '../watch';

function row(id: string, expression: string, extra: Partial<DebugWatchRow> = {}): DebugWatchRow {
  return { id, expression, revision: 0, ...extra };
}

describe('watch - normalisation and lookup', () => {
  it('trims the expression and never stores an empty one', () => {
    expect(normalizeWatchExpression('  a + b \n')).toBe('a + b');
    const out = addWatch([], '   ', 'w1');
    expect(out.added).toBe(false);
    expect(out.id).toBe('');
    expect(out.rows).toEqual([]);
  });

  it('finds a row by id and by expression', () => {
    const rows = [row('w1', 'a'), row('w2', 'b')];
    expect(findWatchRow(rows, 'w2')?.expression).toBe('b');
    expect(findWatchByExpression(rows, ' a ')?.id).toBe('w1');
    expect(findWatchRow(rows, 'nope')).toBeUndefined();
  });
});

describe('watch - add', () => {
  it('appends with a stable id and revision 0', () => {
    const out = addWatch([], 'total', 'w1');
    expect(out.added).toBe(true);
    expect(out.rows).toEqual([{ id: 'w1', expression: 'total', revision: 0 }]);
  });

  it('a duplicate expression refreshes the existing row instead of stacking', () => {
    const first = addWatch([], 'total', 'w1');
    const second = addWatch(first.rows, ' total ', 'w2');
    expect(second.added).toBe(false);
    expect(second.id).toBe('w1');
    expect(second.rows).toHaveLength(1);
    expect(second.rows[0].id).toBe('w1');
  });

  it('re-adding drops the stale result rather than keeping it', () => {
    const evaluated = applyWatchEvaluations(
      addWatch([], 'total', 'w1').rows,
      [{ id: 'w1', result: '41' }],
      7,
      1000,
    );
    expect(evaluated[0].result).toBe('41');

    const again = addWatch(evaluated, 'total', 'w9');
    expect(again.rows[0].result).toBeUndefined();
    expect(again.rows[0].error).toBeUndefined();
    expect(again.rows[0].evaluatedAt).toBeUndefined();
  });

  it('never mutates the input array', () => {
    const rows = [row('w1', 'a')];
    const snapshot = JSON.stringify(rows);
    addWatch(rows, 'b', 'w2');
    removeWatch(rows, 'w1');
    expect(JSON.stringify(rows)).toBe(snapshot);
  });
});

describe('watch - remove', () => {
  it('removes by id and is a no-op for an unknown id', () => {
    const rows = [row('w1', 'a'), row('w2', 'b')];
    expect(removeWatch(rows, 'w1').map((r) => r.id)).toEqual(['w2']);
    expect(removeWatch(rows, 'zz')).toHaveLength(2);
  });
});

describe('watch - edit', () => {
  const base = [row('w1', 'a'), row('w2', 'b')];

  it('refuses an empty expression and leaves the list alone', () => {
    const out = editWatch(base, 'w1', '   ');
    expect(out.refusal).toBe('empty');
    expect(out.rows.map((r) => r.expression)).toEqual(['a', 'b']);
  });

  it('refuses an unknown id', () => {
    const out = editWatch(base, 'nope', 'c');
    expect(out.refusal).toBe('not-found');
  });

  it('keeps the row id and invalidates the previous result', () => {
    const evaluated = applyWatchEvaluations(base, [{ id: 'w1', result: '1' }], 3, 10);
    const out = editWatch(evaluated, 'w1', 'c');
    expect(out.refusal).toBeNull();
    const edited = findWatchRow(out.rows, 'w1')!;
    expect(edited.expression).toBe('c');
    expect(edited.id).toBe('w1');
    expect(edited.result).toBeUndefined();
    expect(edited.evaluatedAt).toBeUndefined();
  });

  it('refuses an edit that would duplicate another row', () => {
    const out = editWatch(base, 'w1', 'b');
    expect(out.refusal).toBe('not-found');
    expect(out.rows.map((r) => r.expression)).toEqual(['a', 'b']);
  });

  it('an edit to the same text is accepted but does not churn the row', () => {
    const out = editWatch(base, 'w1', ' a ');
    expect(out.refusal).toBeNull();
    expect(out.rows[0]).toBe(base[0]);
  });
});

describe('watch - move', () => {
  it('reorders', () => {
    const rows = [row('a', 'x'), row('b', 'y'), row('c', 'z')];
    expect(moveWatch(rows, 0, 2).map((r) => r.id)).toEqual(['b', 'c', 'a']);
  });

  it('clamps out-of-range targets and ignores a bad source', () => {
    const rows = [row('a', 'x'), row('b', 'y')];
    expect(moveWatch(rows, 0, 99).map((r) => r.id)).toEqual(['b', 'a']);
    expect(moveWatch(rows, 5, 0).map((r) => r.id)).toEqual(['a', 'b']);
    expect(moveWatch(rows, -1, 0).map((r) => r.id)).toEqual(['a', 'b']);
  });
});

describe('watch - applyWatchEvaluations', () => {
  const rows = [row('w1', 'a'), row('w2', 'b')];

  it('stamps the frame, the time and a bumped revision', () => {
    const out = applyWatchEvaluations(rows, [{ id: 'w1', result: '42' }], 11, 1234);
    expect(out[0]).toMatchObject({ result: '42', frameId: 11, evaluatedAt: 1234, revision: 1 });
    expect(out[0].error).toBeUndefined();
    // Untouched row keeps its identity so the UI does not re-render it.
    expect(out[1]).toBe(rows[1]);
  });

  it('records an error without a result', () => {
    const out = applyWatchEvaluations(rows, [{ id: 'w2', error: 'NameError: x' }], 11, 5);
    expect(out[1]).toMatchObject({ result: undefined, error: 'NameError: x', revision: 1 });
  });

  it('carries the duration and truncation marker', () => {
    const out = applyWatchEvaluations(
      rows,
      [{ id: 'w1', result: 'aa…', durationMs: 12, truncated: true }],
      11,
      5,
    );
    expect(out[0].durationMs).toBe(12);
    expect(out[0].truncated).toBe(true);
  });

  it('ignores replies for ids that are no longer watched', () => {
    const out = applyWatchEvaluations(rows, [{ id: 'gone', result: 'x' }], 11, 5);
    expect(out).toEqual(rows);
  });

  it('an empty reply list returns the same rows', () => {
    expect(applyWatchEvaluations(rows, [], 11, 5)).toEqual(rows);
  });
});

describe('watch - markWatchesUnavailable', () => {
  it('clears the result and explains why', () => {
    const rows = applyWatchEvaluations(
      [row('w1', 'a')],
      [{ id: 'w1', result: '99' }],
      1,
      1,
    );
    const out = markWatchesUnavailable(rows, 'not paused');
    expect(out[0]).toMatchObject({ result: undefined, error: 'not paused', evaluatedAt: undefined });
  });
});
