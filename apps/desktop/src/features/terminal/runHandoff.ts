// Run / debug handoff - the seam between "something wants to run a command" and
// "a terminal shows it".
//
// The DAP client belongs to another agent, so this file does NOT reach into
// debug components and they do not reach into terminal internals. Instead there
// are two window events, which is the same pattern the dock already uses
// (`haru:run-in-pty`, `haru:paste-text`, `haru:clear-terminal`):
//
//   `haru:terminal-run-request`  ? spawn a terminal and type a command into it.
//                                 `detail` is a `RunRequest`.
//   `haru:debug-session`         ? "a debug session exists"; `detail` is a
//                                 `DebugSessionLink`. The terminal side decides
//                                 which pane (if any) it belongs to and shows
//                                 it there.
//
// Both are also plain functions, so a caller that can import this module never
// has to go through `window` at all. `installRunHandoffListeners()` wires the
// events once and is called by `TerminalPanel`, which is the only place that
// knows the active tab.
//
// What this deliberately does NOT do:
//   * launch the debugger (that is `debugStore.launch`, and its config owns
//     cwd, adapter and program - two owners for one PTY would be a bug);
//   * claim a program it did not start is "its" terminal. `matchDebugLink` is
//     explicit about how a session gets attached to a pane, and when it cannot
//     tell it returns null and the session simply has no terminal.

import { terminalWrite } from '../../lib/api/sessions';
import { useStore } from '../../store';
import { stageTerminalEnv } from '../../store/terminalStore';
import { terminalPtyForTab } from './sessionPersistence';

/** Fired by anything that wants a command run in a terminal. */
export const RUN_REQUEST_EVENT = 'haru:terminal-run-request';
/** Fired by the debug side whenever its session state changes. */
export const DEBUG_SESSION_EVENT = 'haru:debug-session';

/** Who asked for the run - used only for the tab's tooltip. */
export type RunOrigin = 'debug' | 'task' | 'palette' | 'editor' | 'terminal';

export interface RunRequest {
  /** The command line, typed into the shell exactly as the user would. */
  command: string;
  /** Directory for the new tab. Falls back to the project's current dir. */
  cwd?: string;
  /** Tab title. Defaults to the command's first word. */
  label?: string;
  /** `KEY=VALUE` overrides applied to the spawned shell. */
  env?: string[];
  origin?: RunOrigin;
  /**
   * Run in an EXISTING tab instead of opening one. The debug view uses this
   * when a terminal is already open in the same project, so "run" does not
   * leave a trail of one-line shells behind.
   */
  tabId?: string;
}

export type DebugSessionStatus = 'starting' | 'running' | 'paused' | 'terminated' | 'error';

export interface DebugSessionLink {
  sessionId: string;
  name: string;
  program: string;
  status: DebugSessionStatus;
  /** Set by the caller when it knows the pane; otherwise matched by cwd. */
  tabId?: string | null;
}

export interface TerminalRun {
  runId: string;
  tabId: string;
  command: string;
  label: string;
  cwd: string;
  startedAt: number;
  origin: RunOrigin;
}

export interface RunHandoffResult {
  run: TerminalRun;
  /** False when the shell never came up in time; the tab still exists. */
  dispatched: boolean;
  /** Present when `dispatched` is false. */
  reason?: string;
}

// -- registry ----------------------------------------------------------------
//
// Live state again, for the same reason as `sessionPersistence`'s PTY registry:
// the pane owns the truth and everyone else needs to read it, and a PTY id
// means nothing across a restart.

const runs = new Map<string, TerminalRun>();
const runSubscribers = new Set<() => void>();

export function publishRun(run: TerminalRun): void {
  runs.set(run.tabId, run);
  notifyRuns();
}

export function clearRun(tabId: string): void {
  if (runs.delete(tabId)) notifyRuns();
}

export function runForTab(tabId: string): TerminalRun | null {
  return runs.get(tabId) ?? null;
}

export function allRuns(): TerminalRun[] {
  return [...runs.values()];
}

export function subscribeRuns(fn: () => void): () => void {
  runSubscribers.add(fn);
  return () => { runSubscribers.delete(fn); };
}

function notifyRuns(): void {
  for (const fn of runSubscribers) {
    try { fn(); } catch { /* one bad subscriber must not break a pane */ }
  }
}

// -- debug session links -----------------------------------------------------

const debugLinks = new Map<string, DebugSessionLink>();
const debugSubscribers = new Set<() => void>();

export function linkDebugSession(link: DebugSessionLink): void {
  if (!link?.sessionId) return;
  debugLinks.set(link.sessionId, link);
  for (const fn of debugSubscribers) {
    try { fn(); } catch { /* ignore */ }
  }
}

export function clearDebugSession(sessionId: string): void {
  if (debugLinks.delete(sessionId)) {
    for (const fn of debugSubscribers) {
      try { fn(); } catch { /* ignore */ }
    }
  }
}

export function debugLinkForTab(tabId: string): DebugSessionLink | null {
  for (const link of debugLinks.values()) {
    if (link.tabId === tabId) return link;
  }
  return null;
}

export function allDebugLinks(): DebugSessionLink[] {
  return [...debugLinks.values()];
}

export function subscribeDebugLinks(fn: () => void): () => void {
  debugSubscribers.add(fn);
  return () => { debugSubscribers.delete(fn); };
}

/** Test seam. */
export function _resetRunHandoff(): void {
  runs.clear();
  runSubscribers.clear();
  debugLinks.clear();
  debugSubscribers.clear();
}

// -- matching a debug session to a pane --------------------------------------

/** A pane the matcher is allowed to choose. */
export interface LinkCandidate {
  tabId: string;
  cwd: string;
  /** The command the pane is running, when OSC 133 reported one. */
  command?: string | null;
}

function normalizePath(p: string): string {
  return p.replace(/\\/g, '/').replace(/\/$/, '').toLowerCase();
}

function baseName(p: string): string {
  const parts = p.replace(/\\/g, '/').split('/');
  return parts[parts.length - 1] || p;
}

/**
 * Decide which pane a debug session belongs to.
 *
 * Priority, highest first:
 *   1. the caller named a `tabId` and that pane exists - no guessing;
 *   2. exactly ONE pane is running a command whose first word is the program's
 *      basename, i.e. you typed `python app.py` in exactly one shell;
 *   3. exactly ONE pane lives in the program's directory.
 *
 * If more than one pane qualifies at any step, the answer is null. Showing the
 * chip on the wrong shell is worse than showing it nowhere, and a user who wants
 * it on a specific pane can say which by passing `tabId`.
 */
export function matchDebugLink(link: DebugSessionLink, candidates: LinkCandidate[]): string | null {
  if (link.tabId && candidates.some((c) => c.tabId === link.tabId)) return link.tabId;
  const program = baseName(link.program || '');
  if (program) {
    const running = candidates.filter((c) => commandMentions(c.command, program));
    if (running.length === 1) return running[0].tabId;
  }
  const dir = normalizePath(dirOf(link.program));
  if (dir) {
    const inDir = candidates.filter((c) => normalizePath(c.cwd) === dir);
    if (inDir.length === 1) return inDir[0].tabId;
  }
  return null;
}

/**
 * Does `command` run `program`?
 *
 * Any whitespace-separated token whose basename matches, not just the first
 * one: you type `python app.py`, not `app.py`, and the shell is what turned the
 * bare name into a process. Matching only the first word would never find the
 * pane a Python or Node debug session is actually in.
 */
function commandMentions(command: string | null | undefined, program: string): boolean {
  const trimmed = (command ?? '').trim();
  if (!trimmed) return false;
  return trimmed.split(/\s+/).some((token) => {
    const name = baseName(token);
    // The program comes from a launch config and the command from a prompt, so
    // the same file is one of `server`, `server.exe` depending on who typed it.
    return name === program || `${program}.exe` === name;
  });
}

function dirOf(p: string): string {
  const normalized = p.replace(/\\/g, '/');
  const at = normalized.lastIndexOf('/');
  return at > 0 ? normalized.slice(0, at) : '';
}

// -- running a command in a terminal -----------------------------------------

/** How long to wait for a fresh shell to report its PTY id. */
const PTY_WAIT_MS = 4000;

let runSeq = 0;

function newRunId(): string {
  runSeq += 1;
  return `run-${Date.now().toString(36)}-${runSeq}`;
}

/**
 * Resolve a tab's PTY id, waiting for the shell to come up.
 *
 * `terminal_create` is issued by the mounted `TerminalInstance`, not here, so
 * the handoff waits for that instead of spawning a second shell. Times out
 * rather than hanging: a shell that never starts must not wedge the caller (the
 * debug view) behind a promise that never settles.
 */
export async function waitForTerminalPty(
  tabId: string,
  timeoutMs: number = PTY_WAIT_MS,
): Promise<string | null> {
  const existing = terminalPtyForTab(tabId);
  if (existing) return existing;
  return new Promise((resolve) => {
    let settled = false;
    const finish = (value: string | null) => {
      if (settled) return;
      settled = true;
      clearInterval(poll);
      clearTimeout(timer);
      resolve(value);
    };
    const poll = setInterval(() => {
      const pty = terminalPtyForTab(tabId);
      if (pty) finish(pty);
    }, 25);
    const timer = setTimeout(() => finish(null), timeoutMs);
  });
}

/**
 * Open (or reuse) a terminal and type `request.command` into it.
 *
 * The command goes through the PTY as keystrokes rather than through a
 * `hidden_cmd` background spawn: this is the user's own visible shell, so it
 * inherits their profile, their PATH, their prompt and their job control, and
 * the output lands where they can see it. `hidden_cmd` is for background
 * processes, not for this.
 *
 * A trailing `\r` is the carriage return the shell needs to submit the line.
 */
export async function runTaskInTerminal(
  request: RunRequest,
  options: { timeoutMs?: number } = {},
): Promise<RunHandoffResult> {
  const command = (request.command ?? '').trim();
  if (!command) {
    return {
      run: {
        runId: newRunId(),
        tabId: request.tabId ?? '',
        command: '',
        label: '',
        cwd: request.cwd ?? '',
        startedAt: Date.now(),
        origin: request.origin ?? 'task',
      },
      dispatched: false,
      reason: 'No command to run',
    };
  }

  const store = useStore.getState();
  const cwd = request.cwd || store.currentDir || '.';
  const label = request.label || command.split(/\s+/)[0] || 'Run';

  let tabId = request.tabId ?? null;
  if (!tabId) {
    // `createTerminalTab` writes through zustand's `set`, which REPLACES the
    // state object. `store` is the snapshot taken above, so it can never observe
    // the tab that call creates - reading `store.activeTerminalTabId` after the
    // await is what typed every task into the PREVIOUSLY active terminal and
    // left the new tab empty. The ids are captured before and the state read
    // back after, and the tab this call actually appended wins over whatever is
    // active by then.
    const before = new Set(store.terminalTabs.map((t) => t.id));
    await store.createTerminalTab(cwd, label, undefined);
    const after = useStore.getState();
    tabId =
      after.terminalTabs.find((t) => !before.has(t.id) && t.cwd === cwd && t.title === label)?.id ??
      after.activeTerminalTabId;
  }
  if (!tabId) {
    return {
      run: {
        runId: newRunId(),
        tabId: '',
        command,
        label,
        cwd,
        startedAt: Date.now(),
        origin: request.origin ?? 'task',
      },
      dispatched: false,
      reason: 'The terminal could not be opened',
    };
  }

  // Staged for the shell `TerminalInstance` is about to spawn, not written into
  // the command line: `FOO=bar npm test` only sets it for that one process,
  // while a task profile is meant to be the environment the whole task runs in.
  if (request.env?.length) stageTerminalEnv(tabId, request.env);

  const run: TerminalRun = {
    runId: newRunId(),
    tabId,
    command,
    label,
    cwd,
    startedAt: Date.now(),
    origin: request.origin ?? 'task',
  };
  publishRun(run);

  const ptyId = await waitForTerminalPty(tabId, options.timeoutMs);
  if (!ptyId) {
    return { run, dispatched: false, reason: 'The shell did not start in time' };
  }
  try {
    await terminalWrite(ptyId, `${command}\r`);
  } catch (error) {
    return { run, dispatched: false, reason: errorText(error) };
  }
  return { run, dispatched: true };
}

function errorText(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === 'string') return error;
  const message = (error as { message?: string })?.message;
  return typeof message === 'string' ? message : String(error ?? 'Unknown error');
}

// -- the window-event seam ---------------------------------------------------

/**
 * Wire both events for as long as the returned teardown is alive. Idempotent
 * per call: each call adds its own listeners, so a strict-mode double-setup
 * yields two teardowns and exactly one surviving listener each.
 */
export function installRunHandoffListeners(): () => void {
  const onRunRequest = (event: Event) => {
    const detail = (event as CustomEvent<RunRequest>).detail;
    if (!detail?.command) return;
    void runTaskInTerminal({ ...detail, origin: detail.origin ?? 'editor' }).then((result) => {
      if (result.dispatched) return;
      useStore
        .getState()
        .addNotification(result.reason ?? 'The command could not be run', 'error');
    });
  };

  const onDebugSession = (event: Event) => {
    const detail = (event as CustomEvent<DebugSessionLink>).detail;
    if (!detail?.sessionId) return;
    if (detail.status === 'terminated' || detail.status === 'error') {
      clearDebugSession(detail.sessionId);
      return;
    }
    const store = useStore.getState();
    const candidates: LinkCandidate[] = store.terminalTabs.map((tab) => ({
      tabId: tab.id,
      cwd: tab.cwd,
      command: runForTab(tab.id)?.command ?? null,
    }));
    linkDebugSession({ ...detail, tabId: matchDebugLink(detail, candidates) });
  };

  window.addEventListener(RUN_REQUEST_EVENT, onRunRequest);
  window.addEventListener(DEBUG_SESSION_EVENT, onDebugSession);

  return () => {
    window.removeEventListener(RUN_REQUEST_EVENT, onRunRequest);
    window.removeEventListener(DEBUG_SESSION_EVENT, onDebugSession);
  };
}

/** Convenience for the debug view: fire the run event without importing this. */
export function requestTerminalRun(request: RunRequest): void {
  window.dispatchEvent(new CustomEvent<RunRequest>(RUN_REQUEST_EVENT, { detail: request }));
}

/** Convenience for the debug view: report session state without importing this. */
export function reportDebugSession(link: DebugSessionLink): void {
  window.dispatchEvent(new CustomEvent<DebugSessionLink>(DEBUG_SESSION_EVENT, { detail: link }));
}
