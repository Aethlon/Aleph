// Terminal session persistence - what a terminal IS when it is written down,
// and what it can honestly be brought back to.
//
// The truth about PTY persistence: a PTY is a live kernel object. When the app
// exits, the shell, its children, its environment and its shell history die with
// it. Nothing on this side of the wire can resurrect a process, so a "restored"
// terminal is a NEW shell started in the OLD directory, with the OLD buffer
// painted back in as read-only scrollback. This module models that split
// explicitly instead of pretending:
//
//   restorable ? tab identity, title, shell profile, working directory,
//                geometry, creation/activity timestamps, scrollback snapshot
//   NOT restorable ? the process itself, its children, its in-memory shell
//                state (history, env vars, running jobs, the CWD of a
//                directory that no longer exists)
//
// `deserializeTerminalSession` returns a `degraded` block describing exactly
// which of those held, and `restorationNotice` turns it into the sentence the
// pane shows. Nothing in the UI claims more than `degraded` allows.

import type { TerminalTab } from '../../store/types';

/** Mirrors the Rust `TerminalSessionRecord` in `backend/src/sessions.rs`. */
export interface PersistedTerminalSession {
  id: string;
  /** Project root that owns the record (also the database location). */
  project_dir: string;
  /** The shell's working directory as last reported by OSC 7. */
  cwd: string;
  shell?: string | null;
  title: string;
  rows: number;
  cols: number;
  created_at: number;
  last_active: number;
  /** Backend verdict: does `cwd` still exist on disk? */
  cwd_exists: boolean;
}

export interface RestoredGeometry {
  rows: number;
  cols: number;
}

/**
 * What was recovered and what was not. `processLost` is always true - it is
 * spelled out so a caller cannot accidentally treat a restored tab as a live
 * continuation of the old shell.
 */
export interface RestoreDegradation {
  /** Always true: no PTY survives the app. */
  processLost: true;
  /** The stored working directory still exists and will be reused. */
  cwdRestored: boolean;
  /** Where the replacement shell is actually started. */
  spawnCwd: string;
  /** Whether a scrollback snapshot exists to replay under the new shell. */
  scrollback: 'restored' | 'none';
}

export interface RestoredTerminalSession {
  tab: TerminalTab;
  geometry: RestoredGeometry;
  degraded: RestoreDegradation;
}

// -- storage keys (shared with TerminalInstance) ------------------------------

/** Buffer snapshot, written on `beforeunload` and replayed on the next mount. */
export const SCROLLBACK_KEY = (tabId: string) => `haru:terminal-scrollback:${tabId}`;
/** Last known backend PTY id, so a frontend-only reload can find the old shell. */
export const PTY_KEY = (tabId: string) => `haru:terminal-pty:${tabId}`;

export function hasStoredScrollback(tabId: string): boolean {
  try {
    return !!localStorage.getItem(SCROLLBACK_KEY(tabId));
  } catch {
    return false;
  }
}

// -- serialise ---------------------------------------------------------------

const DEFAULT_ROWS = 24;
const DEFAULT_COLS = 80;

function positiveInt(value: unknown, fallback: number): number {
  const n = typeof value === 'number' ? value : Number(value);
  if (!Number.isFinite(n) || n <= 0) return fallback;
  return Math.round(n);
}

/**
 * Build the record written to the project database.
 *
 * `cwd` is the live working directory (OSC 7), NOT the directory the terminal
 * was created in - that is the difference between "restores where you left it"
 * and "always reopens at the project root".
 */
export function serializeTerminalSession(
  tab: TerminalTab,
  projectDir: string,
  geometry?: RestoredGeometry,
): PersistedTerminalSession {
  const cwd = tab.cwd || projectDir;
  return {
    id: tab.id,
    project_dir: projectDir,
    cwd,
    shell: tab.shell ?? null,
    title: tab.title,
    rows: positiveInt(geometry?.rows, DEFAULT_ROWS),
    cols: positiveInt(geometry?.cols, DEFAULT_COLS),
    created_at: tab.created_at,
    last_active: tab.last_active,
    // The backend overwrites this with a real `is_dir` probe on read; it is
    // only a hint in the record we send.
    cwd_exists: true,
  };
}

// -- deserialise -------------------------------------------------------------

/**
 * Turn a stored record back into a tab plus an honest account of what came
 * back. Returns null for records that cannot produce a tab at all (no id).
 *
 * The degradation path is the interesting one: a record whose directory has
 * since been deleted, moved or unmounted still restores - as a tab - but the
 * replacement shell starts in the project root and the pane says so, instead of
 * silently spawning in a directory the shell cannot enter.
 */
export function deserializeTerminalSession(
  raw: unknown,
  projectDir: string,
): RestoredTerminalSession | null {
  const record = coerceRecord(raw);
  if (!record) return null;

  const cwd = record.cwd || projectDir;
  const cwdRestored = record.cwd_exists && !!cwd;
  const spawnCwd = cwdRestored ? cwd : projectDir || cwd;

  const tab: TerminalTab = {
    id: record.id,
    title: record.title || 'Terminal',
    // The in-memory cwd must be the one the shell will actually start in, so
    // the tab strip's badge and OSC 7 agree with reality after the restore.
    cwd: spawnCwd,
    shell: record.shell ?? undefined,
    created_at: record.created_at,
    last_active: record.last_active,
  };

  return {
    tab,
    geometry: { rows: positiveInt(record.rows, DEFAULT_ROWS), cols: positiveInt(record.cols, DEFAULT_COLS) },
    degraded: {
      processLost: true,
      cwdRestored,
      spawnCwd,
      scrollback: hasStoredScrollback(record.id) ? 'restored' : 'none',
    },
  };
}

function coerceRecord(raw: unknown): PersistedTerminalSession | null {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as Record<string, unknown>;
  if (typeof r.id !== 'string' || !r.id) return null;
  const now = Date.now();
  return {
    id: r.id,
    project_dir: typeof r.project_dir === 'string' ? r.project_dir : '',
    cwd: typeof r.cwd === 'string' ? r.cwd : '',
    shell: typeof r.shell === 'string' ? r.shell : null,
    title: typeof r.title === 'string' ? r.title : '',
    rows: positiveInt(r.rows, DEFAULT_ROWS),
    cols: positiveInt(r.cols, DEFAULT_COLS),
    created_at: positiveInt(r.created_at, now),
    last_active: positiveInt(r.last_active, positiveInt(r.created_at, now)),
    cwd_exists: r.cwd_exists === true,
  };
}

// -- boot restore selection --------------------------------------------------
// On boot the app restores AT MOST ONE terminal: the last active one. Every
// other persisted record is pruned (its row deleted by the caller) instead of
// resurrecting a strip of cold tabs that each spawn a shell the moment they
// are clicked. A record is also pruned outright when it is dead or stale:
// its working directory no longer exists (`cwdRestored` false - the backend
// probed it on read), or it has not been active within the stale window.

/** Hard cap on terminals restored at boot: the last active tab only. */
export const MAX_RESTORED_TERMINAL_TABS = 1;

/** A record untouched longer than this is stale and pruned, not restored. */
export const TERMINAL_SESSION_STALE_MS = 30 * 24 * 60 * 60 * 1000;

/** True when a restored session is dead (cwd gone) or stale (idle too long). */
export function isStaleRestoredSession(
  session: RestoredTerminalSession,
  now: number = Date.now(),
): boolean {
  if (!session.degraded.cwdRestored) return true;
  const lastActive = session.tab.last_active || session.tab.created_at;
  return (
    Number.isFinite(lastActive) &&
    lastActive > 0 &&
    now - lastActive > TERMINAL_SESSION_STALE_MS
  );
}

export interface RestoredSelection {
  /** Sessions to bring back (at most `limit`), best first. */
  keep: RestoredTerminalSession[];
  /** Sessions to drop and prune from storage: stale, dead, duplicate or over cap. */
  prune: RestoredTerminalSession[];
}

/**
 * Choose what a boot restore may bring back. Duplicates (first wins), dead
 * and stale sessions are pruned; among the survivors the caller's preferred
 * active tab wins, else the most recently active, then the newest created.
 */
export function selectRestoredTerminalSessions(
  sessions: readonly RestoredTerminalSession[],
  options: {
    preferredActiveId?: string | null;
    limit?: number;
    now?: number;
  } = {},
): RestoredSelection {
  const limit = Math.max(0, Math.min(MAX_RESTORED_TERMINAL_TABS, options.limit ?? MAX_RESTORED_TERMINAL_TABS));
  const now = options.now ?? Date.now();
  const seen = new Set<string>();
  const prune: RestoredTerminalSession[] = [];
  const candidates: RestoredTerminalSession[] = [];
  for (const session of sessions) {
    if (seen.has(session.tab.id) || isStaleRestoredSession(session, now)) {
      prune.push(session);
      continue;
    }
    seen.add(session.tab.id);
    candidates.push(session);
  }
  const preferred = options.preferredActiveId;
  candidates.sort((a, b) => {
    const aPreferred = preferred != null && a.tab.id === preferred ? 0 : 1;
    const bPreferred = preferred != null && b.tab.id === preferred ? 0 : 1;
    if (aPreferred !== bPreferred) return aPreferred - bPreferred;
    if (b.tab.last_active !== a.tab.last_active) return b.tab.last_active - a.tab.last_active;
    return b.tab.created_at - a.tab.created_at;
  });
  return { keep: candidates.slice(0, limit), prune: [...prune, ...candidates.slice(limit)] };
}

// -- degradation reporting ---------------------------------------------------

/**
 * The sentence a restored pane shows. Kept next to the model so the UI can
 * never drift into promising a resurrected process.
 */
export function restorationNotice(degraded: RestoreDegradation): string {
  const where = degraded.cwdRestored
    ? `Shell restarted in ${degraded.spawnCwd}`
    : `Previous directory is gone - shell restarted in ${degraded.spawnCwd}`;
  const scrollback =
    degraded.scrollback === 'restored'
      ? 'scrollback below is a snapshot, not a live process'
      : 'no scrollback snapshot was saved for this terminal';
  return `${where}. The previous process did not survive the restart; ${scrollback}.`;
}

/** Short form for tooltips and the task manager row. */
export function restorationSummary(degraded: RestoreDegradation): string {
  return degraded.cwdRestored ? 'restarted · cwd kept' : 'restarted · cwd lost';
}

// -- restored-tab registry ----------------------------------------------------
//
// `TerminalTab` (store/types.ts) has no field for "this tab came back from disk"
// and that file is not this feature's to change, so the fact lives here as a
// module-level set. TerminalPanel reads it during render; terminalStore marks
// tabs as it restores them, before the store write that re-renders the panel.

const restoredTabs = new Set<string>();

export function markRestored(tabIds: Iterable<string>): void {
  for (const id of tabIds) restoredTabs.add(id);
}

export function clearRestored(tabId?: string): void {
  if (tabId === undefined) restoredTabs.clear();
  else restoredTabs.delete(tabId);
}

export function isRestored(tabId: string): boolean {
  return restoredTabs.has(tabId);
}

/** Every currently-known restored tab (used by tests and by the panel). */
export function restoredTabIds(): string[] {
  return [...restoredTabs];
}

// -- Live PTY ? tab registry --------------------------------------------------
//
// The task manager lists backend PTYs and wants to offer "focus this terminal",
// but it is handed `ptyId` while the tab strip is keyed by `tabId`. TerminalPanel
// is the only place that sees both, and it does so in a ref it cannot share, so
// the mapping is published here instead - the same module-level pattern
// `restoredTabs` above uses, for the same reason.
//
// It is live state, not persistence: it is rebuilt from scratch whenever the
// shell comes up and dropped when it goes, because a PTY id has no meaning
// across restarts.

const ptyToTab = new Map<string, string>();
/** The reverse index, so "every terminal tab's PTY" is a lookup, not a scan. */
const tabToPty = new Map<string, string>();

/** Record which terminal tab owns a freshly created backend PTY. */
export function registerTerminalPty(tabId: string, ptyId: string): void {
  if (!tabId || !ptyId) return;
  ptyToTab.set(ptyId, tabId);
  tabToPty.set(tabId, ptyId);
}

/** Forget a PTY (its shell exited, or the tab was closed). */
export function unregisterTerminalPty(ptyId: string | null | undefined): void {
  if (!ptyId) return;
  const tabId = ptyToTab.get(ptyId);
  if (tabId !== undefined) tabToPty.delete(tabId);
  ptyToTab.delete(ptyId);
}

/** The terminal tab that owns `ptyId`, or null when none is mounted. */
export function terminalTabForPty(ptyId: string | null | undefined): string | null {
  if (!ptyId) return null;
  return ptyToTab.get(ptyId) ?? null;
}

/** The live PTY for a terminal tab, or null when its shell is not up. */
export function terminalPtyForTab(tabId: string): string | null {
  return tabToPty.get(tabId) ?? null;
}

/** Snapshot of the registry, keyed by PTY, for the task manager's projection. */
export function terminalPtyOwners(): Map<string, { tabId: string }> {
  const out = new Map<string, { tabId: string }>();
  for (const [ptyId, tabId] of ptyToTab) out.set(ptyId, { tabId });
  return out;
}

/** Test seam. */
export function _resetPtyOwners(): void {
  ptyToTab.clear();
  tabToPty.clear();
}
