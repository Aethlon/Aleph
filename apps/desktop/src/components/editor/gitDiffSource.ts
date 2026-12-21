/**
 * The working-tree diff, as data.
 *
 * Two products come out of ONE existing git call — `gitDiff` in
 * `lib/api/git.ts` (`git_diff` ? `git::workspace::fetch_diff`) - and nothing
 * here invents a backend command:
 *
 *  1. `changedLineMarks` — which lines of the buffer differ from the last
 *     commit, so the editor can tint them. The diff already carries the
 *     `+`/`-`/`@@` structure; the marks are read straight off it.
 *  2. `headTextFromDiff` — the HEAD side of a real diff editor. A diff editor
 *     needs TWO WHOLE FILES, and `fetch_diff` only sends a patch with five
 *     lines of context. The HEAD text is therefore recovered by reverse-
 *     applying the patch to the text we already hold (the buffer), which is
 *     what `patch -R` does and is exact: every line git reported is checked
 *     against the buffer before it is replaced, so a stale patch fails loudly
 *     instead of producing a plausible-looking wrong file.
 *
 * The payload is NOT plain `git diff` output, and that shapes everything here.
 * `fetch_diff` (backend/src/git/workspace.rs:98) prints with
 * `DiffFormat::Patch` but copies ONLY the per-line content out of the
 * callback, so a file's `---`/`+++` headers and each hunk's `@@` header survive
 * while everything else is reduced to a `+`/`-`/` ` prefix, and the two stages
 * it walks (index?workdir, then HEAD?index) are concatenated under a `--
 * unstaged --` / `-- staged --` banner each. So: split on the banner, then
 * hand each stage to the shared unified-diff parser.
 *
 * Line numbers are the delicate part. `fetch_diff` also does
 * `content.trim_end()` on every line, so the patch can never carry trailing
 * whitespace; every comparison below is therefore made on right-trimmed text,
 * and the only lines the reconstruction takes from the patch are the ones
 * inside a hunk. Everything outside a hunk is copied from the buffer itself,
 * byte for byte.
 *
 * Pure and DOM-free, so it is unit-testable without a monaco or a repo.
 */
import { parseUnifiedDiff, type ParsedDiff } from '../chat/diff';

export type GitDiffStage = 'unstaged' | 'staged';

const STAGE_BANNER = /^--\s*(unstaged|staged)\b/;
const REPO_UNAVAILABLE = /could not open repository/i;

/** True for the single-line payload `fetch_diff` sends when it cannot open the
 *  repo. Indistinguishable from "no changes" without this check. */
export function gitDiffUnavailable(lines: readonly string[]): boolean {
  return lines.length > 0 && !lines.some((l) => STAGE_BANNER.test(l)) && REPO_UNAVAILABLE.test(lines[0] ?? '');
}

/**
 * The two stages, split on the banners `fetch_diff` writes between them. A
 * payload with no banner contributes to neither, which is how a clean file, an
 * untracked file and a failed call all end up as "no hunks" — the callers treat
 * that as "nothing to show" rather than as an empty file.
 *
 * Blank lines are dropped, and that is not tidiness. `fetch_diff` separates the
 * two stages with a `String::new()`, and a bare empty line inside a hunk would
 * otherwise be read by the shared parser as a context line - which silently
 * shifts the hunk's new-side line count by one and makes every offset after it
 * wrong. Inside a hunk a blank source line always arrives MARKED (the backend
 * emits `" "`, `"+"` or `"-"` before the content), so an unmarked empty line can
 * only be the separator.
 */
export function splitGitDiffStages(lines: readonly string[]): Record<GitDiffStage, string[]> {
  const out: Record<GitDiffStage, string[]> = { unstaged: [], staged: [] };
  let current: GitDiffStage | null = null;
  for (const line of lines ?? []) {
    if (typeof line !== 'string' || line === '') continue;
    const banner = STAGE_BANNER.exec(line);
    if (banner) {
      current = banner[1] === 'staged' ? 'staged' : 'unstaged';
      continue;
    }
    if (current) out[current].push(line);
  }
  return out;
}

/**
 * The stage whose line numbers address the BUFFER. The workdir is the buffer,
 * so unstaged hunks are the truthful answer whenever there are any; the index
 * only equals the buffer when nothing is unstaged, which is exactly when the
 * staged hunks' coordinates are the buffer's too. A file that is both staged
 * and further edited is therefore marked from its unstaged hunks alone - the
 * staged hunks index the INDEX, not the document on screen, and mixing the two
 * coordinate systems would put marks on the wrong lines.
 */
function bufferDiff(stages: Record<GitDiffStage, string[]>): { diff: ParsedDiff; source: GitDiffStage | 'none' } {
  const unstaged = parseUnifiedDiff(stages.unstaged.join('\n'));
  if (unstaged.hunks.length > 0) return { diff: unstaged, source: 'unstaged' };
  const staged = parseUnifiedDiff(stages.staged.join('\n'));
  if (staged.hunks.length > 0) return { diff: staged, source: 'staged' };
  return { diff: unstaged, source: 'none' };
}

export interface ChangedLineMarks {
  /** 1-based lines of the buffer that the last commit does not contain. */
  added: number[];
  /**
   * 1-based lines of the buffer where the working tree removed content HEAD
   * had. A deletion has no line of its own in the new document, so the mark
   * goes on the line the gap opens at - otherwise a pure deletion (a removed
   * import, a deleted block) would be completely invisible.
   */
  removed: number[];
  addedCount: number;
  removedCount: number;
  hunkCount: number;
  /** Which stage the line numbers came from, or 'none'. */
  source: GitDiffStage | 'none';
}

export const NO_CHANGED_LINES: ChangedLineMarks = Object.freeze({
  added: [],
  removed: [],
  addedCount: 0,
  removedCount: 0,
  hunkCount: 0,
  source: 'none',
}) as ChangedLineMarks;

function dedupeSorted(values: number[]): number[] {
  return [...new Set(values)].sort((a, b) => a - b);
}

/**
 * Line marks for one parsed diff, clamped to a document of `lineCount` lines.
 * Clamping is not cosmetic: a hunk header can name a line one past the end of
 * a short buffer (a trailing deletion, or a patch that was already stale), and
 * an out-of-range decoration is silently dropped by monaco while an
 * out-of-range entry in our own count is not.
 */
function marksFromDiff(diff: ParsedDiff, lineCount: number): Omit<ChangedLineMarks, 'source'> {
  const added: number[] = [];
  const removed: number[] = [];
  const clamp = (line: number): number => Math.min(Math.max(1, line), Math.max(1, lineCount));
  for (const hunk of diff.hunks) {
    // Walks the hunk the way the patch advances the new-side cursor: context
    // and additions consume a line, deletions do not, so the cursor when a
    // deletion is seen IS the line the gap opens at.
    let cursor = hunk.newStart;
    for (const line of hunk.lines) {
      if (line.kind === 'del') {
        removed.push(clamp(cursor));
        continue;
      }
      if (line.kind === 'add' && typeof line.newNo === 'number') added.push(clamp(line.newNo));
      cursor += 1;
    }
  }
  const a = dedupeSorted(added);
  const r = dedupeSorted(removed);
  return {
    added: a,
    removed: r,
    addedCount: a.length,
    removedCount: r.length,
    hunkCount: diff.hunks.length,
  };
}

/** Line marks for the buffer, from a raw `gitDiff` payload. */
export function changedLineMarks(
  lines: readonly string[],
  lineCount: number,
): ChangedLineMarks {
  const { diff, source } = bufferDiff(splitGitDiffStages(lines));
  if (source === 'none' || diff.hunks.length === 0) return { ...NO_CHANGED_LINES };
  return { ...marksFromDiff(diff, lineCount), source };
}

// -- HEAD reconstruction -------------------------------------------------------

export type HeadTextFailure = 'no-diff' | 'unavailable' | 'context-mismatch' | 'out-of-range';

export type HeadTextResult =
  | { ok: true; original: string; appliedHunks: number }
  | { ok: false; reason: HeadTextFailure };

interface SplitText {
  lines: string[];
  /** Whether the source ended with a newline. A file's trailing newline is not
   *  a line, so it is carried separately instead of becoming a phantom final
   *  element that every hunk offset would be off by. */
  finalNewline: boolean;
}

function splitText(src: string): SplitText {
  if (src === '') return { lines: [], finalNewline: false };
  const normalised = src.replace(/\r\n?/g, '\n');
  if (normalised.endsWith('\n')) {
    return { lines: normalised.slice(0, -1).split('\n'), finalNewline: true };
  }
  return { lines: normalised.split('\n'), finalNewline: false };
}

function joinText(split: SplitText, lines: string[]): string {
  if (lines.length === 0) return '';
  return lines.join('\n') + (split.finalNewline ? '\n' : '');
}

/** The patch never carries trailing whitespace (`trim_end()` upstream), so
 *  every comparison strips it first. */
function rtrim(text: string): string {
  return text.replace(/[ \t]+$/, '');
}

function looseEqual(a: readonly string[], b: readonly string[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (rtrim(a[i] ?? '') !== rtrim(b[i] ?? '')) return false;
  }
  return true;
}

interface HunkBody {
  at: number;
  newBody: string[];
  oldBody: string[];
}

/** The two sides of one hunk, in file order, with the patch's new-side offset
 *  turned into a 0-based index into `lines`. */
function hunkBodies(diff: ParsedDiff): HunkBody[] {
  return diff.hunks.map((hunk) => ({
    at: hunk.newStart - 1,
    newBody: hunk.lines.filter((l) => l.kind !== 'del').map((l) => rtrim(l.text)),
    oldBody: hunk.lines.filter((l) => l.kind !== 'add').map((l) => rtrim(l.text)),
  }));
}

/**
 * Replace each hunk's new-side block with its old-side block, newest hunk
 * first so that every earlier offset stays valid. The block is verified
 * against the document before it is touched: at git's own offset first, then
 * at the first exact match at or after it. A patch that matches nowhere means
 * the text no longer matches what git saw, and the caller is told so rather
 * than handed a file that is confidently wrong.
 */
function reverseApply(lines: string[], bodies: HunkBody[]): HeadTextFailure | null {
  const ordered = [...bodies].sort((a, b) => b.at - a.at);
  for (const body of ordered) {
    const count = body.newBody.length;
    if (body.at < 0 || body.at + count > lines.length) return 'out-of-range';
    let at = body.at;
    if (!looseEqual(lines.slice(at, at + count), body.newBody)) {
      const found = indexOfBlock(lines, body.newBody, at);
      if (found < 0) return 'context-mismatch';
      at = found;
    }
    lines.splice(at, count, ...body.oldBody);
  }
  return null;
}

/** First exact (right-trimmed) occurrence of `block` at or after `from`. */
function indexOfBlock(lines: string[], block: string[], from: number): number {
  if (block.length === 0) return -1;
  for (let i = Math.max(0, from); i + block.length <= lines.length; i++) {
    if (looseEqual(lines.slice(i, i + block.length), block)) return i;
  }
  return -1;
}

/**
 * The HEAD text for `afterText`, recovered by reverse-applying the same patch
 * the editor is about to show. Both stages are applied when both are present:
 * the unstaged patch takes workdir ? index, and the staged patch then takes
 * index ? HEAD. Applying only the unstaged patch would compare the buffer
 * against the INDEX, which is a different question from "what did the last
 * commit say".
 */
export function headTextFromDiff(
  afterText: string,
  lines: readonly string[],
): HeadTextResult {
  if (gitDiffUnavailable(lines)) return { ok: false, reason: 'unavailable' };
  const stages = splitGitDiffStages(lines);
  const unstaged = parseUnifiedDiff(stages.unstaged.join('\n'));
  const staged = parseUnifiedDiff(stages.staged.join('\n'));
  if (unstaged.hunks.length === 0 && staged.hunks.length === 0) return { ok: false, reason: 'no-diff' };

  const split = splitText(afterText);
  const working = [...split.lines];
  let applied = 0;
  if (unstaged.hunks.length > 0) {
    const failure = reverseApply(working, hunkBodies(unstaged));
    if (failure) return { ok: false, reason: failure };
    applied += unstaged.hunks.length;
  }
  if (staged.hunks.length > 0) {
    const failure = reverseApply(working, hunkBodies(staged));
    if (failure) return { ok: false, reason: failure };
    applied += staged.hunks.length;
  }
  return { ok: true, original: joinText(split, working), appliedHunks: applied };
}
