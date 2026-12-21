import { describe, expect, it } from 'vitest';
import {
  diffChars,
  diffDocumentLines,
  diffDocuments,
  diffStatusLetter,
  diffWords,
  formatDiffFile,
  lineStats,
  normalizeDiffStatus,
  parseUnifiedDiff,
  splitGraphemes,
  splitHunkRows,
  sumDiffStats,
  type InlineSegment,
} from '../diff';

const text = (segments: InlineSegment[]) => segments.map((segment) => segment.text).join('');

describe('splitGraphemes', () => {
  it('keeps emoji sequences and combining marks whole', () => {
    expect(splitGraphemes('👨‍👩‍👧‍👦')).toHaveLength(1);
    expect(splitGraphemes('e\u0301')).toHaveLength(1);
    expect(splitGraphemes('🇯🇵')).toHaveLength(1);
    expect(splitGraphemes('ab')).toEqual(['a', 'b']);
  });

  it('never returns a lone UTF-16 surrogate half', () => {
    for (const grapheme of splitGraphemes('a🌍b👨‍👩‍👧‍👦')) {
      for (const unit of grapheme) {
        expect(unit.codePointAt(0)).not.toBeUndefined();
      }
      expect(grapheme).not.toMatch(/^[\uD800-\uDBFF]$/);
      expect(grapheme).not.toMatch(/^[\uDC00-\uDFFF]$/);
    }
  });
});

describe('diffChars', () => {
  it('reconstructs both sides of a replacement', () => {
    const before = 'const value = compute(41);';
    const after = 'const value = compute(42);';
    const d = diffChars(before, after);
    expect(d).not.toBeNull();
    expect(text(d!.before)).toBe(before);
    expect(text(d!.after)).toBe(after);
    expect(d!.before.some((s) => s.kind === 'del' && s.text === '1')).toBe(true);
    expect(d!.after.some((s) => s.kind === 'add' && s.text === '2')).toBe(true);
  });

  it('handles a pure insertion', () => {
    const d = diffChars('abc', 'abXYc')!;
    expect(text(d.before)).toBe('abc');
    expect(text(d.after)).toBe('abXYc');
    expect(d.before.every((s) => s.kind === 'same')).toBe(true);
    expect(d.after.filter((s) => s.kind === 'add').map((s) => s.text).join('')).toBe('XY');
  });

  it('handles a pure deletion', () => {
    const d = diffChars('abXYc', 'abc')!;
    expect(text(d.before)).toBe('abXYc');
    expect(text(d.after)).toBe('abc');
    expect(d.before.filter((s) => s.kind === 'del').map((s) => s.text).join('')).toBe('XY');
    expect(d.after.every((s) => s.kind === 'same')).toBe(true);
  });

  it('keeps emoji graphemes intact', () => {
    const d = diffChars('a🌍b', 'a🌎b')!;
    expect(d.before).toContainEqual({ kind: 'del', text: '🌍' });
    expect(d.after).toContainEqual({ kind: 'add', text: '🌎' });
    expect(text(d.before)).toBe('a🌍b');
    expect(text(d.after)).toBe('a🌎b');
  });

  it('keeps combining sequences intact', () => {
    const d = diffChars('cafe\u0301!', 'café!')!;
    // Both spellings are one grapheme on each side; the diff must not split the
    // combining mark from its base letter.
    expect(text(d.before)).toBe('cafe\u0301!');
    expect(text(d.after)).toBe('café!');
    for (const segment of [...d.before, ...d.after]) {
      expect(segment.text).not.toBe('\u0301');
    }
  });

  it('handles CRLF text without losing the carriage returns', () => {
    const d = diffChars('a\r\nb', 'a\r\nc')!;
    expect(text(d.before)).toBe('a\r\nb');
    expect(text(d.after)).toBe('a\r\nc');
    expect(d.before.some((s) => s.kind === 'del' && s.text === 'b')).toBe(true);
    expect(d.after.some((s) => s.kind === 'add' && s.text === 'c')).toBe(true);
  });

  it('returns an identical pair unchanged', () => {
    const d = diffChars('same', 'same')!;
    expect(d.before).toEqual([{ kind: 'same', text: 'same' }]);
    expect(d.after).toEqual([{ kind: 'same', text: 'same' }]);
  });

  it('declines a minified line instead of blocking', () => {
    expect(diffChars('a'.repeat(20_000), 'b'.repeat(20_000))).toBeNull();
  });
});

describe('parseUnifiedDiff limits', () => {
  it('caps the file count', () => {
    const file = (name: string) =>
      [
        `diff --git a/${name} b/${name}`,
        `--- a/${name}`,
        `+++ b/${name}`,
        '@@ -1 +1 @@',
        '-a',
        '+b',
      ].join('\n');
    const capped = parseUnifiedDiff([file('a'), file('b'), file('c')].join('\n'), { maxFiles: 2 });
    expect(capped.files).toHaveLength(2);
    expect(capped.truncated).toBe(true);
  });

  it('caps retained characters', () => {
    const capped = parseUnifiedDiff('@@ -1,2 +1,2 @@\n-hello world\n+hello there', { maxChars: 30 });
    expect(capped.truncated).toBe(true);
    expect(capped.hunks[0].lines.length).toBeLessThan(2);
  });
});

describe('diffWords', () => {
  it('reconstructs both sides and falls back on long lines', () => {
    const before = 'one two three';
    const after = 'one four three';
    const d = diffWords(before, after);
    expect(text(d.before)).toBe(before);
    expect(text(d.after)).toBe(after);
    const huge = diffWords('x '.repeat(10_000), 'y '.repeat(10_000));
    expect(text(huge.before)).toBe('x '.repeat(10_000));
    expect(text(huge.after)).toBe('y '.repeat(10_000));
  });
});

describe('splitHunkRows', () => {
  it('pairs deletions with additions inside a run', () => {
    const parsed = parseUnifiedDiff(
      ['@@ -1,2 +1,3 @@', ' ctx', '-old', '+new', '+extra', ' tail'].join('\n'),
    );
    const rows = splitHunkRows(parsed.hunks[0]);
    expect(rows).toHaveLength(4);
    expect(rows[0]).toMatchObject({ left: { kind: 'ctx' }, right: { kind: 'ctx' } });
    expect(rows[1].left?.text).toBe('old');
    expect(rows[1].right?.text).toBe('new');
    expect(rows[2].left).toBeNull();
    expect(rows[2].right?.text).toBe('extra');
  });

  it('honours the row bound', () => {
    const parsed = parseUnifiedDiff(
      ['@@ -1,5 +1,5 @@', ' a', ' b', ' c', ' d', ' e'].join('\n'),
    );
    expect(splitHunkRows(parsed.hunks[0], 2)).toHaveLength(2);
  });
});

describe('document diffs', () => {
  it('keeps every unchanged line in the snapshot projection', () => {
    const lines = diffDocumentLines('a\nb\nc', 'a\nB\nc');
    expect(lines.map((l) => l.kind)).toEqual(['ctx', 'del', 'add', 'ctx']);
    expect(lines.map((l) => l.text)).toEqual(['a', 'b', 'B', 'c']);
  });

  it('normalises CRLF before diffing', () => {
    const d = diffDocuments('a\r\nb', 'a\r\nc');
    expect(d.added).toBe(1);
    expect(d.removed).toBe(1);
    expect(d.files[0].hunks[0].lines.map((l) => l.text)).toEqual(['a', 'b', 'c']);
  });

  it('is empty for identical documents', () => {
    expect(diffDocuments('same', 'same').files).toHaveLength(1);
    expect(diffDocuments('', '').files).toHaveLength(0);
  });
});

describe('stats and status helpers', () => {
  it('counts a multiset difference', () => {
    expect(lineStats('a\nb\nc', 'a\nc\nd')).toEqual({ additions: 1, deletions: 1 });
    expect(lineStats(null, 'x')).toEqual({ additions: 1, deletions: 0 });
  });

  it('sums stat rows', () => {
    expect(
      sumDiffStats([
        { additions: 2, deletions: 1 },
        { additions: 3, deletions: 4 },
      ]),
    ).toEqual({ additions: 5, deletions: 5 });
  });

  it('normalises free-form actions to one status vocabulary', () => {
    expect(normalizeDiffStatus('added')).toBe('added');
    expect(normalizeDiffStatus('created')).toBe('added');
    expect(normalizeDiffStatus('deleted')).toBe('deleted');
    expect(normalizeDiffStatus('renamed')).toBe('renamed');
    expect(normalizeDiffStatus('copied')).toBe('copied');
    expect(normalizeDiffStatus('modified')).toBe('modified');
    expect(diffStatusLetter('added')).toBe('A');
    expect(diffStatusLetter('deleted')).toBe('D');
    expect(diffStatusLetter('renamed')).toBe('R');
    expect(diffStatusLetter('copied')).toBe('C');
    expect(diffStatusLetter('modified')).toBe('M');
  });
});

describe('formatDiffFile', () => {
  it('round-trips through the parser', () => {
    const source = ['@@ -1,2 +1,2 @@', ' ctx', '-old', '+new'].join('\n');
    const parsed = parseUnifiedDiff(source);
    const formatted = formatDiffFile(parsed.files[0]);
    expect(formatted).toBe(source);
    const roundTrip = parseUnifiedDiff(formatted);
    expect(roundTrip.added).toBe(1);
    expect(roundTrip.removed).toBe(1);
  });

  it('keeps the no-newline marker', () => {
    const parsed = parseUnifiedDiff('@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b');
    expect(formatDiffFile(parsed.files[0])).toContain('\\ No newline at end of file');
  });
});
