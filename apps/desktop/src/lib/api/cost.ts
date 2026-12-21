// Cost & token budget - typed wrappers over the five Rust commands in
// `backend/src/cost/mod.rs` (`lib.rs:2143-2147`), plus the pure selectors the
// cost panel renders. Nothing in `frontend/` referenced these five commands
// before this file: the backend has been recording every LLM turn into
// `context_usage_log` since it landed, and nothing ever read it back.
//
// Backend contract, verified against `backend/src/cost/mod.rs`:
//
//   get_cost_summary       (app_handle, dir, session_id: Option<String>)
//       -> CostSummary - session slice when `session_id` is Some, otherwise
//                          the daily slice (started_at >= start of UTC day).
//   get_cost_daily_summary (app_handle, dir) -> CostSummary
//   get_budget_status      (app_handle, dir, scope: String) -> BudgetStatus
//   set_cost_budget        (app_handle, dir, scope, max_cost_usd, max_tokens:
//                          Option<usize>, alert_threshold_pct: Option<f64>)
//                          -> ()   — `alert_threshold_pct` defaults to 80.0
//   get_context_usage_log  (app_handle, dir, session_id: Option<String>,
//                          limit: Option<usize>, offset: Option<usize>)
//                          -> Vec<ContextUsageLogEntry>  — newest first
//
// Three honest caveats the selectors below encode rather than hide:
//
//   1. `CostSummary.total_tokens` is `SUM(input_tokens + output_tokens)` — the
//      cached and reasoning counts are reported *alongside*, not inside, it. We
//      therefore never subtract cached from input; they are separate columns.
//   2. `CostManager::check_budget` (cost/mod.rs:123) aggregates the WHOLE
//      `context_usage_log` table. It does not filter by scope, project, or day,
//      so a scope's "spent" is lifetime spend for this database, and every
//      scope reports the same number. The panel says so out loud.
//   3. With no budget row, `check_budget` short-circuits to `remaining_usd:
//      f64::MAX` / `remaining_tokens: usize::MAX` (cost/mod.rs:110-116). Those
//      serialize to ~1.8e308 / ~1.8e19, which JSON.parse happily hands back as a
//      finite number - hence `hasCostBudget()` rather than a truthiness check.
import { invoke } from '../transport';

// -- DTOs (serde field names; the backend does not rename) --------------------

export interface CostSummary {
  total_cost_usd: number;
  /** `SUM(input_tokens + output_tokens)`. Cached/reasoning are extra. */
  total_tokens: number;
  input_tokens: number;
  output_tokens: number;
  cached_tokens: number;
  message_count: number;
  avg_cost_per_message: number;
  tool_calls_count: number;
}

export interface BudgetStatus {
  within_budget: boolean;
  spent_usd: number;
  remaining_usd: number;
  spent_tokens: number;
  remaining_tokens: number;
  alert_triggered: boolean;
}

export interface ContextUsageLogEntry {
  id: number;
  session_id: string | null;
  message_index: number | null;
  system_tokens: number;
  dependency_map_tokens: number;
  symbol_sig_tokens: number;
  memory_tokens: number;
  file_content_tokens: number;
  conversation_tokens: number;
  input_tokens: number;
  output_tokens: number;
  cached_tokens: number;
  reasoning_tokens: number;
  cost_usd: number;
  model: string | null;
  provider: string | null;
  retrieval_ms: number;
  llm_ms: number;
  total_ms: number;
  tool_calls_count: number;
  tool_calls_cost_usd: number;
  answerability_score: number;
  quality_score: number;
  created_at: number;
}

// -- Commands ----------------------------------------------------------------

/**
 * Session slice when `sessionId` is given, otherwise the daily slice. The
 * backend takes the branch for you (cost/mod.rs:399) - this wrapper only
 * forwards the option.
 */
export async function getCostSummary(dir: string, sessionId?: string | null): Promise<CostSummary> {
  return invoke<CostSummary>('get_cost_summary', { dir, sessionId: sessionId ?? null });
}

/** Every row since the start of the current UTC day, all sessions. */
export async function getCostDailySummary(dir: string): Promise<CostSummary> {
  return invoke<CostSummary>('get_cost_daily_summary', { dir });
}

/**
 * Budget status for a free-form scope string (the backend only ever uses it as
 * an opaque key, `budget_{scope}`). See caveat 2 above about what "spent"
 * actually counts.
 */
export async function getBudgetStatus(dir: string, scope: string): Promise<BudgetStatus> {
  return invoke<BudgetStatus>('get_budget_status', { dir, scope });
}

export interface SetCostBudgetInput {
  dir: string;
  scope: string;
  maxCostUsd: number;
  /** Omit for a spend-only budget. */
  maxTokens?: number | null;
  /** Warning threshold, 0-100. The backend defaults to 80 when omitted. */
  alertThresholdPct?: number | null;
}

export async function setCostBudget(input: SetCostBudgetInput): Promise<void> {
  await invoke<void>('set_cost_budget', {
    dir: input.dir,
    scope: input.scope,
    maxCostUsd: input.maxCostUsd,
    maxTokens: input.maxTokens ?? null,
    alertThresholdPct: input.alertThresholdPct ?? null,
  });
}

export interface UsageLogQuery {
  /** Omit for all sessions. Note the backend currently ignores this filter
   *  (cost/mod.rs:381 `let _ = session_id;`) and returns the newest rows. */
  sessionId?: string | null;
  limit?: number;
  offset?: number;
}

export async function getContextUsageLog(
  dir: string,
  query: UsageLogQuery = {},
): Promise<ContextUsageLogEntry[]> {
  return invoke<ContextUsageLogEntry[]>('get_context_usage_log', {
    dir,
    sessionId: query.sessionId ?? null,
    limit: query.limit ?? null,
    offset: query.offset ?? null,
  });
}

// -- Sentinels ---------------------------------------------------------------

/** Anything at or above this is the backend's "no ceiling" `f64::MAX`. */
export const UNLIMITED_USD = 1e300;
/** ...and its `usize::MAX` sibling, which JSON.parse widens to ~1.8e19. */
export const UNLIMITED_TOKENS = 1e19;
/** Mirrors `alert_threshold_pct.unwrap_or(80.0)` in `set_cost_budget`. */
export const DEFAULT_ALERT_THRESHOLD_PCT = 80;

export function isUnlimitedUsd(value: number): boolean {
  return !Number.isFinite(value) || value >= UNLIMITED_USD;
}

export function isUnlimitedTokens(value: number): boolean {
  return !Number.isFinite(value) || value >= UNLIMITED_TOKENS;
}

/** False when the backend took the "no budget row" short-circuit. */
export function hasCostBudget(status: BudgetStatus): boolean {
  if (!status) return false;
  return !isUnlimitedUsd(status.remaining_usd) && !isUnlimitedTokens(status.remaining_tokens);
}

// -- Selectors (pure) --------------------------------------------------------

export type BudgetTone = 'none' | 'ok' | 'warn' | 'over';

/**
 * Fraction of the ceiling consumed, or null when there is no ceiling.
 * Computed as `spent / (spent + remaining)` rather than `spent / max`: the
 * backend clamps `remaining_usd` to 0 once the budget is blown, so the naive
 * ratio would report 340% and overflow a progress bar.
 */
export function budgetUsagePct(status: BudgetStatus): number | null {
  if (!hasCostBudget(status)) return null;
  const spent = Math.max(0, status.spent_usd);
  const remaining = Math.max(0, status.remaining_usd);
  const denominator = spent + remaining;
  if (denominator <= 0) return 0;
  return Math.min(1, spent / denominator);
}

export function budgetTone(
  status: BudgetStatus,
  alertThresholdPct: number = DEFAULT_ALERT_THRESHOLD_PCT,
): BudgetTone {
  if (!hasCostBudget(status)) return 'none';
  if (!status.within_budget || status.alert_triggered) return 'over';
  const pct = budgetUsagePct(status);
  if (pct !== null && pct * 100 >= alertThresholdPct) return 'warn';
  return 'ok';
}

export interface ModelUsage {
  key: string;
  model: string;
  provider: string;
  costUsd: number;
  totalTokens: number;
  entries: number;
}

export interface SessionUsage {
  /** null for a row with no session attribution. */
  sessionId: string | null;
  costUsd: number;
  totalTokens: number;
  toolCalls: number;
  entries: number;
  avgTotalMs: number;
}

export interface UsageTotals {
  entries: number;
  costUsd: number;
  inputTokens: number;
  outputTokens: number;
  cachedTokens: number;
  reasoningTokens: number;
  /** `input + output`, matching `CostSummary.total_tokens`. */
  totalTokens: number;
  toolCalls: number;
  toolCallsCostUsd: number;
  retrievalMs: number;
  llmMs: number;
  totalMs: number;
  avgCostPerMessage: number;
  avgTotalMs: number;
  /** Most expensive first. */
  models: ModelUsage[];
  /** Most expensive first; unattributed rows collapse into one `null` key. */
  sessions: SessionUsage[];
}

const num = (value: unknown): number =>
  typeof value === 'number' && Number.isFinite(value) ? value : 0;

/**
 * Fold usage-log rows into the totals the panel renders.
 *
 * This is the aggregation selector the cost panel is built on: one pure
 * function from "the rows the backend gave us" to "everything the UI shows",
 * so the arithmetic is testable without a Tauri runtime and cannot drift
 * between the summary line, the per-model table, and the per-session table.
 *
 * It is deliberately scoped to the rows it is handed. `get_context_usage_log`
 * is paginated, so a partial page aggregates to a partial total - callers
 * label it with the row count rather than pretending it is the project's all
 * time (that number is `getCostDailySummary`).
 */
export function aggregateUsage(entries: readonly ContextUsageLogEntry[]): UsageTotals {
  const rows = Array.isArray(entries) ? entries : [];
  const models = new Map<string, ModelUsage>();
  const sessions = new Map<string, SessionUsage>();

  let costUsd = 0;
  let inputTokens = 0;
  let outputTokens = 0;
  let cachedTokens = 0;
  let reasoningTokens = 0;
  let toolCalls = 0;
  let toolCallsCostUsd = 0;
  let retrievalMs = 0;
  let llmMs = 0;
  let totalMs = 0;

  for (const row of rows) {
    const rowCost = num(row?.cost_usd);
    const rowIn = num(row?.input_tokens);
    const rowOut = num(row?.output_tokens);
    const rowTotal = rowIn + rowOut;
    const rowTools = num(row?.tool_calls_count);
    const rowMs = num(row?.total_ms);

    costUsd += rowCost;
    inputTokens += rowIn;
    outputTokens += rowOut;
    cachedTokens += num(row?.cached_tokens);
    reasoningTokens += num(row?.reasoning_tokens);
    toolCalls += rowTools;
    toolCallsCostUsd += num(row?.tool_calls_cost_usd);
    retrievalMs += num(row?.retrieval_ms);
    llmMs += num(row?.llm_ms);
    totalMs += rowMs;

    // Composite keys use an explicit `\u0000` separator: a model or provider
    // name can contain a space, so a space would let two different rows collide
    // on one bucket. Written as an escape rather than a literal so the file
    // stays plain text.
    const modelKey = `${row?.model ?? 'unknown'}\u0000${row?.provider ?? 'unknown'}`;
    const model = models.get(modelKey) ?? {
      key: modelKey,
      model: row?.model ?? 'unknown',
      provider: row?.provider ?? 'unknown',
      costUsd: 0,
      totalTokens: 0,
      entries: 0,
    };
    model.costUsd += rowCost;
    model.totalTokens += rowTotal;
    model.entries += 1;
    models.set(modelKey, model);

    const sessionId = typeof row?.session_id === 'string' && row.session_id ? row.session_id : null;
    // Namespaced so a session genuinely called `unattributed` cannot collide
    // with the bucket that holds rows with no session at all.
    const sessionKey = sessionId === null ? ' unattributed' : `session ${sessionId}`;
    const session = sessions.get(sessionKey) ?? {
      sessionId,
      costUsd: 0,
      totalTokens: 0,
      toolCalls: 0,
      entries: 0,
      avgTotalMs: 0,
    };
    session.costUsd += rowCost;
    session.totalTokens += rowTotal;
    session.toolCalls += rowTools;
    session.entries += 1;
    session.avgTotalMs += rowMs;
    sessions.set(sessionKey, session);
  }

  const count = rows.length;
  return {
    entries: count,
    costUsd,
    inputTokens,
    outputTokens,
    cachedTokens,
    reasoningTokens,
    totalTokens: inputTokens + outputTokens,
    toolCalls,
    toolCallsCostUsd,
    retrievalMs,
    llmMs,
    totalMs,
    avgCostPerMessage: count > 0 ? costUsd / count : 0,
    avgTotalMs: count > 0 ? totalMs / count : 0,
    models: [...models.values()].sort((a, b) => b.costUsd - a.costUsd || a.key.localeCompare(b.key)),
    sessions: [...sessions.values()]
      .map((s) => ({ ...s, avgTotalMs: s.entries > 0 ? s.avgTotalMs / s.entries : 0 }))
      .sort((a, b) => b.costUsd - a.costUsd || String(a.sessionId).localeCompare(String(b.sessionId))),
  };
}

export interface CostReconciliation {
  /** Sum of the per-session summaries that were asked for. */
  attributedUsd: number;
  /** `daily - attributed`, floored at 0. Non-zero when the daily slice covers
   *  rows from sessions we did not (or could not) ask about. */
  unattributedUsd: number;
  /** True when the two agree to within a cent. */
  balanced: boolean;
}

/**
 * Reconcile the daily top-line against the per-session rows the panel shows.
 * The backend's daily query is `created_at >= start_of_day` across all sessions
 * while each session summary is lifetime-for-that-session, so a mismatch is
 * expected - not a bug to hide, and not something to render as if the panel
 * knows the full picture.
 */
export function reconcileCost(daily: CostSummary | null, sessions: readonly CostSummary[]): CostReconciliation {
  const dailyUsd = num(daily?.total_cost_usd);
  const attributedUsd = (sessions || []).reduce((sum, s) => sum + num(s?.total_cost_usd), 0);
  const unattributedUsd = Math.max(0, dailyUsd - attributedUsd);
  return {
    attributedUsd,
    unattributedUsd,
    balanced: Math.abs(dailyUsd - attributedUsd) < 0.005,
  };
}

// -- Formatting --------------------------------------------------------------

/** Sub-cent spend still needs four digits — `$0.0004` is not `$0.00`. */
export function formatUsd(value: number): string {
  if (!Number.isFinite(value)) return '—';
  const abs = Math.abs(value);
  if (abs === 0) return '$0.00';
  if (abs < 0.01) return `$${value.toFixed(4)}`;
  if (abs < 1000) return `$${value.toFixed(2)}`;
  return `$${value.toLocaleString('en-US', { maximumFractionDigits: 0 })}`;
}

export function formatTokens(value: number): string {
  if (!Number.isFinite(value)) return '—';
  const abs = Math.abs(value);
  if (abs >= 1e9) return `${(value / 1e9).toFixed(1)}B`;
  if (abs >= 1e6) return `${(value / 1e6).toFixed(1)}M`;
  if (abs >= 1e3) return `${(value / 1e3).toFixed(1)}K`;
  return String(Math.round(value));
}

export function formatMs(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return '—';
  if (value >= 60_000) return `${(value / 60_000).toFixed(1)}m`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(1)}s`;
  return `${Math.round(value)}ms`;
}
