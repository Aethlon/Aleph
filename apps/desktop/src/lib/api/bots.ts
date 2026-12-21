import { invoke } from '../transport';

export type BotPermissionLevel = 'ask' | 'edits' | 'auto' | 'full' | 'custom';

export const BOT_PERMISSION_LEVELS: readonly BotPermissionLevel[] = [
  'ask',
  'edits',
  'auto',
  'full',
  'custom',
];

/**
 * Persistent bot profiles.
 *
 * A bot is a saved persona with a fixed provider/model and a project directory.
 * It keeps one thread across runs (`thread_id` is created by the first run), so
 * the backend owns the lifecycle and this module is only the typed boundary.
 */
export interface BotFallbackModel {
  provider: string;
  model: string;
}

export interface BotThreadModel {
  bot_id: string;
  thread_id: string;
  provider: string | null;
  model: string | null;
  effort: string | null;
  variant: string | null;
  updated_at_ms: number;
}

export interface BotModelSelection {
  provider: string | null;
  model: string | null;
  effort?: string | null;
  variant?: string | null;
}

export interface BotProfile {
  id: string;
  name: string;
  persona: string;
  kind: string;
  provider: string | null;
  model: string | null;
  effort?: string | null;
  variant?: string | null;
  fallback_models?: BotFallbackModel[];
  dir: string;
  thread_id: string | null;
  max_turns: number | null;
  enabled: boolean;
  created_at_ms: number;
  updated_at_ms: number;
  last_run_at_ms: number | null;
  avatar: string;
  memory_enabled: boolean;
  memory_notes: string;
  permission_level: BotPermissionLevel;
  allowed_tools: string[];
  denied_tools: string[];
}

export interface BotCreateInput {
  name: string;
  persona: string;
  kind: string;
  provider: string | null;
  model: string | null;
  effort?: string | null;
  variant?: string | null;
  fallback_models?: BotFallbackModel[];
  dir: string;
  max_turns: number | null;
  avatar?: string;
  memory_enabled?: boolean;
  memory_notes?: string;
  permission_level?: BotPermissionLevel;
  allowed_tools?: string[];
  denied_tools?: string[];
}

/**
 * Partial update. `provider`, `model` and `max_turns` are sent as an explicit
 * `null` only when clearing them (the UI's "session default"); an omitted key
 * leaves the stored value untouched.
 */
export interface BotUpdatePatch {
  name?: string;
  persona?: string;
  kind?: string;
  provider?: string | null;
  model?: string | null;
  effort?: string | null;
  variant?: string | null;
  fallback_models?: BotFallbackModel[] | null;
  dir?: string;
  max_turns?: number | null;
  enabled?: boolean;
  avatar?: string;
  memory_enabled?: boolean;
  memory_notes?: string;
  permission_level?: BotPermissionLevel;
  allowed_tools?: string[];
  denied_tools?: string[];
}

/** Result of starting a run: the bot, its session and the thread it joins. */
export interface BotRunResult {
  bot_id: string;
  session_id: string;
  thread_id: string;
}

/** One durable run record for a crew member. */
export interface BotTask {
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
  prompt_tokens: number;
  completion_tokens: number;
  cost_usd: number;
  retry_of: string | null;
}

export function botList(): Promise<BotProfile[]> {
  return invoke('bot_list');
}

export function botCreate(input: BotCreateInput): Promise<BotProfile> {
  return invoke('bot_create', { input });
}

export function botUpdate(id: string, patch: BotUpdatePatch): Promise<BotProfile> {
  return invoke('bot_update', { id, patch });
}

export function botDelete(id: string): Promise<boolean> {
  return invoke('bot_delete', { id });
}

export function botThreadModel(
  botId: string,
  threadId: string,
): Promise<BotThreadModel | null> {
  return invoke('bot_thread_model_get', { botId, threadId });
}

export function botSetThreadModel(
  botId: string,
  threadId: string,
  model: BotModelSelection | null,
): Promise<BotThreadModel | null> {
  return invoke('bot_thread_model_set', { botId, threadId, model });
}

export function botRun(id: string, task: string): Promise<BotRunResult> {
  return invoke('bot_run', { id, task });
}

export function botTasks(botId?: string): Promise<BotTask[]> {
  return invoke('bot_tasks', { botId });
}

export function botCancelTask(taskId: string): Promise<boolean> {
  return invoke('bot_cancel_task', { taskId });
}

export function botRetryTask(taskId: string): Promise<BotRunResult> {
  return invoke('bot_retry_task', { taskId });
}

export function botTaskStatus(taskId: string): Promise<BotTask> {
  return invoke('bot_task_status', { taskId });
}

// -- Crew memory -------------------------------------------------------------

export interface CrewMemoryFact {
  id: string;
  bot_id: string;
  key: string;
  value: string;
  source: string;
  provenance: string;
  confidence: number;
  scope?: string;
  verified: boolean;
  created_at_ms: number;
  updated_at_ms?: number;
}

export interface CrewMemoryRememberInput {
  botId: string;
  key: string;
  value: string;
  source?: string;
  confidence?: number;
}

export interface CrewMemoryJournalEntry {
  id: string;
  bot_id: string;
  op: string;
  fact_id?: string | null;
  before_json?: string | null;
  after_json?: string | null;
  reason?: string | null;
  source?: string | null;
  created_at_ms: number;
}

export function crewMemoryList(botId: string): Promise<CrewMemoryFact[]> {
  return invoke('crew_memory_list', { botId });
}

export function crewMemoryRemember(input: CrewMemoryRememberInput): Promise<CrewMemoryFact> {
  return invoke('crew_memory_remember', {
    botId: input.botId,
    key: input.key,
    value: input.value,
    source: input.source ?? 'user',
    confidence: input.confidence ?? 1,
  });
}

export function crewMemoryForget(botId: string, keyOrId: string): Promise<boolean> {
  return invoke('crew_memory_forget', { botId, keyOrId });
}

export function crewMemoryRecall(
  botId: string,
  query: string,
  limit = 10,
): Promise<CrewMemoryFact[]> {
  return invoke('crew_memory_recall', { botId, query, limit });
}

export function crewMemoryJournal(
  botId: string,
  limit = 50,
): Promise<CrewMemoryJournalEntry[]> {
  return invoke('crew_memory_journal', { botId, limit });
}

export function crewMemoryUndo(journalId: string): Promise<boolean> {
  return invoke('crew_memory_undo', { journalId });
}

// -- Crew audit and diagnostics ---------------------------------------------

export interface CrewAuditEntry {
  id: string;
  bot_id: string;
  session_id?: string | null;
  thread_id?: string | null;
  action: string;
  tool?: string | null;
  decision: string;
  reason?: string | null;
  args_digest?: string | null;
  created_at_ms: number;
}

export interface CrewDiagnosticIssue {
  severity?: string | null;
  level?: string | null;
  code?: string | null;
  message?: string | null;
  detail?: string | null;
}

export interface CrewDiagnostics {
  bot_id?: string;
  name?: string;
  enabled?: boolean;
  dir?: string;
  dir_exists?: boolean;
  provider?: string | null;
  model?: string | null;
  provider_available?: boolean | null;
  provider_status?: string;
  tasks_total?: number;
  tasks_running?: number;
  tasks_failed?: number;
  task_failure_rate?: number;
  last_task_error?: string | null;
  last_run_at_ms?: number | null;
  memory_enabled?: boolean;
  memory_count?: number;
  audit_count?: number;
  audit_last_blocked_at_ms?: number | null;
  audit_last_blocked_reason?: string | null;
  permission_level?: string;
  allowed_tools_count?: number;
  denied_tools_count?: number;
  issues?: Array<CrewDiagnosticIssue | string>;
  summary?: string | null;
  ok?: boolean;
  healthy?: boolean;
  [key: string]: unknown;
}

export function crewAuditList(
  botId: string,
  limit = 50,
): Promise<CrewAuditEntry[]> {
  return invoke('crew_audit_list', { botId, limit });
}

export function crewDiagnostics(botId: string): Promise<CrewDiagnostics> {
  return invoke('crew_diagnostics', { botId });
}
