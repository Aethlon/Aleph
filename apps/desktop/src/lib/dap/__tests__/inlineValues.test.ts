import { describe, it, expect } from 'vitest';
import {
  clipInlineValue,
  findIdentifierSpans,
  findInlineValue,
  inlineValuesOnLine,
  mapInlineValues,
  normalizeInlineRange,
  sameFrame,
  type InlineCandidate,
} from '../inlineValues';

function cand(partial: Partial<InlineCandidate> & { name: string }): InlineCandidate {
  return { value: '0', variablesReference: 1, depth: 0, ...partial };
}

const SOURCE = [
  'def compute(n):', // 0
  '    total = 0', // 1  <- declaration
  '    for i in range(n):', // 2
  '        total += i', // 3
  '    label = f"{total} items"', // 4
  '    return total', // 5
];

describe('inlineValues - findIdentifierSpans', () => {
  it('finds every bare occurrence', () => {
    expect(findIdentifierSpans('print(total, total)', 'total')).toEqual([6, 13]);
  });

  it('does not match inside a longer identifier', () => {
    expect(findIdentifierSpans('totally = 1; print(total)', 'total')).toEqual([19]);
  });

  it('does not match a member access on either side', () => {
    expect(findIdentifierSpans('obj.total + total', 'total')).toEqual([12]);
  });

  it('does not match a declaration site', () => {
    expect(findIdentifierSpans('  const total = 1', 'total')).toEqual([]);
    expect(findIdentifierSpans('    def total(): pass', 'total')).toEqual([]);
    expect(findIdentifierSpans('let x = total', 'total')).toEqual([8]);
  });

  it('does not match a binding site, where the value shown would be stale', () => {
    expect(findIdentifierSpans('total = 0', 'total')).toEqual([]);
    expect(findIdentifierSpans('    total = compute()', 'total')).toEqual([]);
    expect(findIdentifierSpans('a = 1; total = 2', 'total')).toEqual([]);
    expect(findIdentifierSpans('foo(total)', 'total')).toEqual([4]);
  });

  it('a reassignment still shows a value at the read on the same line', () => {
    expect(findIdentifierSpans('total = total + 1', 'total')).toEqual([8]);
  });

  it('does not treat == or => as a binding', () => {
    expect(findIdentifierSpans('if total == 1', 'total')).toEqual([3]);
  });

  it('rejects an identifier that cannot be a bare identifier', () => {
    expect(findIdentifierSpans('a + b', '1')).toEqual([]);
    expect(findIdentifierSpans('a + b', '')).toEqual([]);
  });

  it('matches a $ prefix identifier, and still skips its binding', () => {
    expect(findIdentifierSpans('return $x; $x = 1', '$x')).toEqual([7]);
  });
});

describe('inlineValues - normalizeInlineRange', () => {
  it('clamps to the document and normalises a reversed range', () => {
    expect(normalizeInlineRange({ startLine: 2, endLine: 4 }, 10)).toEqual({
      startLine: 2,
      endLine: 4,
    });
    expect(normalizeInlineRange({ startLine: 4, endLine: 2 }, 10)).toEqual({
      startLine: 2,
      endLine: 4,
    });
    expect(normalizeInlineRange({ startLine: -5, endLine: 99 }, 3)).toEqual({
      startLine: 0,
      endLine: 2,
    });
  });

  it('returns null for an empty document or a non-finite range', () => {
    expect(normalizeInlineRange({ startLine: 0, endLine: 1 }, 0)).toBeNull();
    expect(normalizeInlineRange({ startLine: NaN, endLine: 1 }, 5)).toBeNull();
  });
});

describe('inlineValues - mapInlineValues', () => {
  it('maps a scope variable onto every use inside the window only', () => {
    const out = mapInlineValues(
      [cand({ name: 'total', value: '10', type: 'int', evaluateName: 'total' })],
      SOURCE,
      { startLine: 3, endLine: 5 },
      11,
    );
    // line 1 is the binding and line 0 has no use, so only 3/4/5 decorate
    expect(out.map((v) => [v.line, v.column])).toEqual([
      [3, 8],
      [4, 15],
      [5, 11],
    ]);
    expect(out[0]).toMatchObject({
      name: 'total',
      expression: 'total',
      value: '10',
      type: 'int',
      frameId: 11,
    });
  });

  it('the binding line itself is never decorated', () => {
    const out = mapInlineValues(
      [cand({ name: 'total', value: '10' })],
      SOURCE,
      { startLine: 0, endLine: 5 },
      11,
    );
    expect(out.every((v) => v.line !== 1)).toBe(true);
  });

  it('prefers the adapter evaluateName over the display name for the edit target', () => {
    const out = mapInlineValues(
      [cand({ name: 'total', evaluateName: 'self.total', value: '3' })],
      SOURCE,
      { startLine: 3, endLine: 3 },
      11,
    );
    expect(out[0].expression).toBe('self.total');
  });

  it('falls back to the name when the adapter gave no evaluateName', () => {
    const out = mapInlineValues(
      [cand({ name: 'total', value: '3' })],
      SOURCE,
      { startLine: 3, endLine: 3 },
      11,
    );
    expect(out[0].expression).toBe('total');
  });

  it('a deeper scope shadows a shallower one at the same token', () => {
    const out = mapInlineValues(
      [
        cand({ name: 'total', value: '1', depth: 0, evaluateName: 'module.total' }),
        cand({ name: 'total', value: '99', depth: 1, evaluateName: 'local.total' }),
      ],
      SOURCE,
      { startLine: 3, endLine: 3 },
      11,
    );
    expect(out).toHaveLength(1);
    expect(out[0].value).toBe('99');
    expect(out[0].expression).toBe('local.total');
  });

  it('two different variables can decorate the same line', () => {
    const out = mapInlineValues(
      [cand({ name: 'a', value: '1' }), cand({ name: 'b', value: '2' })],
      ['return a + b'],
      { startLine: 0, endLine: 0 },
      1,
    );
    expect(out.map((v) => [v.name, v.column])).toEqual([
      ['a', 7],
      ['b', 11],
    ]);
  });

  it('sorts by line then column', () => {
    const out = mapInlineValues(
      [cand({ name: 'b', value: '2' }), cand({ name: 'a', value: '1' })],
      ['b', 'a b'],
      { startLine: 0, endLine: 1 },
      1,
    );
    expect(out.map((v) => [v.line, v.column])).toEqual([
      [0, 0],
      [1, 0],
      [1, 2],
    ]);
  });

  it('clips a long value and marks it', () => {
    const long = 'x'.repeat(500);
    const out = mapInlineValues(
      [cand({ name: 'buf', value: long })],
      ['buf'],
      { startLine: 0, endLine: 0 },
      1,
      10,
    );
    expect(out[0].value).toBe(`${'x'.repeat(10)}…`);
    expect(out[0].truncated).toBe(true);
  });

  it('returns [] for an empty window, an empty document or no candidates', () => {
    expect(mapInlineValues([cand({ name: 'a' })], [], { startLine: 0, endLine: 0 }, 1)).toEqual([]);
    expect(mapInlineValues([], SOURCE, { startLine: 0, endLine: 5 }, 1)).toEqual([]);
    expect(
      mapInlineValues([cand({ name: 'zzz' })], SOURCE, { startLine: 0, endLine: 5 }, 1),
    ).toEqual([]);
  });

  it('is deterministic when two same-depth candidates collide', () => {
    const build = () =>
      mapInlineValues(
        [
          cand({ name: 'total', value: 'b', depth: 1, evaluateName: 'zzz.total' }),
          cand({ name: 'total', value: 'a', depth: 1, evaluateName: 'aaa.total' }),
        ],
        SOURCE,
        { startLine: 3, endLine: 3 },
        1,
      );
    expect(build()).toEqual(build());
  });

  it('a line index past the end of the document is skipped, not a crash', () => {
    const out = mapInlineValues(
      [cand({ name: 'total', value: '1' })],
      SOURCE,
      { startLine: 0, endLine: 50 },
      1,
    );
    expect(out.every((v) => v.line < SOURCE.length)).toBe(true);
  });
});

describe('inlineValues - lookups', () => {
  const values = mapInlineValues(
    [cand({ name: 'a', value: '1' }), cand({ name: 'b', value: '2' })],
    ['a', 'b'],
    { startLine: 0, endLine: 1 },
    7,
  );

  it('findInlineValue hits by line and name', () => {
    expect(findInlineValue(values, 1, 'b')?.value).toBe('2');
    expect(findInlineValue(values, 1, 'a')).toBeUndefined();
  });

  it('inlineValuesOnLine groups one line', () => {
    expect(inlineValuesOnLine(values, 0).map((v) => v.name)).toEqual(['a']);
  });

  it('sameFrame compares the frame stamp', () => {
    expect(sameFrame(1, 1)).toBe(true);
    expect(sameFrame(1, 2)).toBe(false);
    expect(sameFrame(null, null)).toBe(true);
    expect(sameFrame(null, 1)).toBe(false);
  });
});

describe('inlineValues - clipInlineValue', () => {
  it('leaves a short value alone and clips a long one', () => {
    expect(clipInlineValue('7', 10)).toEqual({ text: '7', truncated: false });
    expect(clipInlineValue('0123456789ab', 10)).toEqual({ text: '0123456789…', truncated: true });
  });
});
