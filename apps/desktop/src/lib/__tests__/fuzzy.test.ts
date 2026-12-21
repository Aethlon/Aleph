import { describe, it, expect } from 'vitest';
import { fuzzyScore, fuzzyFilter } from '../fuzzy';

describe('fuzzyScore', () => {
  it('matches empty query with score 0 and no positions', () => {
    const res = fuzzyScore('', 'anything.ts');
    expect(res).not.toBeNull();
    expect(res!.score).toBe(0);
    expect(res!.positions).toEqual([]);
  });

  it('returns null when query chars are not a subsequence', () => {
    expect(fuzzyScore('xz', 'file.ts')).toBeNull();
    expect(fuzzyScore('abc', 'axb')).toBeNull();
  });

  it('returns null when query is longer than target', () => {
    expect(fuzzyScore('abcdef', 'abc')).toBeNull();
  });

  it('is case-insensitive and reports original-cased positions', () => {
    const res = fuzzyScore('APP', 'Application.tsx');
    expect(res).not.toBeNull();
    expect(res!.positions).toEqual([0, 1, 2]);
  });

  it('reports matched indices for highlighting (unambiguous alignment)', () => {
    const res = fuzzyScore('fm', 'format');
    expect(res).not.toBeNull();
    expect(res!.positions).toEqual([0, 3]);
    // positions always map query chars onto matching target chars, ascending
    const res2 = fuzzyScore('fmt', 'formatDocument')!;
    const lower = 'formatdocument';
    res2.positions.forEach((pos, i) => {
      expect(lower[pos]).toBe('fmt'[i]);
      if (i > 0) expect(pos).toBeGreaterThan(res2.positions[i - 1]);
    });
  });

  it('prefers consecutive matches over scattered ones', () => {
    const consecutive = fuzzyScore('ab', 'zabby')!;
    const scattered = fuzzyScore('ab', 'zaxby')!;
    expect(consecutive.positions).toEqual([1, 2]);
    expect(consecutive.score).toBeGreaterThan(scattered.score);
  });

  it('prefers word-boundary starts (after separator)', () => {
    const boundary = fuzzyScore('u', 'my-utils')!;
    const middle = fuzzyScore('u', 'muuunc')!;
    expect(boundary.score).toBeGreaterThan(middle.score);
  });

  it('prefers camelCase humps', () => {
    const hump = fuzzyScore('d', 'formatDocument')!;
    const plain = fuzzyScore('d', 'formadat')!;
    expect(hump.score).toBeGreaterThan(plain.score);
  });

  it('strongly favors prefix matches', () => {
    const prefix = fuzzyScore('app', 'application.tsx')!;
    const inside = fuzzyScore('app', 'my-app.tsx')!;
    expect(prefix.score).toBeGreaterThan(inside.score);
    expect(prefix.positions[0]).toBe(0);
  });

  it('favors shorter targets for equal-quality matches', () => {
    const short = fuzzyScore('con', 'config')!;
    const long = fuzzyScore('con', 'configuration-very-long-name')!;
    expect(short.score).toBeGreaterThan(long.score);
  });

  it('never matches an empty query against nothing weirdly', () => {
    expect(fuzzyScore('', '')).toEqual({ score: 0, positions: [] });
  });
});

describe('fuzzyFilter', () => {
  const items = ['src/lib/utils.ts', 'README.md', 'src/App.tsx', 'docs/UI_STYLE_GUIDE.md'];

  it('returns all items with score 0 for empty query, preserving order', () => {
    const res = fuzzyFilter('', items, (i) => i);
    expect(res.map((r) => r.item)).toEqual(items);
    expect(res.every((r) => r.score === 0 && r.positions.length === 0)).toBe(true);
  });

  it('filters out non-matching items', () => {
    const res = fuzzyFilter('readme', items, (i) => i);
    expect(res.length).toBe(1);
    expect(res[0].item).toBe('README.md');
  });

  it('sorts by score descending', () => {
    const res = fuzzyFilter('src', items, (i) => i);
    expect(res.length).toBeGreaterThan(1);
    for (let i = 1; i < res.length; i++) {
      expect(res[i - 1].score).toBeGreaterThanOrEqual(res[i].score);
    }
  });

  it('works with object items and custom text extractor', () => {
    const files = [{ name: 'alpha.rs' }, { name: 'beta.go' }];
    const res = fuzzyFilter('alp', files, (f) => f.name);
    expect(res[0].item.name).toBe('alpha.rs');
  });
});
