/**
 * Editor code lens: the index-metrics projection and the fetch contract.
 *
 * The projection is where honesty lives, so these cases are about what is NOT
 * shown as much as what is: a symbol with nothing to report must produce no
 * lens at all (an unindexed file, a leaf function and an empty project have to
 * look identical), a resolved import with no call edge must not be reported as
 * "0 refs", and a count must never be invented for a line the model no longer
 * has.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const mockInvoke = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args),
}));

import { buildCodeLenses, fetchCodeLensSymbols, type CodeLensSymbol } from '../codeLens';

const symbol = (over: Partial<CodeLensSymbol> = {}): CodeLensSymbol => ({
  name: 'doThing',
  kind: 'function',
  line: 10,
  column: 1,
  dependents: 0,
  dependentFiles: 0,
  importers: 0,
  testFiles: 0,
  inCycle: false,
  ...over,
});

beforeEach(() => {
  mockInvoke.mockReset();
});

describe('buildCodeLenses', () => {
  it('shows the reference count above the declaration', () => {
    const [lens] = buildCodeLenses([symbol({ dependents: 7, dependentFiles: 3 })], { lineCount: 100 });
    expect(lens).toMatchObject({ line: 10, column: 1, text: '7 refs' });
    expect(lens?.tooltip).toContain('7 indexed symbols');
    expect(lens?.tooltip).toContain('across 3 files');
  });

  it('singularises one reference', () => {
    const [lens] = buildCodeLenses([symbol({ dependents: 1 })], { lineCount: 100 });
    expect(lens?.text).toBe('1 ref');
  });

  it('adds the test-file count next to it', () => {
    const [lens] = buildCodeLenses(
      [symbol({ dependents: 4, dependentFiles: 2, testFiles: 2 })],
      { lineCount: 100 },
    );
    expect(lens?.text).toBe('4 refs · 2 test files');
    expect(lens?.tooltip).toContain('2 test files reference it');
  });

  it('marks a dependency cycle', () => {
    const [lens] = buildCodeLenses(
      [symbol({ dependents: 1, inCycle: true })],
      { lineCount: 100 },
    );
    expect(lens?.text).toBe('1 ref · cycle');
    expect(lens?.tooltip).toContain('cannot change alone');
  });

  it('says what is actually known when only imports resolved', () => {
    // dependents 0 + importers 2 is the "the index could resolve the import but
    // no call edge" state. "0 refs" would be true and useless.
    const [lens] = buildCodeLenses([symbol({ importers: 2 })], { lineCount: 100 });
    expect(lens?.text).toBe('imported by 2 files');
    expect(lens?.text).not.toContain('0');
  });

  it('shows a symbol that only tests reference', () => {
    const [lens] = buildCodeLenses([symbol({ testFiles: 3, dependentFiles: 3 })], { lineCount: 100 });
    expect(lens?.text).toBe('3 test files');
  });

  it('produces nothing at all when there is nothing to report', () => {
    // Degrades to nothing cleanly: a leaf symbol, an unindexed file and a dead
    // index must be indistinguishable on screen.
    expect(buildCodeLenses([symbol()], { lineCount: 100 })).toEqual([]);
    expect(buildCodeLenses([], { lineCount: 100 })).toEqual([]);
  });

  it('does not let a cycle alone conjure a lens', () => {
    expect(buildCodeLenses([symbol({ inCycle: true })], { lineCount: 100 })).toEqual([]);
  });

  it('drops a symbol whose line the model no longer has', () => {
    expect(buildCodeLenses([symbol({ line: 0 })], { lineCount: 100 })).toEqual([]);
    expect(buildCodeLenses([symbol({ line: 101 })], { lineCount: 100 })).toEqual([]);
  });

  it('keeps one lens per line, the lowest column winning', () => {
    const lenses = buildCodeLenses(
      [
        symbol({ name: 'Outer', kind: 'class', line: 4, column: 1, dependents: 1 }),
        symbol({ name: 'inner', kind: 'method', line: 4, column: 7, dependents: 9 }),
      ],
      { lineCount: 100 },
    );
    expect(lenses).toHaveLength(1);
    expect(lenses[0]?.text).toBe('1 ref');
  });

  it('skips a blank line the caller vetoes', () => {
    const built = buildCodeLenses([symbol({ dependents: 1 })], {
      lineCount: 100,
      isBlankLine: (line) => line === 10,
    });
    expect(built).toEqual([]);
  });

  it('orders lenses by line regardless of input order', () => {
    const lenses = buildCodeLenses(
      [
        symbol({ line: 30, dependents: 1 }),
        symbol({ line: 4, dependents: 1 }),
        symbol({ line: 12, dependents: 1 }),
      ],
      { lineCount: 100 },
    );
    expect(lenses.map((l) => l.line)).toEqual([4, 12, 30]);
  });

  it('ignores non-numeric and negative counts', () => {
    const [lens] = buildCodeLenses(
      [symbol({ dependents: -4 as number, testFiles: 0, importers: Number.NaN })],
      { lineCount: 100 },
    );
    expect(lens).toBeUndefined();
  });
});

describe('fetchCodeLensSymbols', () => {
  it('returns the symbols the backend sent', async () => {
    mockInvoke.mockResolvedValue([{ name: 'a', line: 3, column: 2 }]);
    const res = await fetchCodeLensSymbols('C:/proj', 'C:/proj/src/a.ts');
    expect(res).toEqual([expect.objectContaining({ name: 'a', line: 3 })]);
    expect(mockInvoke).toHaveBeenCalledWith('get_code_lens_metrics', {
      dir: 'C:/proj',
      filePath: 'C:/proj/src/a.ts',
    });
  });

  it('degrades to no lenses instead of surfacing a failure', async () => {
    // A lens is decoration. No index, no root, a dead DB - none of these may
    // become an error toast or a rejected promise in the provider.
    mockInvoke.mockRejectedValue(new Error('Path is outside the project sandbox'));
    expect(await fetchCodeLensSymbols('C:/proj', 'C:/elsewhere/a.ts')).toEqual([]);

    mockInvoke.mockResolvedValue({ not: 'an array' });
    expect(await fetchCodeLensSymbols('C:/proj', 'C:/proj/a.ts')).toEqual([]);

    mockInvoke.mockResolvedValue([{ nope: true }, null, 7, { name: 'ok', line: 1 }]);
    expect(await fetchCodeLensSymbols('C:/proj', 'C:/proj/a.ts')).toEqual([
      expect.objectContaining({ name: 'ok' }),
    ]);
  });

  it('does not call the backend without a root or a path', async () => {
    expect(await fetchCodeLensSymbols('', 'C:/proj/a.ts')).toEqual([]);
    expect(await fetchCodeLensSymbols('C:/proj', '')).toEqual([]);
    expect(mockInvoke).not.toHaveBeenCalled();
  });
});
