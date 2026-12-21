import { invoke } from '../transport';

/**
 * Compact execution-ledger projection attached to a durable run.
 *
 * Mirrors `ExecutionLedger::projection()` in the Rust kernel: revisions plus
 * one payload-free row per task. Evidence references, failure messages and
 * ownership payloads never cross this boundary.
 */
export interface ExecutionLedgerTask {
  id: string;
  title: string;
  status: string;
  evidence_count: number;
  failure_count: number;
}

export interface ExecutionLedger {
  requirement_revision: number;
  strategy_revision: number;
  environment_revision: number;
  evidence_revision: number;
  tasks: ExecutionLedgerTask[];
}

/**
 * `session.execution_ledger` payload. Sessions are the run ids in the durable
 * projection, so `session_id` scopes the event to exactly one run.
 */
export interface ExecutionLedgerEvent {
  session_id: string;
  timestamp: number;
  execution_ledger: ExecutionLedger;
}

export interface DurableRun {
  id: string;
  thread_id: string;
  project_dir: string;
  worktree: string | null;
  worktree_branch: string | null;
  status: string;
  mode: string | null;
  intent: string;
  summary: string | null;
  error: string | null;
  started_at_ms: number;
  ended_at_ms: number | null;
  turns_used: number;
  tokens_used: number;
  item_count: number;
  updated_at_ms: number;
  /** Live ledger projection; absent when the run never opened one. */
  execution_ledger?: ExecutionLedger | null;
}

export interface TurnItem {
  id: string;
  run_id: string;
  thread_id: string;
  project_dir: string;
  seq: number;
  item_type: 'message' | 'tool';
  role: string | null;
  text: string;
  tool_name: string | null;
  status: string | null;
  payload_json: string;
  created_at_ms: number;
}

export interface BackfillReport {
  projects: number;
  runs: number;
  items: number;
}

const LEDGER_REVISIONS = [
  'requirement_revision',
  'strategy_revision',
  'environment_revision',
  'evidence_revision',
] as const;

function isLedgerTask(value: unknown): value is ExecutionLedgerTask {
  if (typeof value !== 'object' || value === null) return false;
  const task = value as Record<string, unknown>;
  return (
    typeof task.id === 'string' &&
    typeof task.title === 'string' &&
    typeof task.status === 'string' &&
    typeof task.evidence_count === 'number' &&
    typeof task.failure_count === 'number'
  );
}

/**
 * Shape guard for the projection. Only the documented fields are accepted, so
 * an unexpected payload is dropped instead of rendered raw.
 */
export function isExecutionLedger(value: unknown): value is ExecutionLedger {
  if (typeof value !== 'object' || value === null) return false;
  const ledger = value as Record<string, unknown>;
  const revisions = LEDGER_REVISIONS.map((key) => ledger[key]);
  return (
    revisions.every((revision) => typeof revision === 'number' && Number.isFinite(revision)) &&
    Array.isArray(ledger.tasks) &&
    ledger.tasks.every(isLedgerTask)
  );
}

/**
 * Apply one live `session.execution_ledger` event to the run it names.
 *
 * Runs are keyed by session id, so an event can only touch its own row: an
 * event for another thread is ignored, and a malformed payload leaves the list
 * unchanged. Nothing is refetched or backfilled here.
 */
export function withExecutionLedger(
  runs: DurableRun[],
  event: ExecutionLedgerEvent,
): DurableRun[] {
  if (
    !event ||
    typeof event.session_id !== 'string' ||
    !isExecutionLedger(event.execution_ledger)
  ) {
    return runs;
  }
  let changed = false;
  const next = runs.map((run) => {
    if (run.id !== event.session_id) return run;
    changed = true;
    return { ...run, execution_ledger: event.execution_ledger };
  });
  return changed ? next : runs;
}

/** Projected runs for one durable thread; backfills first when needed. */
export async function harnessThreadRuns(
  threadId: string,
  dir: string,
): Promise<DurableRun[]> {
  return invoke<DurableRun[]>('harness_thread_runs', { threadId, dir });
}

export async function harnessRunItems(runId: string): Promise<TurnItem[]> {
  return invoke<TurnItem[]>('harness_run_items', { runId });
}

/** Replay `session.meta` and `chat.turn` rows into the run tables. */
export async function harnessRunsBackfill(dir?: string): Promise<BackfillReport> {
  return invoke<BackfillReport>('harness_runs_backfill', { dir: dir ?? null });
}
