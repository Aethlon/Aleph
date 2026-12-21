/**
 * Reasoning is rendered only when the model actually provided it.
 *
 * Some models emit no reasoning at all, and some events carry an empty
 * `reasoning` string. Neither should produce a Thinking trace - the transcript
 * would claim the model reasoned when it did not. This helper is the single
 * gate: `null` means render nothing.
 */

export interface ReasoningTrace {
  text: string;
  /** Always true when a trace exists - reasoning is never synthesized. */
  provided: true;
}

export function reasoningFrom(raw: { reasoning?: unknown } | null | undefined): ReasoningTrace | null {
  const value = raw?.reasoning;
  if (typeof value !== 'string') return null;
  const text = value.trim();
  return text.length > 0 ? { text: value, provided: true } : null;
}
