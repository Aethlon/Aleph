/**
 * HARU chat markdown parser - pure, no React.
 *
 * Replaces the previous inline `parseMarkdown` regex soup in `message.tsx`,
 * which could not represent structure and so got whole classes of input wrong:
 * nested / unterminated fences, inline code containing backticks, links,
 * tables, blockquotes, and nested ordered/unordered lists.
 *
 * The parser is a line-based block reader feeding a single-pass inline
 * scanner, following CommonMark closely enough for model output. The AST is
 * plain data, so it is unit tested directly and rendered by
 * `render-markdown.tsx` for the chat and by `ArtifactMarkdown.tsx` for the
 * artifact overlay.
 */

export type MdAlign = 'left' | 'center' | 'right';

export type MdInline =
  | { type: 'text'; value: string }
  | { type: 'strong'; children: MdInline[] }
  | { type: 'em'; children: MdInline[] }
  | { type: 'del'; children: MdInline[] }
  | { type: 'code'; value: string }
  | { type: 'link'; href: string; title?: string; children: MdInline[] }
  | { type: 'image'; src: string; alt: string }
  | { type: 'math'; tex: string }
  | { type: 'break'; hard: boolean };

export interface MdListItem {
  children: MdNode[];
  /** `true`/`false` for `- [x]` task items, `undefined` otherwise. */
  checked?: boolean;
}

export type MdNode =
  | { type: 'paragraph'; children: MdInline[] }
  | { type: 'heading'; depth: 1 | 2 | 3 | 4 | 5 | 6; children: MdInline[] }
  | { type: 'code'; lang: string; code: string; /** `false` when the fence never closed. */ closed: boolean }
  | { type: 'math'; tex: string; closed: boolean }
  | { type: 'hr' }
  | { type: 'blockquote'; children: MdNode[] }
  | { type: 'list'; ordered: boolean; start: number; items: MdListItem[]; tight: boolean }
  | {
      type: 'table';
      align: MdAlign[];
      header: MdInline[][];
      rows: MdInline[][][];
      /** Set when the source table exceeded TABLE_ROW_CAP / TABLE_COLUMN_CAP. */
      truncated?: boolean;
    }
  | { type: 'html'; value: string };

// -----------------------------------------------------------------------------
// Payload caps
// -----------------------------------------------------------------------------

/**
 * Model output is untrusted input, and this parser is recursive: a link
 * label, emphasis run, quote or list item re-enters the same scanner. A
 * pathological payload (`[[[[…`, `> > > …`, 10k nested bullets) would
 * otherwise overflow the JS stack and take down the whole transcript. Past
 * the cap the content is kept as plain text instead of being dropped.
 */
export const MAX_MARKDOWN_NESTING = 32;
/** A table wider or longer than this is truncated, not rendered unbounded. */
export const TABLE_COLUMN_CAP = 64;
export const TABLE_ROW_CAP = 1000;

const NESTING_NOTE = '\n\n… nested content truncated at the depth limit.';

function tooDeep(depth: number): boolean {
  return depth >= MAX_MARKDOWN_NESTING;
}

// -----------------------------------------------------------------------------
// Inline scanner
// -----------------------------------------------------------------------------

const AUTOLINK_RE = /^<((?:https?|ftp):\/\/[^\s<>]+|mailto:[^\s<>]+)>/i;
const BARE_URL_RE = /^https?:\/\/[^\s<>()[\]{}"']+/i;

/** Parse the inline content of a single block (or list item paragraph). */
export function parseInline(src: string, depth = 0): MdInline[] {
  if (tooDeep(depth)) return [{ type: 'text', value: src + NESTING_NOTE }];
  const out: MdInline[] = [];
  let buf = '';
  let i = 0;

  const flush = () => {
    if (buf) { out.push({ type: 'text', value: buf }); buf = ''; }
  };

  while (i < src.length) {
    const ch = src[i];

    // -- backslash escape ---------------------------------------------------
    if (ch === '\\' && i + 1 < src.length && /[\\`*_{}[\]()#+\-.!$~|><]/.test(src[i + 1])) {
      buf += src[i + 1];
      i += 2;
      continue;
    }

    // -- line break ---------------------------------------------------------
    if (ch === '\n') {
      const hard = /[ \t]{2,}$/.test(buf);
      if (hard) buf = buf.replace(/[ \t]+$/, '');
      flush();
      out.push({ type: 'break', hard });
      i++;
      while (i < src.length && src[i] === ' ') i++;
      continue;
    }

    // -- inline code - a run of N backticks closes on the next run of N, so
    //    ``a ` b`` and ```x``y``` parse correctly. --------------------------
    if (ch === '`') {
      const run = countRun(src, i, '`');
      const close = findCodeClose(src, i + run, run);
      if (close !== -1) {
        let code = src.slice(i + run, close);
        if (code.length > 2 && code.startsWith(' ') && code.endsWith(' ') && code.trim() !== '') {
          code = code.slice(1, -1);
        }
        flush();
        out.push({ type: 'code', value: code });
        i = close + run;
        continue;
      }
      buf += src.slice(i, i + run);
      i += run;
      continue;
    }

    // -- math ---------------------------------------------------------------
    if (ch === '$') {
      if (src[i + 1] === '$') {
        const close = src.indexOf('$$', i + 2);
        if (close !== -1) {
          flush();
          out.push({ type: 'math', tex: src.slice(i + 2, close).trim() });
          i = close + 2;
          continue;
        }
        buf += '$$';
        i += 2;
        continue;
      }
      // `$5 and $6` is currency, not TeX: a `$` followed by a digit, a space
      // or nothing never opens inline math.
      const after = src[i + 1];
      if (after === undefined || /\s/.test(after) || /\d/.test(after)) {
        buf += '$';
        i++;
        continue;
      }
      const close = findInlineMathClose(src, i + 1);
      if (close !== -1) {
        flush();
        out.push({ type: 'math', tex: src.slice(i + 1, close).trim() });
        i = close + 1;
        continue;
      }
      buf += '$';
      i++;
      continue;
    }

    // -- image (checked before link: identical grammar, `!` prefix) ---------
    if (ch === '!' && src[i + 1] === '[') {
      const link = readLink(src, i + 1);
      if (link) {
        flush();
        out.push({ type: 'image', src: link.href, alt: stripInline(link.label, depth + 1) });
        i = link.end;
        continue;
      }
    }

    // -- link ---------------------------------------------------------------
    if (ch === '[') {
      const link = readLink(src, i);
      if (link) {
        flush();
        out.push({ type: 'link', href: link.href, title: link.title, children: parseInline(link.label, depth + 1) });
        i = link.end;
        continue;
      }
      buf += ch;
      i++;
      continue;
    }

    // -- autolink -----------------------------------------------------------
    if (ch === '<') {
      const m = AUTOLINK_RE.exec(src.slice(i));
      if (m) {
        const href = m[1];
        flush();
        out.push({ type: 'link', href, children: [{ type: 'text', value: href }] });
        i += m[0].length;
        continue;
      }
      buf += ch;
      i++;
      continue;
    }

    // -- strikethrough ------------------------------------------------------
    if (ch === '~' && src[i + 1] === '~') {
      const close = findCloser(src, i + 2, '~~');
      if (close !== -1 && close > i + 2) {
        flush();
        out.push({ type: 'del', children: parseInline(src.slice(i + 2, close), depth + 1) });
        i = close + 2;
        continue;
      }
      buf += '~~';
      i += 2;
      continue;
    }

    // -- emphasis -----------------------------------------------------------
    if (ch === '*' || ch === '_') {
      const strong = src[i + 1] === ch;
      const marker = strong ? ch + ch : ch;
      const after = src[i + marker.length];
      // An opener may not be followed by whitespace, and may not be a run
      // that could itself be a longer marker.
      const canOpen = after !== undefined && !/\s/.test(after) && after !== ch;
      // `_` inside a word (some_long_name) is not emphasis.
      const leftFlank = ch === '*' || src[i - 1] === undefined || !isWordChar(src[i - 1]);
      if (canOpen && leftFlank) {
        const close = findCloser(src, i + marker.length, marker);
        const beforeClose = close === -1 ? undefined : src[close];
        const canClose = beforeClose !== undefined && !/\s/.test(beforeClose);
        if (close > i + marker.length && canClose) {
          flush();
          out.push({
            type: strong ? 'strong' : 'em',
            children: parseInline(src.slice(i + marker.length, close), depth + 1),
          });
          i = close + marker.length;
          continue;
        }
      }
      buf += marker;
      i += marker.length;
      continue;
    }

    // -- bare URL, only at a word boundary ----------------------------------
    if (ch === 'h' || ch === 'H') {
      const prev = i > 0 ? src[i - 1] : ' ';
      if (/[\s(<]/.test(prev)) {
        const m = BARE_URL_RE.exec(src.slice(i));
        if (m) {
          // Trailing sentence punctuation is not part of the URL.
          const href = m[0].replace(/[.,;:!?)\]]+$/, '');
          flush();
          out.push({ type: 'link', href, children: [{ type: 'text', value: href }] });
          i += href.length;
          continue;
        }
      }
    }

    buf += ch;
    i++;
  }
  flush();
  return out;
}

function countRun(src: string, i: number, c: string): number {
  let n = 0;
  while (src[i + n] === c) n++;
  return n;
}

/** Locate the closing backtick run of exactly `len` backticks. */
function findCodeClose(src: string, from: number, len: number): number {
  for (let i = from; i <= src.length - len; i++) {
    if (src[i] !== '`') continue;
    const run = countRun(src, i, '`');
    if (run === len) return i;
    i += run - 1;
  }
  return -1;
}

/**
 * Inline math closes at the next unescaped `$` that is not doubled and is not
 * followed by whitespace - so `$x $` and `$5` stay literal text.
 */
function findInlineMathClose(src: string, from: number): number {
  for (let i = from; i < src.length; i++) {
    if (src[i] === '\\') { i++; continue; }
    if (src[i] !== '$') continue;
    if (src[i + 1] === '$') return -1;
    const next = src[i + 1];
    if (next === ' ' || next === '\n' || next === '\t') return -1;
    return i;
  }
  return -1;
}

/**
 * Emphasis closer search, skipping escapes and complete code spans.
 *
 * A run of the marker character closes only when its length is exactly the
 * opener's length, so `*outer **inner** end*` finds the single trailing `*`
 * and the nested `**…**` is left for the recursive call to consume.
 */
function findCloser(src: string, from: number, marker: string): number {
  const len = marker.length;
  const c = marker[0];
  for (let i = from; i <= src.length - len; i++) {
    if (src[i] === '\\') { i++; continue; }
    if (src[i] === '`') {
      const run = countRun(src, i, '`');
      const close = findCodeClose(src, i + run, run);
      if (close !== -1) { i = close + run - 1; continue; }
      i += run - 1;
      continue;
    }
    if (src[i] === c) {
      const run = countRun(src, i, c);
      if (run === len) return i;
      i += run - 1;
      continue;
    }
  }
  return -1;
}

function isWordChar(c: string | undefined): boolean {
  return c !== undefined && /\w/.test(c);
}

/** `[label](dest "title")` — null when the run is not a link. */
function readLink(
  src: string,
  start: number,
): { label: string; href: string; title?: string; end: number } | null {
  if (src[start] !== '[') return null;
  let depth = 0;
  let labelEnd = -1;
  for (let i = start; i < src.length; i++) {
    const c = src[i];
    if (c === '\\') { i++; continue; }
    if (c === '[') { depth++; continue; }
    if (c === ']') {
      depth--;
      if (depth === 0) { labelEnd = i; break; }
    }
  }
  if (labelEnd === -1 || src[labelEnd + 1] !== '(') return null;

  let j = labelEnd + 2;
  let dest = '';
  if (src[j] === '<') {
    const close = src.indexOf('>', j + 1);
    if (close === -1) return null;
    dest = src.slice(j + 1, close);
    j = close + 1;
  } else {
    let pdepth = 0;
    const start2 = j;
    while (j < src.length) {
      const c = src[j];
      if (c === '\\') { j += 2; continue; }
      if (c === '(') pdepth++;
      else if (c === ')') { if (pdepth === 0) break; pdepth--; }
      else if (c === ' ' || c === '\t' || c === '\n') break;
      j++;
    }
    if (j >= src.length) return null;
    dest = src.slice(start2, j);
  }

  const rest = src.slice(j);
  const quoted = /^[ \t]*(?:"([^"]*)"|'([^']*)'|\(([^)]*)\))[ \t]*\)/.exec(rest);
  if (quoted) {
    return {
      label: src.slice(start + 1, labelEnd),
      href: dest,
      title: quoted[1] ?? quoted[2] ?? quoted[3],
      end: j + quoted[0].length,
    };
  }
  if (src[j] === ')') return { label: src.slice(start + 1, labelEnd), href: dest, end: j + 1 };
  return null;
}

/** Plain-text projection of an inline run (alt text, copy-as-text). */
export function stripInline(src: string, depth = 0): string {
  return inlineToText(parseInline(src, depth));
}

function inlineToText(nodes: MdInline[]): string {
  return nodes
    .map((n) => {
      switch (n.type) {
        case 'text':
        case 'code':
          return n.value;
        case 'math':
          return `$${n.tex}$`;
        case 'image':
          return n.alt;
        case 'break':
          return n.hard ? '\n' : '\n';
        default:
          return inlineToText(n.children);
      }
    })
    .join('');
}

// -----------------------------------------------------------------------------
// Block reader
// -----------------------------------------------------------------------------

const FENCE_RE = /^( {0,3})(`{3,}|~{3,})[ \t]*([^`\s]*)[^`]*$/;
const ATX_RE = /^( {0,3})(#{1,6})(?:[ \t]+(.*?))?[ \t]*$/;
const HR_RE = /^ {0,3}(?:(?:-[ \t]*){3,}|(?:\*[ \t]*){3,}|(?:_[ \t]*){3,})$/;
const BULLET_RE = /^( *)([-*+])([ \t]+)(.*)$/;
const ORDERED_RE = /^( *)(\d{1,9})([.)])([ \t]+)(.*)$/;
const QUOTE_RE = /^ {0,3}> ?(.*)$/;
const BLOCK_MATH_RE = /^ {0,3}\$\$[ \t]*$/;
const SETEXT_RE = /^ {0,3}(=+|-+)[ \t]*$/;
const DELIM_CELL_RE = /^:?-+:?$/;

interface Line {
  text: string;
  indent: number;
  /** Content after the container's own indentation, for nesting. */
  rest: string;
  raw: string;
}

function makeLine(raw: string, strip = 0): Line {
  const full = /^[ \t]*/.exec(raw)![0].replace(/\t/g, '    ');
  const indent = full.length;
  const kept = strip > 0 ? stripIndent(raw, strip) : raw;
  return { raw, text: kept.trimEnd(), indent: strip > 0 ? Math.max(0, indent - strip) : indent, rest: kept.trim() };
}

function stripIndent(raw: string, n: number): string {
  let removed = 0;
  let i = 0;
  while (i < raw.length && removed < n && (raw[i] === ' ' || raw[i] === '\t')) {
    removed += raw[i] === '\t' ? 4 : 1;
    i++;
  }
  return raw.slice(i);
}

/** Drop the smallest indent shared by every non-blank line. */
function dedent(lines: Line[]): Line[] {
  let common = Infinity;
  for (const l of lines) {
    if (!l.text.trim()) continue;
    common = Math.min(common, /^[ \t]*/.exec(l.text)![0].replace(/\t/g, '    ').length);
  }
  if (!isFinite(common) || common === 0) return lines;
  return lines.map((l) => makeLine(l.raw, common));
}

/** Parse a markdown document into a block AST. */
export function parseMarkdown(src: string): MdNode[] {
  if (!src) return [];
  return parseBlocks(src.replace(/\r\n?/g, '\n').split('\n').map((r) => makeLine(r)), 0);
}

function parseBlocks(lines: Line[], base: number, depth = 0): MdNode[] {
  if (tooDeep(depth)) {
    const text = lines.map((l) => l.text).join('\n').trim();
    return text
      ? [{ type: 'paragraph', children: [{ type: 'text', value: text + NESTING_NOTE }] }]
      : [];
  }
  const out: MdNode[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    if (!line.text.trim()) { i++; continue; }

    // -- fenced code (also swallows an unterminated fence to EOF) -----------
    const fence = FENCE_RE.exec(line.text);
    if (fence) {
      const [, pad, marker, lang] = fence;
      const closeRe = new RegExp(`^ {0,3}${marker[0]}{${marker.length},}[ \\t]*$`);
      const body: string[] = [];
      let j = i + 1;
      let closed = false;
      while (j < lines.length) {
        if (closeRe.test(lines[j].text)) { closed = true; j++; break; }
        // A tilde fence may contain backticks and vice versa; a longer run of
        // the SAME char is a closing fence only, which closeRe enforces.
        body.push(stripIndent(lines[j].raw, pad.length));
        j++;
      }
      out.push({ type: 'code', lang: (lang || '').trim().toLowerCase(), code: dedent(body.map((b) => makeLine(b))).map((b) => b.text).join('\n'), closed });
      i = j;
      continue;
    }

    // -- $$ block math ------------------------------------------------------
    if (BLOCK_MATH_RE.test(line.text)) {
      const body: string[] = [];
      let j = i + 1;
      let closed = false;
      while (j < lines.length) {
        if (/^ {0,3}\$\$[ \t]*$/.test(lines[j].text)) { closed = true; j++; break; }
        body.push(lines[j].text);
        j++;
      }
      out.push({ type: 'math', tex: body.join('\n').trim(), closed });
      i = j;
      continue;
    }

    // -- setext heading -----------------------------------------------------
    // Checked before the thematic break: `---` under a paragraph is a level-2
    // setext heading, not a rule.
    if (SETEXT_RE.test(line.text) && out[out.length - 1]?.type === 'paragraph') {
      const prev = out.pop() as Extract<MdNode, { type: 'paragraph' }>;
      const depth = (line.text.trim()[0] === '=' ? 1 : 2) as 1 | 2;
      out.push({ type: 'heading', depth, children: prev.children });
      i++;
      continue;
    }

    // -- thematic break (before bullets: `- - -` is an hr) ------------------
    if (HR_RE.test(line.text)) { out.push({ type: 'hr' }); i++; continue; }

    // -- ATX heading --------------------------------------------------------
    const atx = ATX_RE.exec(line.text);
    if (atx) {
      const depth = Math.min(atx[2].length, 6) as 1 | 2 | 3 | 4 | 5 | 6;
      const content = (atx[3] ?? '').replace(/[ \t]+#+[ \t]*$/, '');
      out.push({ type: 'heading', depth, children: parseInline(content) });
      i++;
      continue;
    }

    // -- blockquote ---------------------------------------------------------
    if (QUOTE_RE.test(line.text)) {
      const inner: string[] = [];
      let j = i;
      while (j < lines.length) {
        const q = QUOTE_RE.exec(lines[j].text);
        if (q) { inner.push(q[1]); j++; continue; }
        // Lazy continuation: an unmarked line keeps the quote open until a
        // blank line or a new block construct.
        if (lines[j].text.trim() && !startsBlock(lines[j].text)) { inner.push(lines[j].text.trim()); j++; continue; }
        break;
      }
      out.push({
        type: 'blockquote',
        children: parseBlocks(inner.map((r) => makeLine(r)), base, depth + 1),
      });
      i = j;
      continue;
    }

    // -- table --------------------------------------------------------------
    if (isTableStart(lines, i)) {
      const table = readTable(lines, i);
      if (table) { out.push(table.node); i = table.next; continue; }
    }

    // -- list ---------------------------------------------------------------
    if (matchMarker(line.text)) {
      const res = readList(lines, i, depth);
      out.push(res.node);
      i = res.next;
      continue;
    }

    // -- indented code block ------------------------------------------------
    if (line.indent - base >= 4 && out[out.length - 1]?.type !== 'paragraph') {
      const body: string[] = [];
      let j = i;
      while (j < lines.length && (lines[j].indent - base >= 4 || !lines[j].text.trim())) {
        body.push(stripIndent(lines[j].raw, base + 4));
        j++;
      }
      while (body.length && !body[body.length - 1].trim()) body.pop();
      out.push({ type: 'code', lang: '', code: body.join('\n'), closed: true });
      i = j;
      continue;
    }

    // -- paragraph ----------------------------------------------------------
    {
      const buf: string[] = [];
      let j = i;
      while (j < lines.length) {
        const cur = lines[j];
        if (!cur.text.trim()) break;
        if (j > i) {
          if (startsBlock(cur.text)) break;
          if (isTableStart(lines, j)) break;
          if (SetextInterrupts(lines, j)) break;
        }
        buf.push(cur.text.trim());
        j++;
      }
      if (j === i) { j = i + 1; buf.push(line.text.trim()); }
      out.push({ type: 'paragraph', children: parseInline(buf.join('\n')) });
      i = j;
    }
  }
  return out;
}

/** A setext underline turns the PREVIOUS line into a heading. */
function SetextInterrupts(lines: Line[], j: number): boolean {
  if (j === 0) return false;
  return SETEXT_RE.test(lines[j].text) && lines[j - 1].text.trim() !== '' && !startsBlock(lines[j - 1].text);
}

function startsBlock(text: string): boolean {
  return (
    FENCE_RE.test(text) ||
    ATX_RE.test(text) ||
    HR_RE.test(text) ||
    QUOTE_RE.test(text) ||
    BLOCK_MATH_RE.test(text) ||
    !!matchMarker(text)
  );
}

// -- tables -------------------------------------------------------------------

function splitRow(row: string): string[] {
  let s = row.trim();
  if (s.startsWith('|')) s = s.slice(1);
  if (s.endsWith('|') && !s.endsWith('\\|')) s = s.slice(0, -1);
  const cells: string[] = [];
  let cur = '';
  for (let i = 0; i < s.length; i++) {
    if (s[i] === '\\' && s[i + 1] === '|') { cur += '|'; i++; continue; }
    if (s[i] === '|') { cells.push(cur.trim()); cur = ''; continue; }
    cur += s[i];
  }
  cells.push(cur.trim());
  return cells;
}

function isTableStart(lines: Line[], i: number): boolean {
  if (i + 1 >= lines.length) return false;
  const head = lines[i].text.trim();
  const delim = lines[i + 1].text.trim();
  if (!head.includes('|')) return false;
  const cells = splitRow(delim);
  if (cells.length < 1 || !cells.every((c) => DELIM_CELL_RE.test(c))) return false;
  return splitRow(head).length === cells.length;
}

function readTable(lines: Line[], i: number): { node: MdNode; next: number } | null {
  const rawHeader = splitRow(lines[i].text).map((cell) => parseInline(cell));
  const rawAlign: MdAlign[] = splitRow(lines[i + 1].text).map((c) => {
    const left = c.startsWith(':');
    const right = c.endsWith(':');
    if (left && right) return 'center';
    return right ? 'right' : 'left';
  });
  const width = Math.min(rawHeader.length, TABLE_COLUMN_CAP);
  const header = rawHeader.slice(0, width);
  const align = rawAlign.slice(0, width);
  const rows: MdInline[][][] = [];
  let truncated = rawHeader.length > TABLE_COLUMN_CAP;
  let j = i + 2;
  while (j < lines.length) {
    const t = lines[j].text.trim();
    if (!t) break;
    if (!t.includes('|')) break;
    if (FENCE_RE.test(t) || ATX_RE.test(t) || QUOTE_RE.test(t) || HR_RE.test(t)) break;
    if (rows.length < TABLE_ROW_CAP) {
      const cells = splitRow(t);
      // Pad/truncate so a ragged row cannot shift the whole table.
      while (cells.length < width) cells.push('');
      rows.push(cells.slice(0, width).map(parseInline));
    } else {
      truncated = true;
    }
    j++;
  }
  if (!rows.length) return null;
  return {
    node: { type: 'table', align, header, rows, ...(truncated ? { truncated: true } : {}) },
    next: j,
  };
}

// -- lists --------------------------------------------------------------------

interface Marker {
  ordered: boolean;
  /** Column where the item's content begins. */
  contentIndent: number;
  /** Text of the first line after the marker. */
  content: string;
  start: number;
}

function matchMarker(text: string): Marker | null {
  const ol = ORDERED_RE.exec(text);
  if (ol) {
    return {
      ordered: true,
      contentIndent: ol[1].length + ol[2].length + 1 + ol[4].length,
      content: ol[5],
      start: parseInt(ol[2], 10),
    };
  }
  const ul = BULLET_RE.exec(text);
  if (!ul) return null;
  // A bare `-` / `*` / `+` with no following space is a thematic break or
  // an empty list item, never a bullet.
  if (ul[3] === '') return null;
  return { ordered: false, contentIndent: ul[1].length + 1 + ul[3].length, content: ul[4], start: 0 };
}

interface ReadItem {
  item: MdListItem;
  next: number;
  /** The item contained a blank line - makes the enclosing list loose. */
  hadBlank: boolean;
}

function readList(lines: Line[], from: number, depth = 0): { node: MdNode; next: number } {
  const root = matchMarker(lines[from].text)!;
  const items: MdListItem[] = [];
  let loose = false;
  let i = from;
  let pendingBlank = false;

  while (i < lines.length) {
    const line = lines[i];

    if (!line.text.trim()) {
      const next = lines[i + 1];
      if (!next || !next.text.trim()) break;
      const nm = matchMarker(next.text);
      const sameLevelSibling = !!nm && next.indent < root.contentIndent;
      const deeper = next.indent >= root.contentIndent;
      if (!sameLevelSibling && !deeper) break;
      if (sameLevelSibling) loose = true;
      pendingBlank = true;
      i++;
      continue;
    }

    const marker = matchMarker(line.text);
    if (marker && marker.ordered === root.ordered && line.indent < root.contentIndent) {
      if (pendingBlank) loose = true;
      pendingBlank = false;
      // `marker`, not `root`: each item re-derives its own content column and
      // its own first-line text from its own line.
      const read = readItem(lines, i, marker, depth);
      items.push(read.item);
      if (read.hadBlank) loose = true;
      i = read.next;
      continue;
    }

    break;
  }

  return {
    node: { type: 'list', ordered: root.ordered, start: root.start, items, tight: !loose },
    next: i,
  };
}

/**
 * Read one item: the marker line's content plus every following line that
 * belongs to it - indented continuations, nested lists, fenced code, lazy
 * paragraph lines.
 */
function readItem(lines: Line[], from: number, marker: Marker, depth = 0): ReadItem {
  const body: string[] = [];
  let checked: boolean | undefined;
  let head = marker.content;
  const task = /^\[([ xX])\][ \t]+(.*)$/.exec(head);
  if (task) {
    checked = task[1].toLowerCase() === 'x';
    head = task[2];
  }
  body.push(head);

  let j = from + 1;
  let blanks = 0;
  let hadBlank = false;

  while (j < lines.length) {
    const line = lines[j];
    if (!line.text.trim()) { blanks++; j++; continue; }

    if (line.indent >= marker.contentIndent) {
      if (blanks > 0) {
        body.push('');
        hadBlank = true;
      }
      blanks = 0;
      body.push(stripIndent(line.raw, marker.contentIndent));
      j++;
      continue;
    }

    // Less indented: a sibling marker ends the item, a blank line before a
    // non-indented line ends it, and a bare paragraph line is a lazy
    // continuation of the item's own paragraph.
    const nm = matchMarker(line.text);
    if (nm || blanks > 0) break;
    if (startsBlock(line.text)) break;
    body.push(line.text.trim());
    j++;
  }

  // Blank lines consumed inside the item that turned out to belong to the
  // list (rather than the item) must be handed back.
  const next = j - blanks;

  return {
    item: { children: parseBlocks(body.map((r) => makeLine(r)), 0, depth + 1), checked },
    next,
    hadBlank,
  };
}

// -- public helpers -----------------------------------------------------------

/** Flatten an AST to plain text, for the "copy" affordance. */
export function markdownToText(src: string): string {
  return parseMarkdown(src)
    .flatMap(blockToLines)
    .join('\n');
}

function blockToLines(n: MdNode): string[] {
  switch (n.type) {
    case 'paragraph':
    case 'heading':
      return [inlineToText(n.children)];
    case 'code':
      return n.code.length ? n.code.split('\n') : [];
    case 'math':
      return [`$$${n.tex}$$`];
    case 'hr':
      return ['---'];
    case 'blockquote':
      return n.children.flatMap(blockToLines).map((l) => `> ${l}`);
    case 'list':
      return n.items.flatMap((it, i) =>
        it.children.flatMap(blockToLines).map((l) => `${n.ordered ? `${n.start + i}.` : '-'} ${l}`)
      );
    case 'table':
      return [n.header.map(inlineToText).join(' | '), ...n.rows.map((r) => r.map(inlineToText).join(' | '))];
    case 'html':
      return [n.value];
  }
}
