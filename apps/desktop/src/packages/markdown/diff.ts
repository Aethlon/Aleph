/**
 * HARU canonical diff model and parsers (pure, no React).
 *
 * This is the ONE diff implementation in the frontend. Every diff surface -
 * chat fences and tool cards, the Review pane, the Prototype Diff tab, the
 * Changed-files summary and the Monaco diff header - renders the model defined
 * here, and the two historical adapters (`components/chat/diff.ts` and
 * `agent-window/review/diff.ts`) re-export or project it instead of parsing
 * patch text themselves.
 *
 * Three inputs matter:
 *   1. unified diff text, as produced by `git diff` / `git_diff` tool output
 *   2. a before/after text pair, as produced by `apply_patch` results and the
 *      write/edit tools
 *   3. snapshot text pairs from the thread review fallback
 *
 * Everything is dependency-free so it can be unit tested without a DOM, and
 * every entry point is bounded: the patch parser stops at explicit line/char
 * limits and the LCS fallback refuses to allocate a quadratic table.
 */

// ── the model ────────────────────────────────────────────────────────────────

export type DiffLineKind = 'add' | 'del' | 'ctx' | 'meta';

export interface DiffLine {
  kind: DiffLineKind;
  /** Line body WITHOUT the leading +/-/space marker. */
  text: string;
  /** 1-based line number in the "before" document, when known. */
  oldNo?: number;
  /** 1-based line number in the "after" document, when known. */
  newNo?: number;
  /** The source marked this line as having no trailing newline. */
  noNewline?: boolean;
}

export interface DiffHunk {
  /** The raw `@@ -a,b +c,d @@` header, or a synthesised one. */
  header: string;
  oldStart: number;
  oldLines: number;
  newStart: number;
  newLines: number;
  lines: DiffLine[];
}

export type DiffFileStatus = 'modified' | 'added' | 'deleted' | 'renamed' | 'copied';

export interface DiffStats {
  additions: number;
  deletions: number;
}

export interface DiffFile extends DiffStats {
  /** Path on the "before" side; absent for a new file. */
  oldPath?: string;
  /** Path on the "after" side; absent for a deleted file. */
  newPath?: string;
  /** Display path: the new side when present, else the old side. */
  path: string;
  status: DiffFileStatus;
  /** Binary payload (git binary patch or "Binary files ... differ"). */
  binary: boolean;
  hunks: DiffHunk[];
  /** This file's content hit the parser's size ceiling. */
  truncated?: boolean;
}

export interface ParsedDiff {
  /** Canonical per-file view. Always populated by the parsers. */
  files: DiffFile[];
  /**
   * Flattened hunk view. It is a projection of `files` (the hunk objects are
   * shared by reference), kept because the editor changed-line marks and the
   * chat diff card consume a flat hunk list.
   */
  hunks: DiffHunk[];
  /** First file's paths, kept for the single-file callers. */
  oldPath?: string;
  newPath?: string;
  added: number;
  removed: number;
  /** True when the source text contained no file header before its first hunk. */
  headerless: boolean;
  /** The parser stopped at its size ceiling; what is here is a prefix. */
  truncated?: boolean;
}

export interface DiffParseLimits {
  /** Maximum hunk lines retained. Default 100_000. */
  maxLines?: number;
  /** Maximum files retained. Default 2_000. */
  maxFiles?: number;
  /** Maximum characters of hunk text + headers retained. Default 8_000_000. */
  maxChars?: number;
}

export const DEFAULT_DIFF_LIMITS = {
  maxLines: 100_000,
  maxFiles: 2_000,
  maxChars: 8_000_000,
} as const;

const HUNK_RE = /^@@+ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/;

function emptyDiff(): ParsedDiff {
  return { files: [], hunks: [], added: 0, removed: 0, headerless: false };
}

/** Strip the `a/`/`b/` prefix git puts on diff paths and the timestamp suffix. */
function cleanPath(raw: string): string | undefined {
  let p = raw.trim();
  const tab = p.indexOf('\t');
  if (tab !== -1) p = p.slice(0, tab);
  if (p.length >= 2 && p.startsWith('"') && p.endsWith('"')) p = p.slice(1, -1);
  p = p.replace(/^[ab]\//, '');
  if (!p || p === '/dev/null') return undefined;
  return p;
}

/** Cheap sniff: does this tool output look like a diff at all? */
export function looksLikeDiff(text: string): boolean {
  if (!text) return false;
  if (/^(?:diff --git |index [0-9a-f]{7,}|--- |\+\+\+ |@@ )/m.test(text)) return true;
  return false;
}

/**
 * Walk a string line by line without materialising `split('\n')`.
 *
 * Handles CRLF, a missing final newline, and a lone trailing newline (which is
 * a terminator, not an extra empty line). `visit` returns `false` to stop.
 */
function eachLine(src: string, visit: (line: string) => boolean | void): void {
  let start = 0;
  while (start < src.length) {
    const nl = src.indexOf('\n', start);
    const end = nl === -1 ? src.length : nl;
    let line = src.slice(start, end);
    if (line.endsWith('\r')) line = line.slice(0, -1);
    if (visit(line) === false) return;
    if (nl === -1) return;
    start = nl + 1;
  }
}

/** Split `diff --git`'s two paths, tolerating git's quoted names. */
function splitGitPaths(rest: string): [string, string] | null {
  const tokens: string[] = [];
  let i = 0;
  while (i < rest.length && tokens.length < 2) {
    while (rest[i] === ' ') i += 1;
    if (i >= rest.length) break;
    if (rest[i] === '"') {
      let j = i + 1;
      let out = '';
      while (j < rest.length) {
        if (rest[j] === '\\' && j + 1 < rest.length) {
          out += rest[j + 1];
          j += 2;
          continue;
        }
        if (rest[j] === '"') {
          j += 1;
          break;
        }
        out += rest[j];
        j += 1;
      }
      tokens.push(out);
      i = j;
    } else {
      let j = rest.indexOf(' ', i);
      if (j === -1) j = rest.length;
      tokens.push(rest.slice(i, j));
      i = j;
    }
  }
  return tokens.length === 2 ? [tokens[0], tokens[1]] : null;
}

function makeFile(): DiffFile {
  return {
    path: '',
    status: 'modified',
    binary: false,
    hunks: [],
    additions: 0,
    deletions: 0,
  };
}

function synthesizeHunk(lines: DiffLine[]): DiffHunk {
  return {
    header: '@@ -1 +1 @@',
    oldStart: 1,
    oldLines: lines.filter((l) => l.kind !== 'add').length,
    newStart: 1,
    newLines: lines.filter((l) => l.kind !== 'del').length,
    lines,
  };
}

/** Project the file list for callers holding a hand-built legacy `ParsedDiff`. */
export function diffFiles(diff: ParsedDiff): DiffFile[] {
  if (diff.files.length > 0) return diff.files;
  if (diff.hunks.length === 0) return [];
  const file = makeFile();
  file.oldPath = diff.oldPath;
  file.newPath = diff.newPath;
  file.path = diff.newPath || diff.oldPath || '';
  file.status =
    diff.oldPath && !diff.newPath ? 'deleted' : !diff.oldPath && diff.newPath ? 'added' : 'modified';
  file.hunks = diff.hunks;
  file.additions = diff.added;
  file.deletions = diff.removed;
  return [file];
}

function project(files: DiffFile[], headerless: boolean, truncated: boolean): ParsedDiff {
  const hunks: DiffHunk[] = [];
  let added = 0;
  let removed = 0;
  for (const file of files) {
    for (const hunk of file.hunks) hunks.push(hunk);
    added += file.additions;
    removed += file.deletions;
  }
  const first = files[0];
  return {
    files,
    hunks,
    oldPath: first?.oldPath,
    newPath: first?.newPath,
    added,
    removed,
    headerless,
    ...(truncated ? { truncated: true } : {}),
  };
}

// ── unified patch parser ─────────────────────────────────────────────────────

/**
 * Parse unified diff text into the canonical model.
 *
 * Tolerates:
 *   - `diff --git` / `index` / `---` / `+++` preamble lines
 *   - several files in one payload (each becomes its own `DiffFile`)
 *   - CRLF and a missing final newline
 *   - `\ No newline at end of file`
 *   - hunks with omitted line counts (`@@ -1 +1 @@`)
 *   - a diff that starts straight at the first hunk (no file headers)
 *   - rename / copy / new / deleted / binary markers
 *
 * Bounded: stops at `maxLines`, `maxFiles` or `maxChars` (see
 * `DEFAULT_DIFF_LIMITS`) and flags the result `truncated` instead of growing
 * with pathological input.
 */
export function parseUnifiedDiff(text: string, limits: DiffParseLimits = {}): ParsedDiff {
  if (!text) return emptyDiff();

  const maxLines = limits.maxLines ?? DEFAULT_DIFF_LIMITS.maxLines;
  const maxFiles = limits.maxFiles ?? DEFAULT_DIFF_LIMITS.maxFiles;
  const maxChars = limits.maxChars ?? DEFAULT_DIFF_LIMITS.maxChars;

  const files: DiffFile[] = [];
  let current: DiffFile | null = null;
  let currentFromGitHeader = false;
  let hunk: DiffHunk | null = null;
  let oldNo = 0;
  let newNo = 0;
  let oldRemaining = 0;
  let newRemaining = 0;
  let retainedLines = 0;
  let retainedChars = 0;
  let truncated = false;
  let sawHunk = false;
  let sawFileHeader = false;
  let headerless = false;
  let binaryPayload = false;
  let explicitNew = false;
  let explicitDeleted = false;
  let renameFrom: string | undefined;
  let renameTo: string | undefined;
  let copyFrom: string | undefined;
  let copyTo: string | undefined;

  const flushHunk = () => {
    hunk = null;
  };

  const finishFile = () => {
    if (!current) return;
    const f = current;
    current = null;
    if (!f.hunks.length && !f.binary && !f.oldPath && !f.newPath && !f.path) return;
    if (renameFrom !== undefined || renameTo !== undefined) f.status = 'renamed';
    else if (copyFrom !== undefined || copyTo !== undefined) f.status = 'copied';
    else if (explicitNew || (f.oldPath === undefined && f.newPath !== undefined)) f.status = 'added';
    else if (explicitDeleted || (f.newPath === undefined && f.oldPath !== undefined)) f.status = 'deleted';
    else f.status = 'modified';
    f.path = f.newPath || f.oldPath || '';
    if (files.length >= maxFiles) {
      truncated = true;
      f.truncated = true;
      return;
    }
    files.push(f);
  };

  const startFile = (fromGitHeader: boolean) => {
    flushHunk();
    finishFile();
    current = makeFile();
    currentFromGitHeader = fromGitHeader;
    explicitNew = false;
    explicitDeleted = false;
    renameFrom = undefined;
    renameTo = undefined;
    copyFrom = undefined;
    copyTo = undefined;
  };

  const ensureFile = () => {
    if (!current) startFile(false);
    return current as DiffFile;
  };

  const appendLine = (kind: DiffLineKind, body: string): boolean => {
    if (!hunk || !current) return true;
    if (retainedLines >= maxLines || retainedChars + body.length > maxChars) {
      truncated = true;
      current.truncated = true;
      return false;
    }
    const line: DiffLine = { kind, text: body };
    if (kind === 'add') {
      line.newNo = newNo++;
      current.additions += 1;
      newRemaining -= 1;
    } else if (kind === 'del') {
      line.oldNo = oldNo++;
      current.deletions += 1;
      oldRemaining -= 1;
    } else if (kind === 'ctx') {
      line.oldNo = oldNo++;
      line.newNo = newNo++;
      oldRemaining -= 1;
      newRemaining -= 1;
    }
    hunk.lines.push(line);
    retainedLines += 1;
    retainedChars += body.length;
    return true;
  };

  eachLine(text, (line) => {
    if (binaryPayload) {
      if (line.startsWith('diff --git ')) binaryPayload = false;
      else return true;
    }

    // A new file header always wins, even mid-hunk.
    if (line.startsWith('diff --git ')) {
      if (files.length >= maxFiles) {
        truncated = true;
        return false;
      }
      startFile(true);
      sawFileHeader = true;
      const pair = splitGitPaths(line.slice('diff --git '.length));
      if (pair) {
        current!.oldPath = cleanPath(pair[0]);
        current!.newPath = cleanPath(pair[1]);
      }
      return true;
    }

    const exhausted = !hunk || (oldRemaining <= 0 && newRemaining <= 0);

    // A hunk header. `@@` inside a hunk body would be a context line and is
    // therefore prefixed by a space in valid unified diff.
    const hm = HUNK_RE.exec(line);
    if (hm) {
      const file = ensureFile();
      if (!sawFileHeader && !sawHunk) headerless = true;
      sawHunk = true;
      oldNo = parseInt(hm[1], 10);
      newNo = parseInt(hm[3], 10);
      oldRemaining = hm[2] === undefined ? 1 : parseInt(hm[2], 10);
      newRemaining = hm[4] === undefined ? 1 : parseInt(hm[4], 10);
      const h: DiffHunk = {
        header: line,
        oldStart: oldNo,
        oldLines: oldRemaining,
        newStart: newNo,
        newLines: newRemaining,
        lines: [],
      };
      retainedChars += h.header.length;
      file.hunks.push(h);
      hunk = h;
      return true;
    }

    // File headers only when the current hunk is finished (a `--- ` line with
    // remaining counts is a deletion whose body starts with `-- `).
    if (exhausted && line.startsWith('--- ')) {
      if (
        !current ||
        current.hunks.length > 0 ||
        (!currentFromGitHeader && current.oldPath !== undefined && current.newPath !== undefined)
      ) {
        if (files.length >= maxFiles) {
          truncated = true;
          return false;
        }
        startFile(false);
      }
      sawFileHeader = true;
      const file = ensureFile();
      const oldPath = cleanPath(line.slice(4));
      if (oldPath === undefined) {
        file.oldPath = undefined;
        explicitNew = true;
      } else {
        file.oldPath = oldPath;
      }
      return true;
    }
    if (exhausted && line.startsWith('+++ ')) {
      sawFileHeader = true;
      const file = ensureFile();
      const newPath = cleanPath(line.slice(4));
      if (newPath === undefined) {
        file.newPath = undefined;
        explicitDeleted = true;
      } else {
        file.newPath = newPath;
      }
      return true;
    }

    if (hunk) {
      if (line.startsWith('\\')) {
        const last = hunk.lines[hunk.lines.length - 1];
        if (last) last.noNewline = true;
        return true;
      }
      if (line.startsWith('index ')) {
        flushHunk();
        return true;
      }
      const marker = line[0];
      // Body markers keep going even past the declared counts: hand-written
      // patches overrun their header, and dropping the tail would lose lines.
      if (marker === '+' || marker === '-' || marker === ' ' || line === '') {
        return appendLine(marker === '+' ? 'add' : marker === '-' ? 'del' : 'ctx', line.slice(1));
      }
      // Unexpected content inside a hunk - keep it visible rather than dropping.
      if (!exhausted) return appendLine('meta', line);
      flushHunk();
    }

    // Between hunks / preamble.
    flushHunk();

    if (line.startsWith('rename from ')) {
      ensureFile();
      renameFrom = cleanPath(line.slice('rename from '.length));
      current!.oldPath = renameFrom ?? current!.oldPath;
      return true;
    }
    if (line.startsWith('rename to ')) {
      ensureFile();
      renameTo = cleanPath(line.slice('rename to '.length));
      current!.newPath = renameTo ?? current!.newPath;
      return true;
    }
    if (line.startsWith('copy from ')) {
      ensureFile();
      copyFrom = cleanPath(line.slice('copy from '.length));
      current!.oldPath = copyFrom ?? current!.oldPath;
      return true;
    }
    if (line.startsWith('copy to ')) {
      ensureFile();
      copyTo = cleanPath(line.slice('copy to '.length));
      current!.newPath = copyTo ?? current!.newPath;
      return true;
    }
    if (line.startsWith('new file mode')) {
      ensureFile();
      explicitNew = true;
      return true;
    }
    if (line.startsWith('deleted file mode')) {
      ensureFile();
      explicitDeleted = true;
      return true;
    }
    if (line.startsWith('Binary files ') || line === 'GIT binary patch') {
      const file = ensureFile();
      file.binary = true;
      if (line === 'GIT binary patch') binaryPayload = true;
      else {
        const m = /^Binary files (.+) and (.+) differ$/.exec(line);
        if (m) {
          file.oldPath = cleanPath(m[1]) ?? file.oldPath;
          file.newPath = cleanPath(m[2]) ?? file.newPath;
        }
      }
      return true;
    }
    // index / mode / similarity / literal metadata carries no model state.
    return true;
  });

  finishFile();

  // Headerless / hunk-less payload: still try to salvage a +/- body.
  const hasBinary = files.some((f) => f.binary);
  const hasHunk = files.some((f) => f.hunks.length > 0);
  if (!hasHunk && !hasBinary) {
    const salvaged = salvageBody(text, maxLines, maxChars);
    if (salvaged) {
      let file = files[files.length - 1];
      if (!file) {
        file = makeFile();
        files.push(file);
      }
      file.hunks.push(synthesizeHunk(salvaged.lines));
      file.additions += salvaged.added;
      file.deletions += salvaged.removed;
      file.path = file.newPath || file.oldPath || '';
      headerless = true;
    }
  }

  return project(files, headerless, truncated);
}

/** Salvage `+`/`-` lines from output that has no `@@` header (e.g. a patch
 *  applied by the agent that only echoes the changed lines). */
function salvageBody(
  src: string,
  maxLines: number,
  maxChars: number,
): { lines: DiffLine[]; added: number; removed: number } | null {
  const out: DiffLine[] = [];
  let added = 0;
  let removed = 0;
  let chars = 0;
  let sawMarker = false;
  eachLine(src, (l) => {
    if (l.startsWith('+++') || l.startsWith('---')) return true;
    if (!l.startsWith('+') && !l.startsWith('-')) return true;
    sawMarker = true;
    if (out.length >= maxLines || chars + l.length > maxChars) return false;
    const kind: DiffLineKind = l.startsWith('+') ? 'add' : 'del';
    if (kind === 'add') added += 1;
    else removed += 1;
    out.push({ kind, text: l.slice(1) });
    chars += l.length;
    return true;
  });
  return sawMarker ? { lines: out, added, removed } : null;
}

// ── before/after document diff ──────────────────────────────────────────────

interface Op {
  kind: 'ctx' | 'del' | 'add';
  text: string;
}

/** Split a document into lines; an empty document has zero lines. */
function splitText(src: string): string[] {
  if (!src) return [];
  return src.replace(/\r\n?/g, '\n').split('\n');
}

/**
 * Longest-common-subsequence line diff. The common prefix and suffix are
 * trimmed first (the common case for a one-hunk edit). The table is capped:
 * callers decide the ceiling and fall back to a replace-all block rather than
 * freezing the UI on two huge files.
 */
function lcsDiff(a: string[], b: string[]): Op[] {
  const n = a.length;
  const m = b.length;
  if (n === 0 && m === 0) return [];
  if (n === 0) return b.map((text) => ({ kind: 'add' as const, text }));
  if (m === 0) return a.map((text) => ({ kind: 'del' as const, text }));

  // table[i][j] = LCS length of a[i..], b[j..]; built as a flat matrix so the
  // backtrack is trivial. Bounded by the caller.
  const width = m + 1;
  const table = new Int32Array((n + 1) * width);
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      table[i * width + j] =
        a[i] === b[j]
          ? table[(i + 1) * width + (j + 1)] + 1
          : Math.max(table[(i + 1) * width + j], table[i * width + (j + 1)]);
    }
  }
  const ops: Op[] = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (a[i] === b[j]) {
      ops.push({ kind: 'ctx', text: a[i] });
      i++;
      j++;
    } else if (table[(i + 1) * width + j] >= table[i * width + (j + 1)]) {
      ops.push({ kind: 'del', text: a[i] });
      i++;
    } else {
      ops.push({ kind: 'add', text: b[j] });
      j++;
    }
  }
  while (i < n) ops.push({ kind: 'del', text: a[i++] });
  while (j < m) ops.push({ kind: 'add', text: b[j++] });
  return ops;
}

const LCS_MAX_CELLS = 4_000_000;

interface DiffCore {
  prefix: string[];
  ops: Op[];
  suffix: string[];
}

function diffCore(before: string, after: string): DiffCore {
  const a = splitText(before);
  const b = splitText(after);
  let lo = 0;
  while (lo < a.length && lo < b.length && a[lo] === b[lo]) lo++;
  let ao = a.length;
  let bo = b.length;
  while (ao > lo && bo > lo && a[ao - 1] === b[bo - 1]) {
    ao--;
    bo--;
  }
  const midA = a.slice(lo, ao);
  const midB = b.slice(lo, bo);
  const ops: Op[] =
    midA.length * midB.length > LCS_MAX_CELLS
      ? [...midA.map((text): Op => ({ kind: 'del', text })), ...midB.map((text): Op => ({ kind: 'add', text }))]
      : lcsDiff(midA, midB);
  return { prefix: a.slice(0, lo), ops, suffix: a.slice(ao) };
}

const CONTEXT_LINES = 3;

/**
 * Diff two documents with `CONTEXT_LINES` of context, grouped into hunks.
 * Used when we hold both revisions rather than a pre-rendered patch.
 */
export function diffBeforeAfter(before: string, after: string): ParsedDiff {
  const { prefix, ops, suffix } = diffCore(before, after);
  const pre = prefix.slice(Math.max(0, prefix.length - CONTEXT_LINES));
  const post = suffix.slice(0, CONTEXT_LINES);

  const lines: DiffLine[] = [];
  let oldNo = prefix.length - pre.length + 1;
  let newNo = oldNo;
  for (const text of pre) lines.push({ kind: 'ctx', text, oldNo: oldNo++, newNo: newNo++ });
  for (const op of ops) {
    if (op.kind === 'ctx') lines.push({ kind: 'ctx', text: op.text, oldNo: oldNo++, newNo: newNo++ });
    else if (op.kind === 'del') lines.push({ kind: 'del', text: op.text, oldNo: oldNo++ });
    else lines.push({ kind: 'add', text: op.text, newNo: newNo++ });
  }
  for (const text of post) lines.push({ kind: 'ctx', text, oldNo: oldNo++, newNo: newNo++ });

  const hunks = groupIntoHunks(lines);
  const file = makeFile();
  file.hunks = hunks;
  file.additions = hunks.reduce((n, h) => n + h.lines.filter((l) => l.kind === 'add').length, 0);
  file.deletions = hunks.reduce((n, h) => n + h.lines.filter((l) => l.kind === 'del').length, 0);
  return project(hunks.length ? [file] : [], false, false);
}

/**
 * Full-document diff for the Review snapshot fallback: every unchanged line is
 * kept (no hunk grouping) so the pane reads like the file, and the renderer
 * windows the result. One synthetic hunk carries the lines.
 */
export function diffDocumentLines(before: string, after: string): DiffLine[] {
  const { prefix, ops, suffix } = diffCore(before, after);
  const lines: DiffLine[] = [];
  let oldNo = 1;
  let newNo = 1;
  for (const text of prefix) lines.push({ kind: 'ctx', text, oldNo: oldNo++, newNo: newNo++ });
  for (const op of ops) {
    if (op.kind === 'ctx') lines.push({ kind: 'ctx', text: op.text, oldNo: oldNo++, newNo: newNo++ });
    else if (op.kind === 'del') lines.push({ kind: 'del', text: op.text, oldNo: oldNo++ });
    else lines.push({ kind: 'add', text: op.text, newNo: newNo++ });
  }
  for (const text of suffix) lines.push({ kind: 'ctx', text, oldNo: oldNo++, newNo: newNo++ });
  return lines;
}

/** `diffDocumentLines` wrapped as a canonical single-file diff. */
export function diffDocuments(before: string, after: string): ParsedDiff {
  const lines = diffDocumentLines(before, after);
  if (!lines.length) return emptyDiff();
  const hunk: DiffHunk = {
    header: `@@ -1,${lines.filter((l) => l.kind !== 'add').length} +1,${lines.filter((l) => l.kind !== 'del').length} @@`,
    oldStart: 1,
    oldLines: lines.filter((l) => l.kind !== 'add').length,
    newStart: 1,
    newLines: lines.filter((l) => l.kind !== 'del').length,
    lines,
  };
  const file = makeFile();
  file.hunks = [hunk];
  file.additions = lines.filter((l) => l.kind === 'add').length;
  file.deletions = lines.filter((l) => l.kind === 'del').length;
  return project([file], false, false);
}

/** Split a flat line run into hunks, cutting on runs of >2 context lines. */
function groupIntoHunks(lines: DiffLine[]): DiffHunk[] {
  const changed = (i: number) => lines[i].kind === 'add' || lines[i].kind === 'del';

  const keep = new Set<number>();
  for (let i = 0; i < lines.length; i++) {
    if (!changed(i)) continue;
    for (let k = Math.max(0, i - CONTEXT_LINES); k <= Math.min(lines.length - 1, i + CONTEXT_LINES); k++) keep.add(k);
  }
  if (!keep.size) return [];

  const hunks: DiffHunk[] = [];
  let i = 0;
  while (i < lines.length) {
    if (!keep.has(i)) {
      i++;
      continue;
    }
    const start = i;
    while (i < lines.length && keep.has(i)) i++;
    const body = lines.slice(start, i);
    const firstOld = body.find((l) => l.oldNo !== undefined)?.oldNo;
    const firstNew = body.find((l) => l.newNo !== undefined)?.newNo;
    const oldCount = body.filter((l) => l.kind !== 'add').length;
    const newCount = body.filter((l) => l.kind !== 'del').length;
    hunks.push({
      header: `@@ -${firstOld ?? 1},${oldCount} +${firstNew ?? 1},${newCount} @@`,
      oldStart: firstOld ?? 1,
      oldLines: oldCount,
      newStart: firstNew ?? 1,
      newLines: newCount,
      lines: body,
    });
  }
  return hunks;
}

// ── projections and small helpers ───────────────────────────────────────────

export interface DiffRowPair {
  left: DiffLine | null;
  right: DiffLine | null;
}

/**
 * Side-by-side rows. Deletions and additions are paired inside each run so a
 * one-line replacement reads as two columns rather than two stacked rows.
 * `maxRows` bounds the projection for windowed rendering.
 */
export function splitHunkRows(hunk: DiffHunk, maxRows = Number.MAX_SAFE_INTEGER): DiffRowPair[] {
  const rows: DiffRowPair[] = [];
  let i = 0;
  const lines = hunk.lines;
  while (i < lines.length && rows.length < maxRows) {
    const line = lines[i];
    if (line.kind === 'ctx' || line.kind === 'meta') {
      rows.push({ left: line, right: line });
      i++;
      continue;
    }
    const dels: DiffLine[] = [];
    const adds: DiffLine[] = [];
    while (i < lines.length && lines[i].kind === 'del') dels.push(lines[i++]);
    while (i < lines.length && lines[i].kind === 'add') adds.push(lines[i++]);
    const n = Math.max(dels.length, adds.length);
    for (let k = 0; k < n && rows.length < maxRows; k++) rows.push({ left: dels[k] ?? null, right: adds[k] ?? null });
    // A run that is neither del nor add (meta) must not stall the loop.
    if (dels.length === 0 && adds.length === 0) i++;
  }
  return rows;
}

export interface InlineSegment {
  kind: 'same' | 'add' | 'del';
  text: string;
}

/** @deprecated Use `InlineSegment`; kept for the historical word-diff name. */
export type WordSegment = InlineSegment;

export interface InlineDiff {
  before: InlineSegment[];
  after: InlineSegment[];
}

/** @deprecated Use `InlineDiff`. */
export type WordDiff = InlineDiff;

const WORD_TOKEN_RE = /[A-Za-z0-9_$]+|\s+|[^A-Za-z0-9_$\s]/g;
const WORD_DIFF_MAX_TOKENS = 2_000;
const WORD_DIFF_MAX_CELLS = 250_000;

function tokenizeWords(text: string): string[] {
  return text.match(WORD_TOKEN_RE) ?? [];
}

function pushSegment(list: InlineSegment[], kind: InlineSegment['kind'], text: string): void {
  if (!text) return;
  const last = list[list.length - 1];
  if (last && last.kind === kind) last.text += text;
  else list.push({ kind, text });
}

/**
 * Word-level diff for a changed line pair. Bounded: long lines and large token
 * products fall back to a common-prefix/suffix split instead of an LCS table.
 */
export function diffWords(before: string, after: string): InlineDiff {
  const out: InlineDiff = { before: [], after: [] };
  if (before === after) {
    pushSegment(out.before, 'same', before);
    pushSegment(out.after, 'same', after);
    return out;
  }
  const a = tokenizeWords(before);
  const b = tokenizeWords(after);
  if (a.length > WORD_DIFF_MAX_TOKENS || b.length > WORD_DIFF_MAX_TOKENS || a.length * b.length > WORD_DIFF_MAX_CELLS) {
    return fallbackInlineDiff(before, after);
  }
  for (const op of lcsDiff(a, b)) {
    if (op.kind === 'ctx') {
      pushSegment(out.before, 'same', op.text);
      pushSegment(out.after, 'same', op.text);
    } else if (op.kind === 'del') {
      pushSegment(out.before, 'del', op.text);
    } else {
      pushSegment(out.after, 'add', op.text);
    }
  }
  return out;
}

/** Cheap O(n) split on the common prefix/suffix; never splits a grapheme. */
function fallbackInlineDiff(before: string, after: string): InlineDiff {
  const a = splitGraphemes(before);
  const b = splitGraphemes(after);
  let p = 0;
  while (p < a.length && p < b.length && a[p] === b[p]) p++;
  let s = 0;
  while (s < a.length - p && s < b.length - p && a[a.length - 1 - s] === b[b.length - 1 - s]) s++;
  const beforeOut: InlineSegment[] = [];
  const afterOut: InlineSegment[] = [];
  for (let i = 0; i < p; i++) {
    pushSegment(beforeOut, 'same', a[i]);
    pushSegment(afterOut, 'same', b[i]);
  }
  for (let i = p; i < a.length - s; i++) pushSegment(beforeOut, 'del', a[i]);
  for (let i = p; i < b.length - s; i++) pushSegment(afterOut, 'add', b[i]);
  for (let i = 0; i < s; i++) {
    pushSegment(beforeOut, 'same', a[a.length - s + i]);
    pushSegment(afterOut, 'same', b[b.length - s + i]);
  }
  return { before: beforeOut, after: afterOut };
}

// ── grapheme-safe character diff ─────────────────────────────────────────────

interface GraphemeSegmenter {
  segment(input: string): Iterable<{ segment: string }>;
}

/**
 * `Intl.Segmenter` when the runtime has it (WebView2 and Node both do), read
 * through a structural type so this file compiles without an Intl lib target.
 */
const graphemeSegmenter: GraphemeSegmenter | null = (() => {
  try {
    const Ctor = (
      Intl as unknown as {
        Segmenter?: new (
          locales?: string,
          options?: { granularity: string },
        ) => GraphemeSegmenter;
      }
    ).Segmenter;
    return Ctor ? new Ctor(undefined, { granularity: 'grapheme' }) : null;
  } catch {
    return null;
  }
})();

/**
 * Split text into user-perceived characters. With `Intl.Segmenter` this keeps
 * emoji ZWJ sequences, flags and combining marks together; the fallback is
 * code points, which still never splits a UTF-16 surrogate pair.
 */
export function splitGraphemes(text: string): string[] {
  if (!text) return [];
  if (graphemeSegmenter) {
    const out: string[] = [];
    for (const part of graphemeSegmenter.segment(text)) out.push(part.segment);
    return out;
  }
  return Array.from(text);
}

export const CHAR_DIFF_DEFAULTS = {
  maxGraphemes: 1_500,
  maxCells: 250_000,
} as const;

export interface CharDiffOptions {
  maxGraphemes?: number;
  maxCells?: number;
}

/**
 * Minimal character-level diff between a paired removed/added line.
 *
 * Grapheme-safe: the LCS runs over grapheme clusters, never UTF-16 code units,
 * so an emoji or a combining sequence is one token. Bounded: returns `null`
 * when either side is longer than `maxGraphemes` or the trimmed LCS table would
 * exceed `maxCells`; callers fall back to `diffWords` (or plain text) rather
 * than blocking the frame on a minified line.
 */
export function diffChars(
  before: string,
  after: string,
  options: CharDiffOptions = {},
): InlineDiff | null {
  if (before === after) {
    return {
      before: before ? [{ kind: 'same', text: before }] : [],
      after: after ? [{ kind: 'same', text: after }] : [],
    };
  }
  const maxGraphemes = options.maxGraphemes ?? CHAR_DIFF_DEFAULTS.maxGraphemes;
  const maxCells = options.maxCells ?? CHAR_DIFF_DEFAULTS.maxCells;
  // A grapheme is at least one UTF-16 unit: skip segmentation outright when
  // the shortest possible segmentation is already over the cap.
  if (before.length > maxGraphemes * 8 || after.length > maxGraphemes * 8) return null;

  const a = splitGraphemes(before);
  const b = splitGraphemes(after);
  if (a.length > maxGraphemes || b.length > maxGraphemes) return null;

  let p = 0;
  while (p < a.length && p < b.length && a[p] === b[p]) p++;
  let ae = a.length;
  let be = b.length;
  while (ae > p && be > p && a[ae - 1] === b[be - 1]) {
    ae--;
    be--;
  }
  if ((ae - p) * (be - p) > maxCells) return null;

  const out: InlineDiff = { before: [], after: [] };
  for (let i = 0; i < p; i++) {
    pushSegment(out.before, 'same', a[i]);
    pushSegment(out.after, 'same', b[i]);
  }
  for (const op of lcsDiff(a.slice(p, ae), b.slice(p, be))) {
    if (op.kind === 'ctx') {
      pushSegment(out.before, 'same', op.text);
      pushSegment(out.after, 'same', op.text);
    } else if (op.kind === 'del') {
      pushSegment(out.before, 'del', op.text);
    } else {
      pushSegment(out.after, 'add', op.text);
    }
  }
  for (let i = ae; i < a.length; i++) {
    pushSegment(out.before, 'same', a[i]);
    pushSegment(out.after, 'same', b[i - (ae - p) + (be - p)]);
  }
  return out;
}

/** Best-guess display path for a diff, preferring the `b/` side. */
export function diffPath(diff: ParsedDiff): string | undefined {
  return diff.newPath || diff.oldPath || diff.files[0]?.path || undefined;
}

/** Copy-friendly unified patch for one canonical file. */
export function formatDiffFile(file: DiffFile): string {
  const out: string[] = [];
  for (const hunk of file.hunks) {
    out.push(hunk.header);
    for (const line of hunk.lines) {
      const marker =
        line.kind === 'add' ? '+' : line.kind === 'del' ? '-' : line.kind === 'ctx' ? ' ' : ' ';
      out.push(`${marker}${line.text}`);
      if (line.noNewline) out.push('\\ No newline at end of file');
    }
  }
  return out.join('\n');
}

/**
 * Multiset line difference for file-list badges: O(n) per file and not a
 * minimal edit script. The selected file still gets the real LCS diff.
 */
export function lineStats(original: string | null, current: string | null): DiffStats {
  const split = (text: string | null) => {
    if (text === null) return [] as string[];
    const lines = text.replace(/\r\n/g, '\n').split('\n');
    if (lines.length > 0 && lines[lines.length - 1] === '') lines.pop();
    return lines;
  };
  const before = split(original);
  const after = split(current);
  const counts = new Map<string, number>();
  for (const line of before) counts.set(line, (counts.get(line) ?? 0) + 1);
  let additions = 0;
  for (const line of after) {
    const left = counts.get(line) ?? 0;
    if (left > 0) counts.set(line, left - 1);
    else additions += 1;
  }
  let deletions = 0;
  for (const left of counts.values()) deletions += left;
  return { additions, deletions };
}

export function sumDiffStats(rows: readonly DiffStats[]): DiffStats {
  let additions = 0;
  let deletions = 0;
  for (const row of rows) {
    additions += row.additions;
    deletions += row.deletions;
  }
  return { additions, deletions };
}

/** Normalise a free-form change action ("added", "deleted", "renamed"...) to a status. */
export function normalizeDiffStatus(action: string): DiffFileStatus {
  const value = action.toLowerCase();
  if (value.includes('add') || value.includes('creat') || value === 'new') return 'added';
  if (value.includes('del') || value.includes('remov')) return 'deleted';
  if (value.includes('rename')) return 'renamed';
  if (value.includes('cop')) return 'copied';
  return 'modified';
}

/** The single-letter badge used by the review file list and changed-files row. */
export function diffStatusLetter(status: DiffFileStatus): string {
  switch (status) {
    case 'added':
      return 'A';
    case 'deleted':
      return 'D';
    case 'renamed':
      return 'R';
    case 'copied':
      return 'C';
    default:
      return 'M';
  }
}

/** Comment anchor for a canonical line: additions/context on the new side, deletions on the old. */
export function diffLineAnchor(line: DiffLine): { line: number; side: 'new' | 'old' } | null {
  if (line.kind === 'add' || line.kind === 'ctx') {
    return typeof line.newNo === 'number' ? { line: line.newNo, side: 'new' } : null;
  }
  if (line.kind === 'del') {
    return typeof line.oldNo === 'number' ? { line: line.oldNo, side: 'old' } : null;
  }
  return null;
}

/**
 * True when a tool result carries a before/after pair we can diff directly.
 * `apply_patch`-style tools report the resulting file content, sometimes
 * wrapped in an <updated_file> block.
 */
export function extractPatchBody(output: string): string | null {
  if (!output) return null;
  const m = /<updated_file>([\s\S]*?)<\/updated_file>/.exec(output);
  if (m) return m[1].replace(/^\s*\n/, '').replace(/\n$/, '');
  return null;
}
