/**
 * The Crew data model, mirrored from the Rust bridge.
 *
 * These shapes are the wire contract of the `crew_*` Tauri commands and the
 * `haru:crew-*` events (`apps/desktop/src-tauri/src/crew`), which in turn
 * mirror `haru-crew`'s server types. Field names stay snake_case exactly as
 * Rust serializes them - do not "camelCase" them here.
 */

/** Where a Crew entity lives: this device or the connected Aleph server. */
export type CrewSource = 'local' | 'remote';

/** One registered headless bot (remote server agent or local device profile). */
export interface CrewAgent {
  id: string;
  name: string;
  description: string;
  provider: string;
  model: string;
  system_prompt: string;
  cwd: string;
  parent_id?: string | null;
  created_at_ms: number;
  updated_at_ms: number;
  status: string;
  /** Distinguishes local device profiles from server agents. Defaults to remote. */
  source?: CrewSource;
  /** Local profile fields carried through for the Crew surface. */
  kind?: string;
  enabled?: boolean;
  thread_id?: string | null;
  max_turns?: number | null;
  last_run_at_ms?: number | null;
  avatar?: string | null;
  memory_enabled?: boolean | null;
  memory_notes?: string | null;
  permission_level?: string | null;
  allowed_tools?: string[] | null;
  denied_tools?: string[] | null;
  /** Raw local profile, kept for server sync and local-only affordances. */
  local_profile?: LocalBotProfile;
}

/** One task run by an agent. */
export interface CrewTask {
  id: string;
  kind: string;
  status: string;
  goal: string;
  dir: string;
  created_at_ms: number;
  summary?: string | null;
  error?: string | null;
  artifact?: string | null;
  turns: number;
  tool_calls: number;
  checkpoint?: string | null;
  checkpoint_short?: string | null;
  files_changed: number;
  insertions: number;
  deletions: number;
  untracked_files: number;
  verification?: unknown;
  /** Local device task fields (absent on remote server tasks). */
  source?: CrewSource;
  bot_id?: string;
  thread_id?: string | null;
  session_id?: string | null;
  started_at_ms?: number | null;
  ended_at_ms?: number | null;
  prompt_tokens?: number | null;
  completion_tokens?: number | null;
  cost_usd?: number | null;
  retry_of?: string | null;
}

/** Persistent local device Crew profile as returned by `bot_list`. */
export interface LocalBotProfile {
  id: string;
  name: string;
  persona: string;
  kind: string;
  provider: string | null;
  model: string | null;
  effort?: string | null;
  variant?: string | null;
  fallback_models?: Array<{ provider: string; model: string }>;
  dir: string;
  thread_id: string | null;
  max_turns: number | null;
  enabled: boolean;
  avatar?: string | null;
  memory_enabled?: boolean | null;
  memory_notes?: string | null;
  permission_level?: string | null;
  allowed_tools?: string[] | null;
  denied_tools?: string[] | null;
  created_at_ms: number;
  updated_at_ms: number;
  last_run_at_ms: number | null;
}

/** One local device bot task as returned by `bot_tasks`. */
export interface LocalBotTask {
  id: string;
  bot_id: string;
  thread_id: string | null;
  session_id: string | null;
  prompt: string;
  status: string;
  error: string | null;
  created_at_ms: number;
  started_at_ms: number | null;
  ended_at_ms: number | null;
  prompt_tokens: number | null;
  completion_tokens: number | null;
  cost_usd: number | null;
  retry_of: string | null;
}

/** Result of `bot_run` / `bot_retry_task`. */
export interface LocalBotRunResult {
  bot_id: string;
  session_id: string;
  thread_id: string;
}

/** Sparse patch for `bot_update`. */
export interface LocalBotPatch {
  name?: string;
  persona?: string;
  kind?: string;
  provider?: string | null;
  model?: string | null;
  effort?: string | null;
  variant?: string | null;
  fallback_models?: Array<{ provider: string; model: string }> | null;
  dir?: string;
  max_turns?: number | null;
  enabled?: boolean;
}

/** What `crew_send_task` answers with. */
export interface CrewTaskAccepted {
  id: string;
  task_id: string;
  agent_id: string;
  linked: boolean;
  replayed: boolean;
}

/** Interval or cron schedule of a trigger. */
export type CrewSchedule =
  | { type: 'interval'; every_ms: number }
  | { type: 'cron'; expr: string }
  | { type: 'unknown' };

/** One trigger binding. */
export interface CrewTrigger {
  id: string;
  name: string;
  agent_id: string;
  kind: string;
  secret_hash?: string | null;
  schedule?: CrewSchedule | null;
  prompt_template: string;
  enabled: boolean;
  concurrency: string;
  dir: string;
  task_kind: string;
  apply: boolean;
  model?: string | null;
  last_fired_at_ms?: number | null;
  next_due_at_ms?: number | null;
  last_error?: string | null;
  fire_count: number;
  skipped_count: number;
  created_at_ms: number;
  updated_at_ms: number;
}

/** `{trigger, secret?}` - the secret is shown once by the server. */
export interface CrewTriggerEnvelope {
  trigger: CrewTrigger | null;
  secret?: string | null;
}

/** Result of firing a trigger. */
export interface CrewFireResult {
  trigger: string;
  disposition: string;
  task_id?: string | null;
  reason?: string | null;
  [key: string]: unknown;
}

/** One event from an agent's live stream. */
export interface CrewEvent {
  agent_id?: string | null;
  task_id?: string | null;
  global_seq?: number | null;
  seq?: number | null;
  kind: string;
  message: string;
  at_ms: number;
}

/** Connection state of the agent event stream. */
export type CrewStreamState =
  | { state: 'connecting'; agent_id: string }
  | { state: 'open'; agent_id: string }
  | { state: 'error'; agent_id: string; error: CrewErrorPayload }
  | { state: 'closed'; agent_id: string };

/** Payload of `haru:crew-event`. */
export interface CrewEventPayload {
  agent_id: string;
  event: CrewEvent;
}

/** Settings as the crew window may see them: never the token itself. */
export interface CrewSettingsInfo {
  base_url: string;
  has_token: boolean;
  configured: boolean;
}

/** Reachability answer from `crew_check`. */
export interface CrewServerStatus {
  configured: boolean;
  reachable: boolean;
  agent_count: number;
}

/** Inputs for the create/patch commands. */
export interface CrewAgentDraft {
  name: string;
  description?: string;
  provider?: string;
  model?: string;
  system_prompt?: string;
  cwd?: string;
}

export interface CrewAgentPatch {
  name?: string;
  description?: string;
  provider?: string;
  model?: string;
  system_prompt?: string;
  cwd?: string;
  status?: string;
}

export interface CrewTaskDraft {
  prompt: string;
  kind?: string;
  dir?: string;
  apply?: boolean;
}

export interface CrewTriggerDraft {
  agent_id: string;
  kind: string;
  name?: string;
  prompt_template?: string;
  dir?: string;
  schedule?: CrewSchedule;
  concurrency?: string;
  enabled?: boolean;
  task_kind?: string;
}

export interface CrewTriggerPatch {
  enabled?: boolean;
  prompt_template?: string;
  schedule?: CrewSchedule;
  concurrency?: string;
  name?: string;
}

/** The serialized Rust `CrewError`. */
export interface CrewErrorPayload {
  kind: string;
  message: string;
  code?: string;
  status?: number;
}

export const CREW_ERROR_KINDS = [
  'not_configured',
  'unauthorized',
  'forbidden',
  'not_found',
  'conflict',
  'unreachable',
  'server',
  'decode',
  'local',
] as const;

export type CrewErrorKind = (typeof CREW_ERROR_KINDS)[number] | 'unknown';

/**
 * One normalized failure for the UI.
 *
 * `kind` drives the state block (configure / retry / show the server's
 * message), `message` is the sentence to show, and `retryable` mirrors the
 * Rust rule. The token can never be in here: Rust redacts it before sending.
 */
export class CrewError extends Error {
  readonly kind: CrewErrorKind;
  readonly code?: string;
  readonly status?: number;

  constructor(payload: CrewErrorPayload) {
    super(payload.message);
    this.name = 'CrewError';
    this.kind = (CREW_ERROR_KINDS as readonly string[]).includes(payload.kind)
      ? (payload.kind as CrewErrorKind)
      : 'unknown';
    this.code = payload.code;
    this.status = payload.status;
  }

  get retryable(): boolean {
    if (this.kind === 'unreachable') return true;
    if (this.kind === 'server') return (this.status ?? 0) >= 500;
    return false;
  }

  get needsConfiguration(): boolean {
    return this.kind === 'not_configured' || this.kind === 'unauthorized';
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null;
}

/** Turn anything a failed `invoke` rejects with into a `CrewError`. */
export function toCrewError(cause: unknown): CrewError {
  if (cause instanceof CrewError) return cause;
  if (isRecord(cause) && typeof cause.kind === 'string' && typeof cause.message === 'string') {
    return new CrewError({
      kind: cause.kind,
      message: cause.message,
      code: typeof cause.code === 'string' ? cause.code : undefined,
      status: typeof cause.status === 'number' ? cause.status : undefined,
    });
  }
  if (cause instanceof Error) {
    return new CrewError({ kind: 'unknown', message: cause.message });
  }
  const message =
    typeof cause === 'string' && cause.trim()
      ? cause
      : 'Crew could not complete the request.';
  return new CrewError({ kind: 'unknown', message });
}

/** True when a task is still running (drives the running indicator). */
export function isLiveTask(task: CrewTask): boolean {
  return ['queued', 'running', 'pending', 'starting'].includes(task.status.trim().toLowerCase());
}

/** Human schedule line for a trigger ("every 15m", "cron 0 9 * * 1-5"). */
export function triggerScheduleLabel(trigger: CrewTrigger): string {
  const schedule = trigger.schedule;
  if (!schedule) return '';
  if (schedule.type === 'interval' && schedule.every_ms > 0) {
    const ms = schedule.every_ms;
    if (ms % 3_600_000 === 0) return `every ${ms / 3_600_000}h`;
    if (ms % 60_000 === 0) return `every ${ms / 60_000}m`;
    if (ms % 1_000 === 0) return `every ${ms / 1_000}s`;
    return `every ${ms}ms`;
  }
  if (schedule.type === 'cron' && schedule.expr.trim()) return `cron ${schedule.expr.trim()}`;
  return '';
}
