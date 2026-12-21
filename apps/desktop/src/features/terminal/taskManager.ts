// Task manager - the running-task list, and the pure projection behind it.
//
// One list, three sources, because a "task" in HARU is any of:
//   * a terminal - a live `zed_terminal` PTY (the user's own shell)
//   * a job - a durable `background::jobs` entry (opencode-style jobs)
//   * a command - a chat background command from `run_command_background`
//
// The backend returns the raw rows (`haru_task_list`); everything the UI shows —
// the label, the status word, the tone, the elapsed clock, whether "focus" can
// do anything - is computed here, in one pure function, so it can be tested
// without a PTY, a database or a Tauri runtime.
//
// Killing reuses what already exists rather than adding a second kill path:
//   terminal  ? `terminal_kill`            (process tree, user-PTY slot freed)
//   job       ? `background_cancel`
//   command   ? `kill_background_command`  (fails loudly when nothing is live)

import { invoke } from '@tauri-apps/api/core';

// -- wire types --------------------------------------------------------------

export type TaskKind = 'terminal' | 'job' | 'command';

export type TaskStatus = 'running' | 'completed' | 'failed' | 'cancelled' | 'exited';

export interface RawTask {
  id: string;
  kind: TaskKind;
  title: string;
  command: string;
  cwd: string;
  status: string;
  pid: number | null;
  /** `msg_id` for chat background commands - the key `kill_background_command` takes. */
  handle: number | null;
  started_at: number;
  elapsed_ms: number;
  killable: boolean;
  detail: string | null;
}

export async function listTasks(dir?: string | null): Promise<RawTask[]> {
  const rows = await invoke<RawTask[]>('haru_task_list', { dir: dir ?? null });
  return Array.isArray(rows) ? rows : [];
}

/**
 * Ask the backend to install OSC 133 prompt marks in a live shell. Best effort:
 * a shell that cannot be instrumented (or a backend without the command) just
 * means the pane renders no command decorations.
 */
export async function enableShellIntegration(ptyId: string): Promise<boolean> {
  try {
    await invoke('pty_enable_shell_integration', { id: ptyId });
    return true;
  } catch {
    return false;
  }
}

/**
 * Stop a task by its projected `key` (`${kind}:${id}`), on the one of the three
 * kill paths that actually owns that kind.
 *
 * Extracted from `TaskManagerPanel` so the dock command palette can stop a task
 * through the SAME call - a second implementation of this switch would be a
 * second place to get the `msg_id` mapping wrong, and that mapping is the
 * difference between a working Stop button and one that reports success and
 * changes nothing.
 *
 * Rejects when the key is malformed or the backend refuses, so a caller can
 * show the error rather than pretending the task stopped.
 */
export async function killTaskByKey(key: string, dir?: string | null): Promise<void> {
  if (key === 'terminal:') {
    throw new Error('This task has no terminal handle to stop.');
  }
  if (key.startsWith('terminal:')) {
    await invoke('terminal_kill', { id: key.slice('terminal:'.length) });
    return;
  }
  if (key.startsWith('job:')) {
    await invoke('background_cancel', { id: key.slice('job:'.length) });
    return;
  }
  if (key.startsWith('command:')) {
    // A chat background command is keyed by `msg_id`, which is exactly what
    // `kill_background_command` takes (`tasks.rs` keeps the numeric handle in
    // `TaskInfo.handle` for the same reason). `dir` is optional there but it is
    // what flips the chat row to `cancelled`.
    const msgId = Number(key.slice('command:'.length));
    if (!Number.isFinite(msgId)) {
      throw new Error('This command has no numeric handle to stop.');
    }
    await invoke('kill_background_command', { msgId, dir: dir ?? null });
    return;
  }
  throw new Error(`Unknown task kind: ${key || '(empty)'}`);
}

// -- projection --------------------------------------------------------------

export type TaskTone = 'running' | 'ok' | 'error' | 'idle';

export type TaskFocus =
  | { type: 'terminal'; tabId: string }
  | { type: 'chat' }
  | { type: 'none' };

export interface ProjectedTask {
  /** Stable React key / command handle. */
  key: string;
  kind: TaskKind;
  label: string;
  command: string;
  cwd: string;
  status: TaskStatus;
  statusLabel: string;
  tone: TaskTone;
  pid: number | null;
  startedLabel: string;
  killable: boolean;
  focus: TaskFocus;
  detail: string | null;
}

export interface TaskSummary {
  total: number;
  running: number;
  failed: number;
}

/** What the projection needs to know that only the frontend has. */
export interface TaskProjectionContext {
  /** backend PTY id ? the terminal tab that owns it. */
  terminalsByPty?: Map<string, { tabId: string; title?: string }>;
  /** Rename overrides, keyed by task id (see `setTaskAlias`). */
  aliases?: Map<string, string>;
}

const STATUS_WORDS: Record<TaskStatus, string> = {
  running: 'running',
  completed: 'done',
  failed: 'failed',
  cancelled: 'cancelled',
  exited: 'exited',
};

const KIND_WORDS: Record<TaskKind, string> = {
  terminal: 'Terminal',
  job: 'Background job',
  command: 'Background command',
};

function normalizeStatus(raw: string): TaskStatus {
  switch (raw) {
    case 'running':
      return 'running';
    case 'completed':
    case 'done':
    case 'success':
      return 'completed';
    case 'failed':
    case 'error':
      return 'failed';
    case 'cancelled':
    case 'canceled':
      return 'cancelled';
    case 'exited':
    case 'dead':
      return 'exited';
    default:
      return 'running';
  }
}

function toneFor(status: TaskStatus): TaskTone {
  switch (status) {
    case 'running':
      return 'running';
    case 'failed':
      return 'error';
    case 'completed':
      return 'ok';
    default:
      return 'idle';
  }
}

/** `2m 14s` / `48s` / `just now` — compact and stable for a fixed-width column. */
export function formatElapsed(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return '0s';
  const seconds = Math.floor(ms / 1000);
  if (seconds < 5) return 'just now';
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  if (minutes < 60) return rest ? `${minutes}m ${rest}s` : `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  const restMinutes = minutes % 60;
  return restMinutes ? `${hours}h ${restMinutes}m` : `${hours}h`;
}

function basename(cwd: string): string {
  const parts = cwd.replace(/\\/g, '/').split('/').filter(Boolean);
  return parts[parts.length - 1] || cwd;
}

function shortCommand(command: string, max = 72): string {
  const flat = command.replace(/\s+/g, ' ').trim();
  if (flat.length <= max) return flat;
  return `${flat.slice(0, max - 1)}…`;
}

/**
 * Raw rows ? the rows the panel renders.
 *
 * Ordering: everything still running first (newest started at the top), then
 * finished work, so a long build's failure is never buried under a pile of
 * completed rows. Ties break on id so the list does not shuffle between polls.
 */
export function projectTasks(raw: unknown, ctx: TaskProjectionContext = {}): ProjectedTask[] {
  const rows = coerceRows(raw);
  const terminals = ctx.terminalsByPty ?? new Map();
  const aliases = ctx.aliases ?? new Map();

  const projected = rows.map((row): ProjectedTask => {
    const status = normalizeStatus(row.status);
    const owner = terminals.get(row.id);
    const alias = aliases.get(row.id);
    const label =
      alias ||
      row.title ||
      owner?.title ||
      // The backend already sends `title` as the shell's basename for a
      // terminal; this covers a row that arrives without one, and it must
      // reduce a full path to the same basename rather than truncating the
      // middle out of it.
      (row.kind === 'terminal' ? basename(row.command) || KIND_WORDS.terminal : KIND_WORDS[row.kind]);
    return {
      key: `${row.kind}:${row.id}`,
      kind: row.kind,
      label: shortCommand(label, 48),
      command: shortCommand(row.command),
      cwd: row.cwd,
      status,
      statusLabel: STATUS_WORDS[status],
      tone: toneFor(status),
      pid: row.pid,
      startedLabel: formatElapsed(row.elapsed_ms),
      killable: row.killable && status === 'running',
      focus: focusFor(row, owner),
      detail: row.detail,
    };
  });

  return projected.sort((a, b) => {
    const byStatus = rank(a.status) - rank(b.status);
    if (byStatus !== 0) return byStatus;
    // Ties break on the key alone. The key is derived from the backend id, so
    // the order cannot shuffle between polls - which a formatted elapsed label
    // ("2h" vs "just now") compared as a string would happily do.
    return a.key.localeCompare(b.key);
  });
}

function rank(status: TaskStatus): number {
  switch (status) {
    case 'running':
      return 0;
    case 'failed':
      return 1;
    case 'exited':
      return 2;
    case 'cancelled':
      return 3;
    default:
      return 4;
  }
}

function focusFor(row: CoercedRow, owner: { tabId: string } | undefined): TaskFocus {
  if (row.kind === 'terminal') return owner ? { type: 'terminal', tabId: owner.tabId } : { type: 'none' };
  if (row.kind === 'command') return { type: 'chat' };
  return { type: 'none' };
}

interface CoercedRow {
  id: string;
  kind: TaskKind;
  title: string;
  command: string;
  cwd: string;
  status: string;
  pid: number | null;
  handle: number | null;
  started_at: number;
  elapsed_ms: number;
  killable: boolean;
  detail: string | null;
}

function coerceRows(raw: unknown): CoercedRow[] {
  if (!Array.isArray(raw)) return [];
  const out: CoercedRow[] = [];
  for (const entry of raw) {
    if (!entry || typeof entry !== 'object') continue;
    const r = entry as Record<string, unknown>;
    if (typeof r.id !== 'string' || !r.id) continue;
    const kind: TaskKind = r.kind === 'job' || r.kind === 'command' ? r.kind : 'terminal';
    out.push({
      id: r.id,
      kind,
      title: typeof r.title === 'string' ? r.title : '',
      command: typeof r.command === 'string' ? r.command : '',
      cwd: typeof r.cwd === 'string' ? r.cwd : '',
      status: typeof r.status === 'string' ? r.status : 'running',
      pid: typeof r.pid === 'number' ? r.pid : null,
      handle: typeof r.handle === 'number' ? r.handle : null,
      started_at: typeof r.started_at === 'number' ? r.started_at : 0,
      elapsed_ms: typeof r.elapsed_ms === 'number' ? r.elapsed_ms : 0,
      killable: r.killable === true,
      detail: typeof r.detail === 'string' ? r.detail : null,
    });
  }
  return out;
}

/** Counts for the toggle badge. `running` is what the user acts on. */
export function summariseTasks(tasks: ProjectedTask[]): TaskSummary {
  let running = 0;
  let failed = 0;
  for (const t of tasks) {
    if (t.status === 'running') running += 1;
    else if (t.status === 'failed') failed += 1;
  }
  return { total: tasks.length, running, failed };
}

/** `~/dev/haru` — the directory column, shortened to its last two segments. */
export function shortCwd(cwd: string): string {
  if (!cwd) return '';
  const parts = cwd.replace(/\\/g, '/').split('/').filter(Boolean);
  if (parts.length <= 2) return parts.join('/');
  return `…/${parts.slice(-2).join('/')}`;
}

export { basename as taskDirName };
