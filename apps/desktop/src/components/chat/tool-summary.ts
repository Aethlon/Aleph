/**
 * HARU chat tool-call presentation helpers (pure, no React).
 *
 * `message.tsx` renders a tool call as: name, a one-line human summary of the
 * arguments, how long it took, and whether it succeeded, failed, or was
 * blocked by the harness loop guard (`session.tool.blocked`).
 *
 * `ToolPart['status']` in `lib/agent/stream/types.ts` is
 * `'pending' | 'running' | 'completed' | 'error'`. A blocked call never
 * executes and never receives a `tool_call_end`, so the processor records it
 * as `pending` with the harness' reason in `error`. `isToolBlocked` is the
 * single place that decodes that.
 */

export type ToolStatus = 'pending' | 'running' | 'completed' | 'error';
/** Presentation-only status, derived from `status` + `error`. */
export type ToolDisplayStatus = 'running' | 'ok' | 'failed' | 'blocked';

export interface ToolLike {
  name: string;
  status: ToolStatus;
  arguments?: Record<string, unknown>;
  output?: string;
  error?: string;
  /** Set by the stream processor when the call starts. */
  startedAt?: number;
  /** Set by the stream processor when the call ends. */
  endedAt?: number;
}

/** Strip the `agent_`/`haru_` namespace and title-case the rest. */
export function friendlyToolName(name: string): string {
  const stripped = String(name ?? '').replace(/^(?:agent|haru)_/i, '');
  const words = stripped
    .split(/[_\-.\s]+/)
    .filter(Boolean)
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1));
  const out = words.length > 0 ? words.join(' ') : String(name ?? '');
  return out.length > 28 ? `${out.slice(0, 25)}…` : out;
}

export function isToolBlocked(tool: Pick<ToolLike, 'status' | 'error'>): boolean {
  return tool.status === 'pending' && !!tool.error;
}

/** Map a part onto the four states the UI actually draws. */
export function toolDisplayStatus(tool: Pick<ToolLike, 'status' | 'error'>): ToolDisplayStatus {
  if (isToolBlocked(tool)) return 'blocked';
  if (tool.status === 'running') return 'running';
  if (tool.status === 'error') return 'failed';
  if (tool.status === 'pending') return 'running';
  return 'ok';
}

/** Token-only colour for a display status (never a literal). */
export function toolStatusColor(status: ToolDisplayStatus): string {
  switch (status) {
    case 'running':
      return 'var(--accent)';
    case 'ok':
      return 'var(--success)';
    case 'failed':
      return 'var(--error)';
    case 'blocked':
      return 'var(--warning)';
  }
}

/** Human label for the status chip. */
export function toolStatusLabel(status: ToolDisplayStatus): string {
  switch (status) {
    case 'running':
      return 'running';
    case 'ok':
      return 'done';
    case 'failed':
      return 'failed';
    case 'blocked':
      return 'blocked';
  }
}

/** `1.2s` / `340ms` — chat-scale durations. */
export function formatElapsed(ms: number): string {
  if (!isFinite(ms) || ms < 0) return '0ms';
  if (ms < 1000) return `${Math.round(ms)}ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`;
  const m = Math.floor(ms / 60_000);
  const s = Math.round((ms % 60_000) / 1000);
  return `${m}m ${s}s`;
}

/** Duration of a finished call, or `null` while it is still running. */
export function toolDurationMs(tool: Pick<ToolLike, 'status' | 'startedAt' | 'endedAt'>): number | null {
  if (tool.status === 'running' || tool.status === 'pending') return null;
  if (tool.startedAt === undefined || tool.endedAt === undefined) return null;
  const d = tool.endedAt - tool.startedAt;
  return d >= 0 ? d : null;
}

/** Arguments that identify what a call acted on, most specific first. */
const IDENTITY_KEYS = [
  'path',
  'file_path',
  'file',
  'notebook_path',
  'paths',
  'files',
  'command',
  'cmd',
  'pattern',
  'query',
  'url',
  'path_or_url',
  'prompt',
  'description',
  'name',
  'message',
  'session_id',
  'agent_id',
  'task',
];

const MAX_SUMMARY = 88;

function firstScalar(args: Record<string, unknown>, key: string): string | null {
  const v = args[key];
  if (typeof v === 'string') return v;
  if (typeof v === 'number' || typeof v === 'boolean') return String(v);
  if (Array.isArray(v)) {
    const parts = v.filter((x): x is string => typeof x === 'string');
    if (parts.length === v.length && v.length > 0) return v.join(', ');
  }
  return null;
}

function middleTruncate(s: string, max: number): string {
  if (s.length <= max) return s;
  const head = Math.ceil((max - 1) / 2);
  const tail = Math.floor((max - 1) / 2);
  return `${s.slice(0, head)}…${s.slice(s.length - tail)}`;
}

/**
 * One-line human summary of a tool call's arguments. Prefers the argument that
 * identifies the target (`path`, `command`, `pattern`, …), appends a scalar
 * modifier when one is present, and falls back to a compact key list. Always
 * single-line so the row cannot reflow.
 */
export function summarizeToolArgs(
  args: Record<string, unknown> | undefined | null,
  limit = MAX_SUMMARY,
): string {
  if (!args) return '';
  const entries = Object.entries(args).filter(([, v]) => v !== undefined && v !== null);
  if (entries.length === 0) return '';

  const primaryKey = IDENTITY_KEYS.find((k) => firstScalar(args, k) !== null);
  const primary = primaryKey ? firstScalar(args, primaryKey)! : null;

  if (primary !== null) {
    // A file path reads better with its directory dropped, and the whole
    // summary is collapsed to one line so the row cannot reflow.
    const flat = primary.replace(/\s+/g, ' ').trim();
    const shown = primaryKey && /path|file|dir/i.test(primaryKey) ? baseName(flat) : flat;
    const other = entries.find(
      ([k, v]) =>
        k !== primaryKey &&
        (typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean') &&
        String(v).trim() !== '',
    );
    const tail = other ? ` · ${other[0]}: ${String(other[1]).replace(/\s+/g, ' ').trim()}` : '';
    return middleTruncate(`${shown}${tail}`, limit);
  }

  // Nothing scalar: a compact key list, e.g. `{ a, b }` or `{ a: [2] }`.
  const shape = entries
    .slice(0, 3)
    .map(([k, v]) => (Array.isArray(v) ? `${k} [${v.length}]` : k))
    .join(', ');
  return middleTruncate(entries.length > 3 ? `{ ${shape}, … }` : `{ ${shape} }`, limit);
}

/** File name for a path, with a short tail when the name alone is ambiguous. */
export function baseName(p: string): string {
  const norm = p.replace(/\\/g, '/').replace(/\/+$/, '');
  const parts = norm.split('/');
  const name = parts[parts.length - 1] || norm;
  const parent = parts.length > 1 ? parts[parts.length - 2] : '';
  if (!parent || name.length >= 24) return name;
  return `${parent}/${name}`;
}

/** True when the tool is a file-mutating call that should show a diff. */
export function isFileMutatingTool(name: string): boolean {
  const n = String(name ?? '').toLowerCase();
  return (
    n.includes('write') ||
    n.includes('edit') ||
    n.includes('patch') ||
    n.includes('replace') ||
    n.includes('apply') ||
    n.includes('multiedit') ||
    n.includes('notebook') ||
    n.includes('create') ||
    n.includes('delete') ||
    n.includes('move') ||
    n.includes('rename')
  );
}

/** True when the tool's output is a patch we can render as a diff. */
export function isDiffTool(name: string, output: string | undefined): boolean {
  const n = String(name ?? '').toLowerCase();
  if (n.includes('diff') || n.includes('patch')) return true;
  if (!output) return false;
  return /^(?:diff --git |--- |\+\+\+ |@@ )/m.test(output) || /^\s*[+-](?![+-])/m.test(output);
}
