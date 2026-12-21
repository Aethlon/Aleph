import { invoke } from '../transport';

export interface HarnessSession {
  session_id: string;
  thread_id?: string | null;
  /** Project root used for DB/memory/rail identity. */
  dir: string;
  /** Isolated checkout tools ran in, when the thread has one. */
  worktree?: string | null;
  worktree_branch?: string | null;
  /** Saved SSH profile used as this run's remote-tool target, when any. */
  remote_server_id?: string | null;
  status: string;
  mode: string;
  prompt: string;
  /** Provider/model the session actually resolved; delegated workers inherit it. */
  provider?: string | null;
  model?: string | null;
  turns_used: number;
  started_at_ms: number;
  current_stage: string;
  error?: string | null;
  last_summary?: string | null;
  task_seq?: number;
  continuity_summary?: string | null;
  plan_pending?: boolean;
  /** Stable id of the plan waiting at the gate, when one is pending. */
  pending_plan_id?: string | null;
  ended_at_ms?: number | null;
}

export interface HarnessTaskSection {
  task_seq: number;
  session_id: string;
  /** Durable thread this section belongs to; falls back to session_id. */
  thread_id?: string;
  dir?: string;
  /** Isolated checkout this run used, when any. */
  worktree?: string | null;
  worktree_branch?: string | null;
  /** Saved SSH profile this run used as its remote-tool target, when any. */
  remote_server_id?: string | null;
  goal: string;
  status: string;
  /** Why a failed run stopped; absent when the run did not fail. */
  error?: string | null;
  /** Plan-first run paused until the user approves the plan. */
  plan_pending?: boolean;
  /** Stable id of the plan waiting at the gate, when one is pending. */
  pending_plan_id?: string | null;
  current_stage?: string | null;
  started_at_ms: number;
  ended_at_ms: number | null;
  turns_used: number;
  summary?: string | null;
  continuity_summary?: string | null;
  files_changed: { path: string; action: string }[];
  messages: {
    seq: number;
    role: 'user' | 'assistant' | 'system';
    content: string;
    parts?: unknown;
    ts: number;
    usage?: {
      prompt_tokens?: number;
      completion_tokens?: number;
      total_tokens?: number;
    };
  }[];
}

export interface StartTaskOptions {
  dir: string;
  prompt: string;
  /** Durable conversation this run belongs to. */
  thread_id?: string;
  /** Isolated checkout the tools should run in. `dir` stays the project root. */
  worktree?: string;
  /**
   * Saved SSH profile id to use as this run's remote-tool target. The agent
   * still runs locally; the backend resolves the id against the project scope
   * and fails the start if the profile is gone. Never a host string.
   */
  remote_server_id?: string;
  mode?: string;
  /**
   * Which configured provider to run against.
   *
   * This has to be sent. The harness resolved a missing provider to `"openai"`
   * (`agent/run_loop.rs` `resolve_endpoint`), and nothing in the app ever set
   * `ai_provider`, so a user who configured Anthropic or DeepSeek in Settings
   * still got an OpenAI request carrying an Anthropic key - a 401 with nothing
   * in the UI explaining it. The provider is a property of the request, so the
   * request names it.
   */
  provider?: string;
  model?: string;
  endpoint_url?: string;
  api_key?: string;
  max_turns?: number;
  thinking_mode?: string;
  thinking_level?: string;
  skills?: string[];
  /** Files attached to the prompt. Images are also sent as vision parts. */
  attachments?: Array<{ path: string; media_type: string }>;
  /** Prior thread messages, oldest first, for a follow-up run. */
  history?: Array<{ role: string; content: string }>;
  /** Fresh-session model: every message = its own 100%-fresh-context session.
   * When another session for the project is running, the prompt is queued and
   * auto-starts when it finishes. */
  fresh?: boolean;
  /**
   * "Always approve plans": a newly pending plan is approved once without
   * asking. The backend still asks for destructive/security-sensitive plans
   * and never after a Stop.
   */
  auto_approve_plan?: boolean;
}

export interface HistoryMessage {
  session_id: string;
  started_at_ms: number;
  goal: string;
  seq: number;
  role: 'user' | 'assistant' | 'system';
  content: string;
  ts: number;
}

export interface StartHarnessOptions {
  dir: string;
  prompt: string;
  system_prompt?: string;
  history?: Array<{ role: string; content: string }>;
  model?: string;
  mode?: string;
}

/** Start a headless harness session. Returns the session id. */
export async function startHarnessSession(opts: StartHarnessOptions): Promise<string> {
  return invoke<string>('harness_start_session', { opts });
}

/** Immediate status of a steer request. Actual delivery is a later event. */
export interface SteerReceipt {
  status: 'queued' | 'undelivered';
  session_id: string;
  steer_id?: string;
  reason?: string;
}

/** Push a steering message into a running session. */
export async function harnessSendSteer(
  sessionId: string,
  message: string,
): Promise<SteerReceipt> {
  return invoke<SteerReceipt>('harness_send_steer', { sessionId, message });
}

/** Request an abort of a running session. */
export async function harnessAbort(sessionId: string): Promise<void> {
  return invoke<void>('harness_abort', { sessionId });
}

/** Full state of one session, or null when unknown. */
export async function harnessGetSession(sessionId: string): Promise<HarnessSession | null> {
  return invoke<HarnessSession | null>('harness_get_session', { sessionId });
}

/** All sessions, newest first. */
export async function harnessListSessions(): Promise<HarnessSession[]> {
  return invoke<HarnessSession[]>('harness_list_sessions');
}

/** Every persisted session, without the rail's recent-only window. */
export async function harnessListSessionsForCleanup(): Promise<HarnessSession[]> {
  return invoke<HarnessSession[]>('harness_list_sessions_for_cleanup');
}

export interface ThreadDeleteResult {
  deleted_runs: number;
  deleted_events: number;
  deleted_turn_items: number;
  removed_sessions: string[];
}

/**
 * Delete a thread's runs, transcript events, checkpoints and projections.
 * Its isolated worktree and any uncommitted work in it are preserved.
 */
export async function harnessThreadDelete(
  threadId: string,
  dir: string,
): Promise<ThreadDeleteResult> {
  return invoke<ThreadDeleteResult>('harness_thread_delete', { threadId, dir });
}

/** Start a fresh harness task. Returns the session id (or a `queued-*`
 * placeholder when the message is queued behind a running session). */
export async function harnessStartTask(opts: StartTaskOptions): Promise<string> {
  return invoke<string>('harness_start_task', { opts });
}

/** A data-URL thumbnail for an attached image, confined to the checkout. */
export async function harnessAttachmentPreview(dir: string, path: string): Promise<string> {
  return invoke<string>('harness_attachment_preview', { dir, path });
}

export interface ImportedAttachment {
  path: string;
  filename: string;
  media_type: string;
  size_bytes: number;
}

/** Store pasted clipboard bytes under `.haru/attachments`. */
export async function harnessAttachmentImportBytes(
  dir: string,
  filename: string,
  mediaType: string,
  dataBase64: string,
): Promise<ImportedAttachment> {
  return invoke<ImportedAttachment>('harness_attachment_import_bytes', {
    dir,
    filename,
    mediaType,
    dataBase64,
  });
}

/** Durable follow-ups waiting behind a live run. */
export interface HarnessQueuedTask {
  id: string;
  dir: string;
  thread_id?: string | null;
  prompt: string;
  queued_at_ms: number;
  /** Saved SSH profile the queued run will use for remote tools, if any. */
  remote_server_id?: string | null;
}

export async function harnessListQueue(dir?: string): Promise<HarnessQueuedTask[]> {
  return invoke<HarnessQueuedTask[]>('harness_list_queue', { dir: dir ?? null });
}

/** Remove a follow-up that has not started yet. Returns true when it existed. */
export async function harnessCancelQueued(id: string): Promise<boolean> {
  return invoke<boolean>('harness_cancel_queued', { id });
}

/** Flat, newest-first message history for a project (History tab data source). */
export async function harnessHistory(dir: string, limit?: number): Promise<HistoryMessage[]> {
  return invoke<HistoryMessage[]>('harness_history', { dir, limit });
}

export interface TurnState {
  seq: number;
  cursor: string;
  turns_used: number;
  total_tokens: number;
  files_changed: [string, string][];
  lessons: string[];
  history_tail: Array<{ role: string; content: string }>;
  ts: number;
}

/** Durable per-turn state snapshots for one session, oldest first. */
export async function harnessTurnStates(dir: string, sessionId: string, limit?: number): Promise<TurnState[]> {
  return invoke<TurnState[]>('harness_turn_states', { dir, sessionId, limit });
}

/**
 * `/context`: what occupies the model's window right now.
 *
 * `usage_basis: 'provider'` means the totals come from the provider's last
 * usage report; `'estimate'` means no turn has reported usage yet and the
 * numbers are the 4-chars-per-token heuristic.
 */
export interface HarnessContextReport {
  session_id: string;
  thread_id: string | null;
  status: string;
  mode: string;
  turns_used: number;
  current_stage: string;
  model: string | null;
  provider: string | null;
  context_window: number;
  context_window_estimated: boolean;
  usage_basis: 'provider' | 'estimate';
  last_prompt_tokens: number;
  last_completion_tokens: number;
  last_total_tokens: number;
  last_cached_tokens: number;
  cache_hit_pct: number | null;
  cumulative_tokens: number;
  estimated_context_tokens: number;
  context_usage_pct: number | null;
  base_prompt_tokens_est: number;
  tool_count: number;
  static_tool_count: number;
  deferred_tool_count: number;
  loaded_deferred_count: number;
  tool_schema_tokens_est: number;
  history_tail_messages: number;
  history_tail_tokens_est: number;
  history_tail_is_partial: boolean;
  note: string;
}

export async function harnessContextReport(
  dir: string,
  threadId?: string,
  model?: string,
  sessionId?: string,
  provider?: string,
): Promise<HarnessContextReport> {
  return invoke<HarnessContextReport>('harness_context_report', {
    dir,
    threadId: threadId ?? null,
    model: model ?? null,
    sessionId: sessionId ?? null,
    // Omitted unless supplied: older call sites keep the exact payload shape.
    ...(provider ? { provider } : {}),
  });
}

/** Every task section for a project directory, oldest first. */
export async function harnessProjectThread(dir: string, threadId?: string, sessionId?: string): Promise<HarnessTaskSection[]> {
  return invoke<HarnessTaskSection[]>('harness_project_thread', { dir, threadId, sessionId });
}

export interface HarnessRecoveryReport {
  resumed: Array<{ session_id: string; thread_id?: string | null; reason: string }>;
  interrupted: Array<{
    session_id: string;
    thread_id?: string | null;
    stage?: string;
    reason: string;
    /** Still resumable: surfaced again on the next launch until acted on. */
    retryable?: boolean;
    /** The run was paused at the plan gate; resuming re-offers the plan once. */
    plan_pending?: boolean;
    plan_id?: string | null;
  }>;
  /** Claims owned by another live instance (or still in their start grace). */
  deferred?: Array<{
    session_id: string;
    thread_id?: string | null;
    stage?: string;
    reason: string;
  }>;
}

/**
 * Recover provider-stage turns left running by a previous process.
 *
 * With `auto: true` (the launch-time call) this is scan-only: nothing is
 * started; provider-stage claims are settled `review` and returned in
 * `interrupted` (`retryable`) for an explicit Resume via
 * `harnessResumeInterruptedTurn`. Without `auto`, an explicit caller keeps
 * the legacy behaviour and provider-stage turns are resumed directly.
 */
export async function harnessRecoverTurns(dir: string, nowMs?: number, auto?: boolean): Promise<HarnessRecoveryReport> {
  return invoke<HarnessRecoveryReport>('harness_recover_turns', {
    dir,
    nowMs: nowMs ?? null,
    auto: auto ?? null,
  });
}

/**
 * Explicitly resume a turn that recovery marked `review` (a tools-stage run,
 * or a provider-stage run a launch scan settled for review). Explicitly
 * stopped runs and legacy ambiguous rows are refused by the backend.
 */
export async function harnessResumeInterruptedTurn(
  dir: string,
  sessionId: string,
): Promise<{ session_id: string; thread_id?: string | null; stage?: string; resumed: boolean }> {
  return invoke('harness_resume_interrupted_turn', { dir, sessionId });
}

/** Approve a paused plan-first task so it can continue executing. */
export async function harnessApprovePlan(sessionId: string): Promise<void> {
  return invoke<void>('harness_approve_plan', { sessionId });
}

/** Reject the paused plan; the caller starts a revised run. */
export async function harnessRejectPlan(sessionId: string): Promise<void> {
  return invoke<void>('harness_reject_plan', { sessionId });
}
