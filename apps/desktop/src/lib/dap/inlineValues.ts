// Inline values: the "grey text to the right of a variable" that a paused frame
// makes possible.
//
// Why the client has to do the line mapping: the canonical DAP way is for
// `variables` to answer with a `line` property per variable, and the client
// just draws it. This backend's `VariableDto`
// (backend/src/dap/mod.rs:729-747) parses only
// name/value/type/variablesReference/namedVariables/evaluateName and DROPS
// `line`, and there is no `source` request to ask a frame for its text. So the
// only thing the client has is: the frame's `variablesReference` (already
// fetched for the Variables pane) plus the buffer the editor is showing.
//
// The mapping is therefore textual: for each variable that is in scope, find
// where its bare name occurs as a whole identifier inside the visible line
// range. That is deliberately conservative - it produces fewer inline values
// than debugpy would, but never a value attached to the wrong token.
//
// Line base: 0-based, matching the debug store's frame/breakpoint contract
// (lib/api/dap.ts). Columns are 0-based character offsets into the line.

/** A half-open-by-convention, INCLUSIVE 0-based line window. */
export interface InlineValueRange {
  /** First line to decorate (0-based). */
  startLine: number;
  /** Last line to decorate (0-based, inclusive). */
  endLine: number;
}

/** One decorated position in the buffer. */
export interface DapInlineValue {
  /** 0-based, matching `DebugWatchRow` / breakpoint line base. */
  line: number;
  /** 0-based character offset of the identifier within that line. */
  column: number;
  /** The identifier as it appears in the source. */
  name: string;
  /**
   * What an edit would be applied to. `evaluateName` when the adapter gave
   * one (e.g. `self.items[0]`), else `name`. A `setExpression` must be sent
   * with THIS, not with the display name.
   */
  expression: string;
  /** Current rendered value, clipped by the caller's cap. */
  value: string;
  type?: string;
  /** Frame this was read from, so a late reply can be discarded. */
  frameId: number;
  /** True when the value is clipped and `value` is not the whole story. */
  truncated: boolean;
}

/** A variable flattened out of the Variables pane, with its scope depth. */
export interface InlineCandidate {
  name: string;
  value: string;
  type?: string;
  evaluateName?: string;
  variablesReference: number;
  /** 0 = outermost scope. Deeper scopes shadow shallower ones. */
  depth: number;
}

/** Characters that may start a bare identifier. */
function isIdentStart(ch: string): boolean {
  return /[A-Za-z_$]/.test(ch);
}

/** Keywords whose following identifier is a *declaration*, not a reference. */
const DECLARATION_KEYWORDS = new Set([
  'let',
  'const',
  'var',
  'def',
  'class',
  'function',
  'fn',
  'struct',
  'enum',
  'interface',
  'type',
  'import',
  'from',
  'package',
  'val',
  'auto',
  'self',
]);

/** Longest value rendered inline before it is clipped. */
export const INLINE_VALUE_CAP = 200;

/** Clip a value for inline display, keeping the head (the useful part). */
export function clipInlineValue(value: string, cap = INLINE_VALUE_CAP): {
  text: string;
  truncated: boolean;
} {
  const v = value ?? '';
  if (v.length <= cap) return { text: v, truncated: false };
  return { text: `${v.slice(0, cap)}…`, truncated: true };
}

/**
 * Character offsets at which `identifier` occurs in `line` as a bare
 * identifier reference.
 *
 * Rejected: a longer identifier that merely contains it (`total` in
 * `totally`), a member access (`obj.total` - the adapter would have to report
 * a value for the whole path, and `total` on its own is a different, possibly
 * shadowed, variable), and a declaration site (`const total = 1` - the
 * variable has no value there yet).
 */
export function findIdentifierSpans(line: string, identifier: string): number[] {
  if (!identifier || !isIdentStart(identifier[0])) return [];
  const spans: number[] = [];
  const re = new RegExp(`(?<![A-Za-z0-9_$])${escapeRegExp(identifier)}(?![A-Za-z0-9_$])`, 'g');
  let m: RegExpExecArray | null;
  while ((m = re.exec(line)) !== null) {
    const start = m.index;
    const end = start + identifier.length;
    if (line[start - 1] === '.') continue;
    if (line[end] === '.') continue;
    if (isDeclarationSite(line, start)) continue;
    if (isBindingSite(line, start, identifier)) continue;
    spans.push(start);
  }
  return spans;
}

function isDeclarationSite(line: string, start: number): boolean {
  const before = line.slice(0, start);
  const m = /([A-Za-z_$][A-Za-z0-9_$]*)\s*$/.exec(before);
  if (!m) return false;
  return DECLARATION_KEYWORDS.has(m[1]);
}

/**
 * `total = 0` and `return value` bind a name rather than read one, so the
 * value shown next to it would be the pre-assignment value - the single most
 * confusing inline value there is. Detected as: the identifier is followed
 * (modulo whitespace) by a plain `=` and nothing else.
 *
 * `total = total + 1` is a reassignment: the left-hand occurrence is a binding
 * and the right-hand one is a read, so only the read is decorated. `==` and
 * `=>` are not assignments.
 */
function isBindingSite(line: string, start: number, identifier: string): boolean {
  const after = /^\s*([=!<>+\-*/%&|^]*)(.)?/.exec(line.slice(start + identifier.length));
  if (!after) return false;
  const op = after[1];
  if (op !== '=') return false; // `==`, `=>`, `+=`, ... are not plain bindings
  const before = line.slice(0, start).trimEnd();
  if (before === '' || /[;({[,]$/.test(before)) return true;
  return false;
}

export function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/**
 * Clamp a requested range to a document of `lineCount` lines, and normalise a
 * reversed range. Returns null for a window that cannot contain anything.
 */
export function normalizeInlineRange(
  range: InlineValueRange,
  lineCount: number,
): { startLine: number; endLine: number } | null {
  if (!Number.isFinite(range?.startLine) || !Number.isFinite(range?.endLine)) return null;
  if (lineCount <= 0) return null;
  const lo = Math.max(0, Math.min(lineCount - 1, Math.min(range.startLine, range.endLine)));
  const hi = Math.max(0, Math.min(lineCount - 1, Math.max(range.startLine, range.endLine)));
  return { startLine: lo, endLine: hi };
}

/**
 * Map scope variables onto the visible lines.
 *
 * `lines` is the document text split by line (0-based index == line number).
 * Candidates are only consulted for the requested window, so a 3,000-line
 * buffer costs a slice, not a full scan.
 *
 * Collisions on the same (line, name) - the outer `total` and the inner `total`
 * - are resolved by scope depth, then by the longer `evaluateName`, then
 * lexicographically so the result is deterministic.
 */
export function mapInlineValues(
  candidates: readonly InlineCandidate[],
  lines: readonly string[],
  range: InlineValueRange,
  frameId: number,
  cap: number = INLINE_VALUE_CAP,
): DapInlineValue[] {
  const window = normalizeInlineRange(range, lines.length);
  if (!window) return [];

  const chosen = new Map<string, { cand: InlineCandidate; ln: number; col: number }>();

  for (const cand of candidates) {
    if (!cand?.name) continue;
    for (let ln = window.startLine; ln <= window.endLine; ln += 1) {
      const text = lines[ln];
      if (typeof text !== 'string') continue;
      for (const col of findIdentifierSpans(text, cand.name)) {
        const key = `${ln}:${cand.name}`;
        const prev = chosen.get(key);
        if (prev && !beats(cand, prev.cand)) continue;
        chosen.set(key, { cand, ln, col });
      }
    }
  }

  return [...chosen.values()]
    .map(({ cand, ln, col }) => {
      const expression =
        cand.evaluateName && cand.evaluateName.length > 0 ? cand.evaluateName : cand.name;
      const { text, truncated } = clipInlineValue(cand.value, cap);
      const entry: DapInlineValue = {
        line: ln,
        column: col,
        name: cand.name,
        expression,
        value: text,
        type: cand.type,
        frameId,
        truncated,
      };
      return entry;
    })
    .sort((a, b) => (a.line - b.line) || (a.column - b.column));
}

/** Strict "is strictly better than the incumbent" for the same slot. */
function beats(cand: InlineCandidate, prev: InlineCandidate): boolean {
  if (cand.depth !== prev.depth) return cand.depth > prev.depth;
  const a = (cand.evaluateName ?? cand.name).length;
  const b = (prev.evaluateName ?? prev.name).length;
  if (a !== b) return a > b;
  return (cand.evaluateName ?? cand.name) < (prev.evaluateName ?? prev.name);
}

/** Look one up for a click handler. */
export function findInlineValue(
  values: readonly DapInlineValue[],
  line: number,
  name: string,
): DapInlineValue | undefined {
  return values.find((v) => v.line === line && v.name === name);
}

/** Everything on one line, for a caller that decorates line by line. */
export function inlineValuesOnLine(
  values: readonly DapInlineValue[],
  line: number,
): DapInlineValue[] {
  return values.filter((v) => v.line === line);
}

/**
 * The 0-based line a request issued for `line` belongs to, used to drop
 * replies that arrive after the frame changed.
 */
export function sameFrame(a: number | null, b: number | null): boolean {
  return a === b;
}
