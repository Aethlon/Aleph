/**
 * `gitDiffSource` — the working-tree diff, as data.
 *
 * Two claims are under test, and both are load-bearing for something visible:
 *
 *  1. `changedLineMarks` reads the lines the editor tints out of the payload
 *     `git_diff` actually sends - including its two-stage layout, its banner
 *     lines, and its unprefixed `@@` headers. If this reads the wrong
 *     coordinate system the editor marks lines that did not change; if it
 *     mixes the two stages it marks lines that are not even in the file.
 *
 *  2. `headTextFromDiff` recovers the committed text by reverse-applying that
 *     same patch. This is the load that a real diff editor puts on it, and a
 *     wrong answer is worse than no answer: it is a plausible-looking file. So
 *     the tests here are mostly about the two ways it can fail - a patch that
 *     no longer matches the text, and a hunk that runs past the end of it - and
 *     about the one thing it gets to be approximate about (trailing
 *     whitespace, which `fetch_diff` has already thrown away).
 *
 * The fixtures are copied from the real payload's shape: `fetch_diff`
 * (backend/src/git/workspace.rs:98) prints only per-line content out of a
 * `DiffFormat::Patch` walk, so file and hunk headers arrive UNPREFIXED while
 * context/add/delete lines carry a `+`/`-`/` ` marker, and the two stages sit
 * under a banner each.
 */
import { describe, it, expect } from 'vitest';
import {
  changedLineMarks,
  gitDiffUnavailable,
  headTextFromDiff,
  NO_CHANGED_LINES,
  splitGitDiffStages,
} from '../gitDiffSource';

const UNSTAGED_BANNER = '-- unstaged ------------------------------';
const STAGED_BANNER = '-- staged --------------------------------';

function unstaged(...lines: string[]): string[] {
  return [UNSTAGED_BANNER, ...lines];
}

function staged(...lines: string[]): string[] {
  return [STAGED_BANNER, ...lines];
}

const CLEAN_PAYLOAD = ["No diff - file may be untracked. Use 'git add' to stage."];

describe('splitting the payload into stages', () => {
  it('routes each line to the stage its banner announced', () => {
    const payload = [
      ...unstaged('@@ -1,3 +1,3 @@', ' a', '-b', '+B'),
      // The backend separates the two stages with an empty line. Left in, the
      // shared parser would read it as a context line and shift every offset in
      // that hunk by one.
      '',
      ...staged('@@ -2,2 +2,2 @@', ' c', '+C'),
    ];
    const sections = splitGitDiffStages(payload);

    expect(sections.unstaged).toEqual(['@@ -1,3 +1,3 @@', ' a', '-b', '+B']);
    expect(sections.staged).toEqual(['@@ -2,2 +2,2 @@', ' c', '+C']);
  });

  it('treats a payload with no banner as belonging to neither stage', () => {
    // What the backend sends for a clean file, an untracked file, and a repo it
    // could not open are three different single lines with no banner. None of
    // them is a diff, and none of them may be read as one.
    const sections = splitGitDiffStages(CLEAN_PAYLOAD);
    expect(sections.unstaged).toEqual([]);
    expect(sections.staged).toEqual([]);
  });

  it('tells "no repository" apart from "no changes"', () => {
    expect(gitDiffUnavailable(['Could not open repository'])).toBe(true);
    expect(gitDiffUnavailable(CLEAN_PAYLOAD)).toBe(false);
    expect(gitDiffUnavailable(unstaged('@@ -1 +1 @@', '-a', '+b'))).toBe(false);
    expect(gitDiffUnavailable([])).toBe(false);
  });
});

describe('changed-line marks', () => {
  // HEAD: a=1, b=22, c=3   ?   workdir: a=1, b=2, b2=20, c=3, d=4
  const ONE_HUNK = unstaged(
    '@@ -1,3 +1,5 @@',
    ' const a = 1;',
    '-const b = 22;',
    '+const b = 2;',
    '+const b2 = 20;',
    ' const c = 3;',
    '+const d = 4;',
  );

  it('marks the added lines by their position in the BUFFER', () => {
    const marks = changedLineMarks(ONE_HUNK, 5);
    // newNo of each `+`: the file gained "b = 2" and "b2 = 20" at 2 and 3, and
    // "d = 4" at 5. These are the only lines that exist in the new document and
    // not in the old one.
    expect(marks.added).toEqual([2, 3, 5]);
    expect(marks.addedCount).toBe(3);
    expect(marks.removedCount).toBe(1);
    expect(marks.hunkCount).toBe(1);
    expect(marks.source).toBe('unstaged');
  });

  it('anchors a deletion on the line where the gap opens', () => {
    // A deleted line has no line of its own in the new document, so an "edited
    // lines" count built only from `+` lines would report nothing at all for a
    // pure deletion. The mark belongs on line 2 - the first new-side line the
    // hunk touches after the deletion consumed its counterpart.
    const marks = changedLineMarks(ONE_HUNK, 5);
    expect(marks.removed).toEqual([2]);
  });

  it('prefers the unstaged hunks, whose line numbers address the buffer', () => {
    // Both stages present: the workdir is the buffer, so the unstaged hunks are
    // the truthful answer and the staged ones - which index the INDEX - must not
    // be mixed in, even though they describe "changed since the last commit"
    // more completely.
    const both = [
      ...unstaged('@@ -1,1 +1,2 @@', ' head', '+work'),
      '',
      ...staged('@@ -1,1 +1,1 @@', '+staged'),
    ];
    const marks = changedLineMarks(both, 2);
    expect(marks.source).toBe('unstaged');
    expect(marks.added).toEqual([2]);
  });

  it('falls back to the staged hunks when nothing is unstaged', () => {
    // The file was `git add`ed, so the workdir and the index are the same
    // document and the staged hunks' coordinates ARE the buffer's.
    const marks = changedLineMarks(staged('@@ -1,1 +1,2 @@', ' head', '+staged'), 2);
    expect(marks.source).toBe('staged');
    expect(marks.added).toEqual([2]);
  });

  it('reports nothing for a file with no working-tree diff', () => {
    expect(changedLineMarks(CLEAN_PAYLOAD, 40)).toEqual(NO_CHANGED_LINES);
    expect(changedLineMarks([], 40)).toEqual(NO_CHANGED_LINES);
  });

  it('clamps to the document it is marking', () => {
    // A hunk header can name the line one past the end of a short buffer - a
    // trailing deletion, or a patch that was already stale. An out-of-range
    // decoration is dropped silently by monaco; an out-of-range entry in our own
    // count is not, so the clamp is what keeps the header honest.
    const marks = changedLineMarks(unstaged('@@ -1,4 +1,9 @@', ' a', '+b', '+c'), 2);
    expect(marks.added.every((line) => line >= 1 && line <= 2)).toBe(true);
    expect(marks.addedCount).toBe(marks.added.length);
  });

  it('handles a deletion at the very end of the file without running off it', () => {
    // HEAD had 3 lines, the workdir has 2: the deletion is the last thing in the
    // hunk, so the new-side cursor is one past the end of the document.
    const marks = changedLineMarks(unstaged('@@ -1,3 +1,2 @@', ' a', ' b', '-c'), 2);
    expect(marks.removed).toEqual([2]);
  });
});

describe('recovering the committed text', () => {
  const WORKTREE = 'const a = 1;\nconst b = 2;\nconst b2 = 20;\nconst c = 3;\nconst d = 4;';
  const HEAD = 'const a = 1;\nconst b = 22;\nconst c = 3;';
  const ONE_HUNK = unstaged(
    '@@ -1,3 +1,5 @@',
    ' const a = 1;',
    '-const b = 22;',
    '+const b = 2;',
    '+const b2 = 20;',
    ' const c = 3;',
    '+const d = 4;',
  );

  it('reverse-applies a single hunk to the exact committed text', () => {
    const result = headTextFromDiff(WORKTREE, ONE_HUNK);
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    expect(result.original).toBe(HEAD);
    expect(result.appliedHunks).toBe(1);
  });

  it('reverse-applies several hunks, newest first, so earlier offsets stay valid', () => {
    const worktree = 'alpha\nbeta\ngamma\ndelta\nepsilon\nzeta\neta\ntheta\niota\nkappa';
    const head = 'alpha\nbeta\nGAMMA\ndelta\nepsilon\nzeta\neta\nTHETA\niota\nkappa';
    const result = headTextFromDiff(
      worktree,
      unstaged(
        '@@ -1,6 +1,6 @@',
        ' alpha',
        ' beta',
        '-GAMMA',
        '+gamma',
        ' delta',
        ' epsilon',
        ' zeta',
        '@@ -5,6 +5,6 @@',
        ' epsilon',
        ' zeta',
        ' eta',
        '-THETA',
        '+theta',
        ' iota',
        ' kappa',
      ),
    );
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    // Two hunks at line 1 and line 5: applying the first before the second
    // would shift the second's offset and corrupt the file after it.
    expect(result.original).toBe(head);
    expect(result.appliedHunks).toBe(2);
  });

  it('walks workdir -> index -> HEAD when both stages are present', () => {
    // HEAD: one/TWO/three.  Staged: one/two/three.  Workdir: one/two/THREE.
    // The unstaged patch therefore has to be undone FIRST, because the staged
    // patch's line numbers are the index's, not the workdir's.
    const payload = [
      ...unstaged('@@ -1,3 +1,3 @@', ' one', ' two', '-three', '+THREE'),
      '',
      ...staged('@@ -1,3 +1,3 @@', ' one', '-TWO', '+two', ' three'),
    ];
    const result = headTextFromDiff('one\ntwo\nTHREE', payload);
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    expect(result.original).toBe('one\nTWO\nthree');
    expect(result.appliedHunks).toBe(2);
  });

  it('reports a brand-new file as an empty original', () => {
    // `git diff` for an added file is a single hunk with a zero-line old side.
    const result = headTextFromDiff('a\nb\n', unstaged('@@ -0,0 +1,2 @@', '+a', '+b'));
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    expect(result.original).toBe('');
  });

  it('preserves the trailing newline, because it is not a line', () => {
    // A file's final newline is not a line, so it cannot be an element of the
    // line array: `split` would invent an empty one and every hunk offset would
    // be off by one. It is carried beside the lines and put back on the way
    // out, so a buffer that ends in a newline reconstructs to a HEAD that does
    // too.
    const withNewline = headTextFromDiff('a\nc\n', unstaged('@@ -1,3 +1,2 @@', ' a', '-b', ' c'));
    expect(withNewline.ok && withNewline.original).toBe('a\nb\nc\n');
    const without = headTextFromDiff('a\nc', unstaged('@@ -1,3 +1,2 @@', ' a', '-b', ' c'));
    expect(without.ok && without.original).toBe('a\nb\nc');
  });

  it('tolerates the trailing whitespace the backend has already dropped', () => {
    // `fetch_diff` does `content.trim_end()` on every line, so a file with
    // trailing spaces can never verify byte-for-byte against its own patch. The
    // comparison is right-trimmed for that reason, and the reconstruction is
    // then right-trimmed on the lines it takes from the patch - the lines
    // OUTSIDE the hunks are copied from the text itself, untouched.
    const worktree = 'let a = 1;   \nlet c = 3;\t';
    const result = headTextFromDiff(
      worktree,
      unstaged('@@ -1,3 +1,2 @@', ' let a = 1;', '-let b = 2;', ' let c = 3;'),
    );
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    // The two context lines come back without their trailing spaces and tab,
    // because that is all the patch has. The deletion is still undone, which is
    // the part that has to be right.
    expect(result.original).toBe('let a = 1;\nlet b = 2;\nlet c = 3;');
  });

  it('recovers a hunk that sits after the offset its header claims', () => {
    // The header says line 1 and the block is really at line 3. Taking the
    // header's word for it would splice in the wrong place, so the block is
    // searched for from the claimed offset FORWARD - never backward, because a
    // false match earlier in the file would corrupt text the patch never
    // touched.
    const result = headTextFromDiff(
      'q\nr\nA\nB',
      unstaged('@@ -1,2 +1,2 @@', ' A', '-old', '+B'),
    );
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    expect(result.original).toBe('q\nr\nA\nold');
  });

  it('will not move a hunk BACKWARD to find a match', () => {
    // The mirror of the case above, and the reason the search is one-directional:
    // a block that matches only EARLIER in the file is a coincidence, and
    // splicing there would rewrite lines the patch says it did not touch.
    const result = headTextFromDiff(
      'A\nB\nq\nr',
      unstaged('@@ -3,2 +3,2 @@', ' A', '-old', '+B'),
    );
    expect(result).toEqual({ ok: false, reason: 'context-mismatch' });
  });

  it('refuses a patch that no longer matches the text', () => {
    // The user reverted the file, or saved something else, between git reading
    // it and this call. A diff built from a patch that does not match is worse
    // than no diff, so this is an error the caller shows rather than renders.
    // Same length as the hunk's new side, so the failure is a real mismatch and
    // not an out-of-range one.
    const result = headTextFromDiff('one\ntwo\nthree\nfour\nfive', ONE_HUNK);
    expect(result).toEqual({ ok: false, reason: 'context-mismatch' });
  });

  it('refuses a hunk that runs past the end of the text', () => {
    const result = headTextFromDiff('one line only', unstaged('@@ -1,9 +1,9 @@', ' one line only', '+more', '+more'));
    expect(result).toEqual({ ok: false, reason: 'out-of-range' });
  });

  it('distinguishes "nothing to compare" from "no repository" from "stale"', () => {
    expect(headTextFromDiff('a', CLEAN_PAYLOAD)).toEqual({ ok: false, reason: 'no-diff' });
    expect(headTextFromDiff('a', ['Could not open repository'])).toEqual({ ok: false, reason: 'unavailable' });
    expect(headTextFromDiff('a', [])).toEqual({ ok: false, reason: 'no-diff' });
  });

  it('is a pure function of its two inputs', () => {
    // The text it is handed is the live buffer, so a reconstruction that
    // retained any state between calls could corrupt the next diff. Two calls
    // with the same inputs must be indistinguishable.
    const first = headTextFromDiff(WORKTREE, ONE_HUNK);
    const second = headTextFromDiff(WORKTREE, ONE_HUNK);
    expect(first).toEqual(second);
  });
});
