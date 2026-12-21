/**
 * The cost aggregation selector.
 *
 * `aggregateUsage` is the single fold behind every number the cost panel shows,
 * so its arithmetic is asserted here directly: the `input + output` convention
 * the backend uses, the model/session splits, the ordering, and the two
 * sentinel values the backend emits when no budget exists.
 */
import { describe, it, expect } from 'vitest';
import {
  aggregateUsage,
  budgetTone,
  budgetUsagePct,
  formatMs,
  formatTokens,
  formatUsd,
  hasCostBudget,
  reconcileCost,
  UNLIMITED_TOKENS,
  UNLIMITED_USD,
  type BudgetStatus,
  type ContextUsageLogEntry,
  type CostSummary,
} from '../../../lib/api/cost';

function entry(over: Partial<ContextUsageLogEntry> = {}): ContextUsageLogEntry {
  return {
    id: 1,
    session_id: 'sess-a',
    message_index: 0,
    system_tokens: 0,
    dependency_map_tokens: 0,
    symbol_sig_tokens: 0,
    memory_tokens: 0,
    file_content_tokens: 0,
    conversation_tokens: 0,
    input_tokens: 100,
    output_tokens: 50,
    cached_tokens: 10,
    reasoning_tokens: 5,
    cost_usd: 0.25,
    model: 'claude',
    provider: 'anthropic',
    retrieval_ms: 20,
    llm_ms: 80,
    total_ms: 100,
    tool_calls_count: 2,
    tool_calls_cost_usd: 0.01,
    answerability_score: 0.5,
    quality_score: 0.5,
    created_at: 1_700_000_000,
    ...over,
  };
}

describe('aggregateUsage', () => {
  it('returns zeroed totals for an empty log instead of NaN', () => {
    const totals = aggregateUsage([]);
    expect(totals.entries).toBe(0);
    expect(totals.costUsd).toBe(0);
    expect(totals.totalTokens).toBe(0);
    expect(totals.avgCostPerMessage).toBe(0);
    expect(totals.avgTotalMs).toBe(0);
    expect(totals.models).toEqual([]);
    expect(totals.sessions).toEqual([]);
  });

  it('sums cost, tokens, tool calls, and latency across rows', () => {
    const totals = aggregateUsage([
      entry({ id: 1 }),
      entry({ id: 2, cost_usd: 0.75, input_tokens: 200, output_tokens: 100, total_ms: 300, tool_calls_count: 4 }),
    ]);
    expect(totals.entries).toBe(2);
    expect(totals.costUsd).toBeCloseTo(1.0, 10);
    expect(totals.inputTokens).toBe(300);
    expect(totals.outputTokens).toBe(150);
    expect(totals.totalTokens).toBe(450);
    expect(totals.toolCalls).toBe(6);
    expect(totals.toolCallsCostUsd).toBeCloseTo(0.02, 10);
    expect(totals.totalMs).toBe(400);
    expect(totals.avgCostPerMessage).toBeCloseTo(0.5, 10);
    expect(totals.avgTotalMs).toBeCloseTo(200, 10);
  });

  it('counts totalTokens as input + output, never minus cached or reasoning', () => {
    // CostSummary.total_tokens is `SUM(input_tokens + output_tokens)`
    // (cost/mod.rs:161). Cached and reasoning are reported alongside, so
    // subtracting them would silently under-report the billed total.
    const totals = aggregateUsage([entry({ input_tokens: 1000, output_tokens: 0, cached_tokens: 900, reasoning_tokens: 400 })]);
    expect(totals.totalTokens).toBe(1000);
    expect(totals.cachedTokens).toBe(900);
    expect(totals.reasoningTokens).toBe(400);
  });

  it('groups by model and provider together, most expensive first', () => {
    const totals = aggregateUsage([
      entry({ id: 1, model: 'small', provider: 'p', cost_usd: 0.1 }),
      entry({ id: 2, model: 'big', provider: 'p', cost_usd: 0.9 }),
      entry({ id: 3, model: 'big', provider: 'p', cost_usd: 0.5 }),
    ]);
    expect(totals.models.map((m) => m.model)).toEqual(['big', 'small']);
    expect(totals.models[0]).toMatchObject({ provider: 'p', entries: 2, costUsd: 1.4, totalTokens: 300 });
  });

  it('keys a model on provider as well as name', () => {
    const totals = aggregateUsage([
      entry({ id: 1, model: 'sonnet', provider: 'anthropic' }),
      entry({ id: 2, model: 'sonnet', provider: 'bedrock' }),
    ]);
    expect(totals.models).toHaveLength(2);
    expect(totals.models.map((m) => m.provider).sort()).toEqual(['anthropic', 'bedrock']);
  });

  it('collapses rows with no session into one unattributed bucket', () => {
    const totals = aggregateUsage([
      entry({ id: 1, session_id: 'a', cost_usd: 0.2 }),
      entry({ id: 2, session_id: null, cost_usd: 0.4 }),
      entry({ id: 3, session_id: '', cost_usd: 0.1 }),
    ]);
    expect(totals.sessions).toHaveLength(2);
    const unattributed = totals.sessions.find((s) => s.sessionId === null);
    expect(unattributed).toMatchObject({ entries: 2, costUsd: 0.5 });
  });

  it('orders sessions by spend and reports mean latency per session', () => {
    const totals = aggregateUsage([
      entry({ id: 1, session_id: 'cheap', cost_usd: 0.1, total_ms: 100 }),
      entry({ id: 2, session_id: 'rich', cost_usd: 0.9, total_ms: 300 }),
      entry({ id: 3, session_id: 'rich', cost_usd: 0.9, total_ms: 500 }),
    ]);
    expect(totals.sessions.map((s) => s.sessionId)).toEqual(['rich', 'cheap']);
    expect(totals.sessions[0].avgTotalMs).toBe(400);
  });

  it('tolerates a malformed row rather than producing NaN in the header', () => {
    const totals = aggregateUsage([entry({ id: 1 }), { id: 2 } as ContextUsageLogEntry]);
    expect(Number.isFinite(totals.costUsd)).toBe(true);
    expect(Number.isFinite(totals.totalTokens)).toBe(true);
    expect(totals.models.some((m) => m.model === 'unknown')).toBe(true);
  });
});

describe('budget selectors', () => {
  const limited = (over: Partial<BudgetStatus> = {}): BudgetStatus => ({
    within_budget: true,
    spent_usd: 5,
    remaining_usd: 15,
    spent_tokens: 1000,
    remaining_tokens: 3000,
    alert_triggered: false,
    ...over,
  });

  // The backend's "no budget row" short-circuit (cost/mod.rs:110-116) serialises
  // f64::MAX / usize::MAX. JSON.parse hands both back as finite numbers, so a
  // truthiness check would render an infinite bar instead of "no ceiling".
  //
  // `SERIALISED_TOKENS_MAX` is the nearest double to `usize::MAX` — which is
  // exactly what `JSON.parse` produces for the wire value 18446744073709551615.
  // Writing the integer literal directly would be a different number than the
  // one the app ever sees, so the round-tripped value is used instead.
  const SERIALISED_TOKENS_MAX = 18446744073709552000;
  const unlimited: BudgetStatus = {
    within_budget: true,
    spent_usd: 0,
    remaining_usd: 1.7976931348623157e308,
    spent_tokens: 0,
    remaining_tokens: SERIALISED_TOKENS_MAX,
    alert_triggered: false,
  };

  it('detects the backend sentinel as "no budget configured"', () => {
    expect(hasCostBudget(unlimited)).toBe(false);
    expect(hasCostBudget(limited())).toBe(true);
    expect(budgetUsagePct(unlimited)).toBeNull();
    expect(budgetTone(unlimited)).toBe('none');
  });

  it('recognises the sentinels at their serialised magnitudes', () => {
    expect(UNLIMITED_USD).toBeLessThan(1.7976931348623157e308);
    expect(UNLIMITED_TOKENS).toBeLessThan(SERIALISED_TOKENS_MAX);
  });

  it('reports spent / ceiling, not spent / spent+remaining blowing past 100', () => {
    expect(budgetUsagePct(limited())).toBeCloseTo(0.25, 10);
    // remaining is clamped to 0 once the budget is gone, so the naive ratio
    // would be spent/0.
    const blown = limited({ within_budget: false, spent_usd: 20, remaining_usd: 0, alert_triggered: true });
    expect(budgetUsagePct(blown)).toBe(1);
  });

  it('bands ok / warn / over, honouring a custom threshold', () => {
    expect(budgetTone(limited())).toBe('ok');
    expect(budgetTone(limited({ spent_usd: 8, remaining_usd: 2 }))).toBe('warn');
    expect(budgetTone(limited({ spent_usd: 8, remaining_usd: 2 }), 90)).toBe('ok');
    expect(budgetTone(limited({ within_budget: false, alert_triggered: true }))).toBe('over');
  });
});

describe('reconcileCost', () => {
  const summary = (usd: number): CostSummary => ({
    total_cost_usd: usd,
    total_tokens: 0,
    input_tokens: 0,
    output_tokens: 0,
    cached_tokens: 0,
    message_count: 0,
    avg_cost_per_message: 0,
    tool_calls_count: 0,
  });

  it('reports the gap between the daily total and the listed sessions', () => {
    const result = reconcileCost(summary(10), [summary(4), summary(3)]);
    expect(result.attributedUsd).toBeCloseTo(7, 10);
    expect(result.unattributedUsd).toBeCloseTo(3, 10);
    expect(result.balanced).toBe(false);
  });

  it('is balanced when the slices add up', () => {
    const result = reconcileCost(summary(7), [summary(4), summary(3)]);
    expect(result.balanced).toBe(true);
    expect(result.unattributedUsd).toBe(0);
  });

  it('never reports a negative gap when the slices over-cover the day', () => {
    const result = reconcileCost(summary(5), [summary(9)]);
    expect(result.unattributedUsd).toBe(0);
    expect(result.balanced).toBe(false);
  });
});

describe('formatting', () => {
  it('keeps sub-cent spend visible instead of rounding it to $0.00', () => {
    expect(formatUsd(0)).toBe('$0.00');
    expect(formatUsd(0.0004)).toBe('$0.0004');
    expect(formatUsd(1.5)).toBe('$1.50');
    expect(formatUsd(2500)).toBe('$2,500');
    expect(formatUsd(Number.NaN)).toBe('—');
  });

  it('abbreviates tokens and latency', () => {
    expect(formatTokens(950)).toBe('950');
    expect(formatTokens(12_345)).toBe('12.3K');
    expect(formatTokens(4_500_000)).toBe('4.5M');
    expect(formatTokens(3_200_000_000)).toBe('3.2B');
    expect(formatMs(0)).toBe('—');
    expect(formatMs(450)).toBe('450ms');
    expect(formatMs(1_600)).toBe('1.6s');
    expect(formatMs(120_000)).toBe('2.0m');
  });
});
