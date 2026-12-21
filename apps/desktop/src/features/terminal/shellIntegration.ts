// Shell integration for the visible terminal: OSC 133 ("prompt marks").
//
// FinalTerm/iTerm/VS Code all use OSC 133 to mark where a prompt starts (A),
// where typed input ends and output begins (B/C) and how a command exited (D).
// The backend reader already DECODES these sequences
// (`zed_terminal::OscScanner::OscEvent::CommandDone`) and then throws the
// command events away - only OSC 7 reaches the frontend. The raw byte stream,
// however, is forwarded to xterm verbatim, and xterm silently swallows OSC
// codes it does not implement, so the frontend can recover the marks from the
// same stream without a backend change.
//
// This is the recovery path. It also means a shell that already emits OSC 133
// (oh-my-posh, p10k, starship, a user's own prompt) is picked up for free.
//
//   A        prompt is about to be drawn
//   B        output begins (prompt accepted the line, no echo marker)
//   C;<n>    the command line ends at buffer line n
//   D;<code> the command finished with <code>
//
// Sequences routinely straddle two reads, so the parser keeps a bounded tail of
// an unfinished sequence instead of dropping it. The text is never modified —
// the caller forwards the same string to xterm afterwards.

export type ShellIntegrationEvent =
  | { type: 'prompt' }
  | { type: 'input-start' }
  | { type: 'command'; line: number | null }
  | { type: 'done'; exitCode: number | null };

const INTRO = '\x1b]133';
/** Longest sequence we will hold back waiting for a terminator. */
const MAX_PENDING = 64;

export interface ShellIntegrationParser {
  feed: (text: string) => ShellIntegrationEvent[];
  /** Bytes held back because a sequence straddled two reads. */
  pending: () => string;
}

export function createShellIntegrationParser(): ShellIntegrationParser {
  let tail = '';

  return {
    pending: () => tail,
    feed(text: string): ShellIntegrationEvent[] {
      if (!text) return [];
      const source = tail + text;
      tail = '';
      const events: ShellIntegrationEvent[] = [];
      let i = 0;

      while (i < source.length) {
        const start = source.indexOf(INTRO, i);
        if (start === -1) {
          i = source.length;
          break;
        }
        let p = start + INTRO.length;
        // The wire form is `ESC ] 133 ; <code> [ ; <params> ] ST` — the
        // introducer's own `;` comes BEFORE the code letter, and a SECOND one
        // separates the params. Both are consumed here: leaving the params'
        // separator in place makes `parseInt(';12')` NaN, so every reported line
        // number and exit code would read as "unknown". The separator is
        // tolerated as absent, since not every emitter writes it.
        let code = source[p];
        if (code === ';') {
          code = source[p + 1];
          p += 2;
        } else {
          p += 1;
        }
        if (source[p] === ';') p += 1;
        if (code !== 'A' && code !== 'B' && code !== 'C' && code !== 'D') {
          // `\x1b]133…` that is not a prompt mark (e.g. a longer code we do not
          // implement) - resume scanning after the introducer.
          i = start + INTRO.length;
          continue;
        }
        const end = findTerminator(source, p);
        if (end === -1) {
          // Incomplete: hold it for the next read, bounded so a hostile stream
          // can never grow the buffer without limit.
          if (source.length - start <= MAX_PENDING) tail = source.slice(start);
          break;
        }
        const event = decode(code, source.slice(p, end));
        if (event) events.push(event);
        i = end + (source[end] === '\x07' ? 1 : 2);
      }

      if (!tail) tail = possiblePartialIntro(source);
      return events;
    },
  };
}

/** BEL or ST (`ESC \`) terminator; returns the index of the terminator start. */
function findTerminator(source: string, from: number): number {
  for (let i = from; i < source.length; i++) {
    const ch = source[i];
    if (ch === '\x07') return i;
    if (ch === '\x1b' && source[i + 1] === '\\') return i;
  }
  return -1;
}

function decode(code: string, params: string): ShellIntegrationEvent | null {
  switch (code) {
    case 'A':
      return { type: 'prompt' };
    case 'B':
      return { type: 'input-start' };
    case 'C':
      return { type: 'command', line: parseIntOrNull(params) };
    case 'D':
      return { type: 'done', exitCode: parseIntOrNull(params) };
    default:
      return null;
  }
}

function parseIntOrNull(raw: string): number | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const n = Number.parseInt(trimmed, 10);
  return Number.isFinite(n) ? n : null;
}

/**
 * A read can end mid-introducer (`…\x1b]13`). Keep just enough of the tail for
 * the next read to complete it.
 */
function possiblePartialIntro(source: string): string {
  const start = Math.max(0, source.length - INTRO.length);
  const candidate = source.slice(start);
  const esc = candidate.lastIndexOf('\x1b');
  if (esc === -1) return '';
  const partial = candidate.slice(esc);
  return INTRO.startsWith(partial) ? partial : '';
}

// -- command block bookkeeping -----------------------------------------------

export interface CommandBlock {
  /** Buffer line the prompt was drawn on. */
  startLine: number;
  /** Buffer line the command finished on; -1 until `done` arrives. */
  endLine: number;
  exitCode: number | null;
  /** The last OSC 133;C line number, when the shell reported one. */
  reportedLine: number | null;
}

/**
 * Folds the event stream into the block the pane decorates. Kept separate from
 * xterm so the line arithmetic is testable: the caller supplies absolute buffer
 * line numbers from the live terminal.
 */
export function createCommandBlockTracker() {
  let open: CommandBlock | null = null;
  let last: CommandBlock | null = null;

  return {
    /** Block awaiting a `done`, or null. */
    open: () => open,
    /** Most recently completed block, or null. */
    last: () => last,
    /** Mark the start of a command block at `line` (the current cursor line). */
    start(line: number): void {
      open = { startLine: line, endLine: -1, exitCode: null, reportedLine: null };
    },
    apply(event: ShellIntegrationEvent, cursorLine: number): void {
      if (event.type === 'prompt') {
        // A prompt with no finished block before it means the shell never
        // reported a `done` (e.g. a crash). Close it so the pane is not stuck
        // with a decoration that runs to the end of the buffer.
        if (open) {
          open.endLine = cursorLine;
          last = open;
          open = null;
        }
        return;
      }
      if (event.type === 'command') {
        if (!open) open = { startLine: cursorLine, endLine: -1, exitCode: null, reportedLine: null };
        open.reportedLine = event.line;
        return;
      }
      if (event.type !== 'done') return;
      if (!open) open = { startLine: cursorLine, endLine: -1, exitCode: null, reportedLine: null };
      open.endLine = cursorLine;
      open.exitCode = event.exitCode;
      last = open;
      open = null;
    },
  };
}

/** Human label for the last exit code shown in a pane header. */
export function exitCodeLabel(exitCode: number | null | undefined): string | null {
  if (exitCode === null || exitCode === undefined) return null;
  return exitCode === 0 ? 'exit 0' : `exit ${exitCode}`;
}

// -- the command the shell is running RIGHT NOW -------------------------------
//
// The parser above already sees `C;<n>` (the buffer line the command ended on)
// and `D;<code>`, but it throws the line number away and only the exit code
// reaches the UI. xterm's buffer, however, still holds the line the user typed,
// so the command itself is recoverable without any extra escape sequence and
// without a second PTY probe.
//
// What is published is deliberately MUTED chrome: the pane header and the tab
// strip show the running command so you can tell four identical-looking shells
// apart at a glance. It is a report of what the shell says it is doing, not a
// claim that the process is healthy - a crashed command reports the same text
// with a non-zero exit code beside it.

// -- the running command a pane is executing ---------------------------------
//
// A terminal is a shared resource here: the tab strip, the split-pane headers
// and the task manager all need "which command is running right now" for a
// pane they do not own, and the pane itself only knows it inside a parser
// callback. Module-level for the same reason as `sessionPersistence.ts`'s PTY
// registry: it is live, not persisted, and rebuilt whenever a shell starts.

const runningCommands = new Map<string, string>();
const runningSubscribers = new Set<() => void>();

/** Announce (or, with `null`, clear) the command `paneId` is running. */
export function setRunningCommand(paneId: string, command: string | null): void {
  const next = command && command.trim() ? command.trim() : null;
  const current = runningCommands.get(paneId) ?? null;
  if (next === current) return;
  if (next === null) runningCommands.delete(paneId);
  else runningCommands.set(paneId, next);
  for (const fn of runningSubscribers) {
    try { fn(); } catch { /* one bad subscriber must not break a pane */ }
  }
}

/** The command `paneId` is running, or null. */
export function runningCommandFor(paneId: string): string | null {
  return runningCommands.get(paneId) ?? null;
}

/** Every pane with a command in flight, keyed by pane id. */
export function runningCommandsSnapshot(): Record<string, string> {
  return Object.fromEntries(runningCommands);
}

export function subscribeRunningCommands(fn: () => void): () => void {
  runningSubscribers.add(fn);
  return () => { runningSubscribers.delete(fn); };
}

/** Test seam. */
export function _resetRunningCommands(): void {
  runningCommands.clear();
  runningSubscribers.clear();
}

/**
 * The command text from a buffer line the shell marked with `OSC 133;C;<n>`.
 *
 * The marked line is the PROMPT LINE, so what follows the shell's own prompt
 * decoration is the command. Prompt prefixes differ per shell (PowerShell,
 * bash with a right-hand prompt, fish), so this is a conservative trim: take
 * everything after the last prompt-ish separator on the line, and if that
 * leaves nothing, fall back to the trimmed line. A prompt that ends in `>` with
 * no space after it is the common shape, which is why the separator check
 * requires whitespace after it.
 */
export function commandTextFromLine(line: unknown): string | null {
  if (line === null || line === undefined) return null;
  const raw =
    typeof line === 'string'
      ? line
      : typeof (line as { translateToString?: unknown }).translateToString === 'function'
        ? String((line as { translateToString(trim?: boolean): string }).translateToString(true))
        : null;
  if (raw === null) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  // `$ `, `> `, `? `, `PS C:\dev> ` - the last one that is followed by a space.
  const match = trimmed.match(/([$>#%❯›»])\s(?=\S)/);
  if (!match) return trimmed;
  const candidate = trimmed.slice((match.index ?? 0) + 1).trim();
  return candidate || trimmed;
}

/**
 * Fold the parser's events into "the command this pane is running", given a way
 * to read a buffer line. Kept out of the component so the rule - a `C` mark
 * opens a block, a `D` closes it, anything else leaves the current command
 * alone - is assertable without a terminal.
 */
export function createRunningCommandModel(
  readLine: (line: number) => unknown,
): { apply: (event: ShellIntegrationEvent) => string | null } {
  let current: string | null = null;
  return {
    apply(event: ShellIntegrationEvent): string | null {
      if (event.type === 'command') {
        current = event.line === null ? null : commandTextFromLine(readLine(event.line));
        return current;
      }
      if (event.type === 'done') {
        // The command is over the moment it reports an exit code, whatever the
        // text was. Leaving it up after `D` would label an idle shell "running".
        current = null;
        return null;
      }
      if (event.type === 'prompt') {
        // A fresh prompt with no `D` in between means the shell came back
        // without reporting anything (a crash, a `reset`). Clear rather than
        // leave a command that is not running.
        current = null;
        return null;
      }
      return current;
    },
  };
}
