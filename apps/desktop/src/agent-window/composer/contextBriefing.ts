import type { HarnessContextReport } from '../../lib/api/harness';

/** Compact token count for the /context note. */
export function formatTokens(value: number): string {
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(2)}M`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(1)}k`;
  return String(value);
}

/**
 * The `/context` note. It names the basis of the total so a provider-reported
 * number is never mistaken for the character estimate (and vice versa).
 */
export function contextBriefing(report: HarnessContextReport): string {
  const window = report.context_window
    ? ` / ${report.context_window_estimated ? '~' : ''}${formatTokens(report.context_window)}`
    : '';
  const pct = report.context_usage_pct === null ? '' : ` ${report.context_usage_pct}%`;
  const cache = report.cache_hit_pct === null ? '' : ` · cache ${report.cache_hit_pct}%`;
  const lines = [
    `Context${pct} · ${formatTokens(report.estimated_context_tokens)}${window} tokens`,
    report.usage_basis === 'provider'
      ? `Last prompt ${formatTokens(report.last_prompt_tokens)} · reply ${formatTokens(report.last_completion_tokens)}${cache} · cumulative ${formatTokens(report.cumulative_tokens)}`
      : `Cumulative ${formatTokens(report.cumulative_tokens)} · no provider usage yet (estimates)`,
    `Base prompt ~${formatTokens(report.base_prompt_tokens_est)} · tools ${report.tool_count} (~${formatTokens(report.tool_schema_tokens_est)}; ${report.static_tool_count} static + ${report.deferred_tool_count} deferred, ${report.loaded_deferred_count} loaded) · history tail ${report.history_tail_messages} msgs (~${formatTokens(report.history_tail_tokens_est)})`,
    [report.model, report.status, report.mode, `${report.turns_used} turn(s)`, report.current_stage]
      .filter(Boolean).join(' · '),
  ];
  return lines.join('\n');
}
