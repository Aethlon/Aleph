import { describe, expect, it } from 'vitest';
import { contextBriefing, formatTokens } from '../contextBriefing';
import type { HarnessContextReport } from '../../../lib/api/harness';

function report(overrides: Partial<HarnessContextReport> = {}): HarnessContextReport {
  return {
    session_id: 's1',
    thread_id: 't1',
    status: 'running',
    mode: 'build',
    turns_used: 4,
    current_stage: 'verify',
    model: 'deepseek-v4.1-flash',
    provider: 'opencode-go',
    context_window: 400_000,
    context_window_estimated: false,
    usage_basis: 'provider',
    last_prompt_tokens: 131_000,
    last_completion_tokens: 6_204,
    last_total_tokens: 137_204,
    last_cached_tokens: 78_600,
    cache_hit_pct: 60,
    cumulative_tokens: 780_000,
    estimated_context_tokens: 131_000,
    context_usage_pct: 32.8,
    base_prompt_tokens_est: 4_100,
    tool_count: 20,
    static_tool_count: 19,
    deferred_tool_count: 28,
    loaded_deferred_count: 1,
    tool_schema_tokens_est: 1_900,
    history_tail_messages: 12,
    history_tail_tokens_est: 9_300,
    history_tail_is_partial: true,
    note: 'provider usage is the full prompt',
    ...overrides,
  };
}

describe('contextBriefing', () => {
  it('reports the prompt, the run model, the window and the percentage', () => {
    const text = contextBriefing(report());
    expect(text).toContain('Context 32.8% · 131.0k / 400.0k tokens');
    expect(text).toContain('Last prompt 131.0k · reply 6.2k · cache 60% · cumulative 780.0k');
    expect(text).toContain('tools 20 (~1.9k; 19 static + 28 deferred, 1 loaded)');
    expect(text).toContain('history tail 12 msgs (~9.3k)');
    expect(text).toContain('deepseek-v4.1-flash · running · build · 4 turn(s) · verify');
  });

  it('names the estimate basis when no provider usage exists yet', () => {
    const text = contextBriefing(
      report({
        usage_basis: 'estimate',
        last_prompt_tokens: 0,
        last_completion_tokens: 0,
        last_total_tokens: 0,
        estimated_context_tokens: 2_400,
        context_usage_pct: 0.6,
      }),
    );
    expect(text).toContain('no provider usage yet (estimates)');
    expect(text).not.toContain('Last prompt');
    expect(text).toContain('Context 0.6% · 2.4k / 400.0k tokens');
  });

  it('omits the cache share when the provider reports none', () => {
    const text = contextBriefing(report({ cache_hit_pct: null, last_cached_tokens: 0 }));
    expect(text).not.toContain('cache ');
  });

  it('omits the window and percentage when they are unknown', () => {
    const text = contextBriefing(report({ context_window: 0, context_usage_pct: null }));
    expect(text.split('\n')[0]).toBe('Context · 131.0k tokens');
  });

  it('marks a fallback window as estimated', () => {
    expect(contextBriefing(report({ context_window_estimated: true }))).toContain('/ ~400.0k tokens');
  });

  it('formats token counts compactly', () => {
    expect(formatTokens(0)).toBe('0');
    expect(formatTokens(999)).toBe('999');
    expect(formatTokens(1_000)).toBe('1.0k');
    expect(formatTokens(1_234_567)).toBe('1.23M');
  });
});
