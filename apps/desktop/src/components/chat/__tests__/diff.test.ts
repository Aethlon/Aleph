import { describe, expect, it } from 'vitest';
import {
  diffBeforeAfter,
  diffPath,
  extractPatchBody,
  looksLikeDiff,
  parseUnifiedDiff,
  type ParsedDiff,
} from '../../../packages/markdown/diff';

const kinds = (d: ParsedDiff) => d.hunks.flatMap((h) => h.lines.map((l) => l.kind));
const texts = (d: ParsedDiff) => d.hunks.flatMap((h) => h.lines.map((l) => l.text));

describe('looksLikeDiff', () => {
  it('recognises the three shapes a tool emits', () => {
    expect(looksLikeDiff('diff --git a/x b/x\n@@ -1 +1 @@')).toBe(true);
    expect(looksLikeDiff('@@ -1,2 +1,2 @@\n-a\n+b')).toBe(true);
    expect(looksLikeDiff('--- a/x\n+++ b/x')).toBe(true);
  });

  it('rejects ordinary tool output', () => {
    expect(looksLikeDiff('Searched 42 files, 3 matches')).toBe(false);
    expect(looksLikeDiff('')).toBe(false);
    expect(looksLikeDiff('const a = 1; // + plus signs are not a diff')).toBe(false);
  });
});

describe('parseUnifiedDiff', () => {
  const src = [
    'diff --git a/src/a.ts b/src/a.ts',
    'index 1111111..2222222 100644',
    '--- a/src/a.ts',
    '+++ b/src/a.ts',
    '@@ -1,4 +1,4 @@',
    ' const a = 1;',
    '-const b = 2;',
    '+const b = 3;',
    ' export { a };',
  ].join('\n');

  it('parses the preamble, hunk and per-line kinds', () => {
    const d = parseUnifiedDiff(src);
    expect(d.oldPath).toBe('src/a.ts');
    expect(d.newPath).toBe('src/a.ts');
    expect(d.hunks).toHaveLength(1);
    expect(d.hunks[0].oldStart).toBe(1);
    expect(d.hunks[0].newStart).toBe(1);
    expect(kinds(d)).toEqual(['ctx', 'del', 'add', 'ctx']);
  });

  it('counts additions and removals', () => {
    const d = parseUnifiedDiff(src);
    expect(d.added).toBe(1);
    expect(d.removed).toBe(1);
  });

  it('numbers old and new lines independently', () => {
    const d = parseUnifiedDiff(src);
    const [c0, d0, a0, c1] = d.hunks[0].lines;
    expect(c0).toMatchObject({ oldNo: 1, newNo: 1 });
    expect(d0).toMatchObject({ oldNo: 2 });
    expect(a0).toMatchObject({ newNo: 2 });
    expect(c1).toMatchObject({ oldNo: 3, newNo: 3 });
  });

  it('drops the line-number column from the rendered text', () => {
    expect(texts(parseUnifiedDiff(src))).toEqual([
      'const a = 1;',
      'const b = 2;',
      'const b = 3;',
      'export { a };',
    ]);
  });

  it('parses several hunks in one file', () => {
    const multi = [
      '@@ -1,2 +1,2 @@',
      '-a',
      '+A',
      '@@ -10,2 +10,3 @@',
      ' ctx',
      '+added',
      ' ctx2',
    ].join('\n');
    const d = parseUnifiedDiff(multi);
    expect(d.hunks).toHaveLength(2);
    expect(d.hunks[1].oldStart).toBe(10);
    expect(d.hunks[1].newStart).toBe(10);
    expect(d.added).toBe(2);
    expect(d.removed).toBe(1);
  });

  it('handles a hunk header with omitted line counts', () => {
    const d = parseUnifiedDiff('@@ -5 +5 @@\n-a\n+b');
    expect(d.hunks[0].oldStart).toBe(5);
    expect(d.hunks[0].oldLines).toBe(1);
    expect(d.added).toBe(1);
  });

  it('ignores the no-newline marker', () => {
    const d = parseUnifiedDiff('@@ -1,1 +1,1 @@\n-a\n\\ No newline at end of file\n+b');
    expect(kinds(d)).toEqual(['del', 'add']);
  });

  it('stops a file at the next file header', () => {
    const two = [
      'diff --git a/a b/a',
      '--- a/a',
      '+++ b/a',
      '@@ -1 +1 @@',
      '-x',
      '+y',
      'diff --git a/b b/b',
      '--- a/b',
      '+++ b/b',
      '@@ -1 +1 @@',
      '-p',
      '+q',
    ].join('\n');
    const d = parseUnifiedDiff(two);
    expect(d.hunks).toHaveLength(2);
    expect(d.added).toBe(2);
    expect(d.removed).toBe(2);
  });

  it('normalises CRLF input', () => {
    const d = parseUnifiedDiff('@@ -1,2 +1,2 @@\r\n ctx\r\n-a\r\n+b');
    expect(kinds(d)).toEqual(['ctx', 'del', 'add']);
  });

  it('salvages a +/- body when there is no hunk header', () => {
    const d = parseUnifiedDiff('+created line\n-removed line');
    expect(d.headerless).toBe(true);
    expect(d.hunks).toHaveLength(1);
    expect(d.added).toBe(1);
    expect(d.removed).toBe(1);
  });

  it('returns an empty result for text that is not a diff', () => {
    const d = parseUnifiedDiff('just some prose about plus and minus signs');
    expect(d.hunks).toHaveLength(0);
    expect(d.added).toBe(0);
    expect(d.removed).toBe(0);
  });

  it('returns an empty result for empty input', () => {
    expect(parseUnifiedDiff('').hunks).toHaveLength(0);
  });

  it('reads a /dev/null target as no path', () => {
    const d = parseUnifiedDiff('--- /dev/null\n+++ b/new.ts\n@@ -0,0 +1 @@\n+hi');
    expect(d.oldPath).toBeUndefined();
    expect(d.newPath).toBe('new.ts');
  });

  it('separates several files and keeps per-file stats', () => {
    const multi = [
      'diff --git a/one.ts b/one.ts',
      '--- a/one.ts',
      '+++ b/one.ts',
      '@@ -1 +1 @@',
      '-a',
      '+b',
      'diff --git a/two.ts b/two.ts',
      '--- a/two.ts',
      '+++ b/two.ts',
      '@@ -1 +1,2 @@',
      ' c',
      '+d',
    ].join('\n');
    const d = parseUnifiedDiff(multi);
    expect(d.files).toHaveLength(2);
    expect(d.files.map((f) => f.path)).toEqual(['one.ts', 'two.ts']);
    expect(d.files[0]).toMatchObject({ additions: 1, deletions: 1, status: 'modified' });
    expect(d.files[1]).toMatchObject({ additions: 1, deletions: 0 });
    expect(d.added).toBe(2);
    expect(d.removed).toBe(1);
  });

  it('marks new, deleted, renamed and binary files', () => {
    const patch = [
      'diff --git a/new.ts b/new.ts',
      'new file mode 100644',
      '--- /dev/null',
      '+++ b/new.ts',
      '@@ -0,0 +1 @@',
      '+hi',
      'diff --git a/gone.ts b/gone.ts',
      'deleted file mode 100644',
      '--- a/gone.ts',
      '+++ /dev/null',
      '@@ -1 +0,0 @@',
      '-bye',
      'diff --git a/old.ts b/renamed.ts',
      'similarity index 90%',
      'rename from old.ts',
      'rename to renamed.ts',
      'diff --git a/img.png b/img.png',
      'index 1111111..2222222 100644',
      'Binary files a/img.png and b/img.png differ',
    ].join('\n');
    const d = parseUnifiedDiff(patch);
    expect(d.files).toHaveLength(4);
    expect(d.files[0]).toMatchObject({ path: 'new.ts', status: 'added', oldPath: undefined });
    expect(d.files[1]).toMatchObject({ path: 'gone.ts', status: 'deleted', newPath: undefined });
    expect(d.files[2]).toMatchObject({ path: 'renamed.ts', status: 'renamed', oldPath: 'old.ts' });
    expect(d.files[3]).toMatchObject({ path: 'img.png', binary: true });
  });

  it('handles a missing final newline and the no-newline marker', () => {
    const d = parseUnifiedDiff('@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b\n\\ No newline at end of file');
    expect(d.hunks[0].lines).toHaveLength(2);
    expect(d.hunks[0].lines[0].noNewline).toBe(true);
    expect(d.hunks[0].lines[1].noNewline).toBe(true);
  });

  it('stops at the configured line ceiling', () => {
    const d = parseUnifiedDiff(
      ['@@ -1,3 +1,3 @@', ' a', ' b', ' c'].join('\n'),
      { maxLines: 2 },
    );
    expect(d.truncated).toBe(true);
    expect(d.hunks[0].lines).toHaveLength(2);
    expect(d.files[0].truncated).toBe(true);
  });
});

describe('diffBeforeAfter', () => {
  it('reports no change for identical text', () => {
    const d = diffBeforeAfter('a\nb\nc', 'a\nb\nc');
    expect(d.hunks).toHaveLength(0);
    expect(d.added).toBe(0);
    expect(d.removed).toBe(0);
  });

  it('reports a pure insertion', () => {
    const d = diffBeforeAfter('a\nc', 'a\nb\nc');
    expect(d.added).toBe(1);
    expect(d.removed).toBe(0);
    expect(texts(d)).toEqual(['a', 'b', 'c']);
    expect(kinds(d)).toEqual(['ctx', 'add', 'ctx']);
  });

  it('reports a pure deletion', () => {
    const d = diffBeforeAfter('a\nb\nc', 'a\nc');
    expect(d.removed).toBe(1);
    expect(kinds(d)).toEqual(['ctx', 'del', 'ctx']);
  });

  it('reports a modification as one deletion and one addition', () => {
    const d = diffBeforeAfter('a\nb\nc', 'a\nB\nc');
    expect(d.added).toBe(1);
    expect(d.removed).toBe(1);
    expect(kinds(d)).toEqual(['ctx', 'del', 'add', 'ctx']);
  });

  it('handles an empty before', () => {
    const d = diffBeforeAfter('', 'new line');
    expect(d.added).toBe(1);
    expect(d.removed).toBe(0);
  });

  it('handles an empty after', () => {
    const d = diffBeforeAfter('old line', '');
    expect(d.removed).toBe(1);
    expect(d.added).toBe(0);
  });

  it('handles two empty documents', () => {
    expect(diffBeforeAfter('', '').hunks).toHaveLength(0);
  });

  it('splits distant edits into separate hunks', () => {
    const before = Array.from({ length: 40 }, (_, i) => `line ${i}`).join('\n');
    const lines = before.split('\n');
    lines[2] = 'line 2 changed';
    lines[30] = 'line 30 changed';
    const d = diffBeforeAfter(before, lines.join('\n'));
    expect(d.hunks.length).toBe(2);
    expect(d.added).toBe(2);
    expect(d.removed).toBe(2);
  });

  it('gives every hunk a parseable @@ header', () => {
    const d = diffBeforeAfter('a\nb\nc\nd', 'a\nB\nc\nd');
    expect(d.hunks[0].header).toMatch(/^@@ -\d+,\d+ \+\d+,\d+ @@$/);
  });

  it('agrees with parseUnifiedDiff on the line totals', () => {
    const before = 'one\ntwo\nthree';
    const after = 'one\nTWO\nthree\nfour';
    const d = diffBeforeAfter(before, after);
    const roundTrip = parseUnifiedDiff(
      d.hunks
        .flatMap((h) => [
          h.header,
          ...h.lines.map((l) => `${l.kind === 'add' ? '+' : l.kind === 'del' ? '-' : ' '}${l.text}`),
        ])
        .join('\n')
    );
    expect(roundTrip.added).toBe(d.added);
    expect(roundTrip.removed).toBe(d.removed);
  });

  it('normalises CRLF', () => {
    const d = diffBeforeAfter('a\r\nb', 'a\r\nc');
    expect(d.added).toBe(1);
    expect(d.removed).toBe(1);
  });
});

describe('diffPath', () => {
  it('prefers the new path', () => {
    expect(diffPath(parseUnifiedDiff('--- a/old\n+++ b/new\n@@ -1 +1 @@\n-a\n+b'))).toBe('new');
  });

  it('falls back to the old path', () => {
    expect(diffPath(parseUnifiedDiff('--- a/only\n@@ -1 +1 @@\n-a\n+b'))).toBe('only');
  });

  it('is undefined for a headerless diff', () => {
    expect(diffPath(parseUnifiedDiff('+a'))).toBeUndefined();
  });
});

describe('extractPatchBody', () => {
  it('pulls the updated file body out of a patch result', () => {
    expect(extractPatchBody('note\n<updated_file>\nconst a = 1;\n</updated_file>')).toBe('const a = 1;');
  });

  it('returns null when there is no wrapper', () => {
    expect(extractPatchBody('const a = 1;')).toBeNull();
    expect(extractPatchBody('')).toBeNull();
  });
});
