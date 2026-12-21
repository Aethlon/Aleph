import type { JsonValue, RuntimeEventGroup, RuntimeEventView } from '../events/types';

/** Most source names shown before the row folds the rest into `+N more`. */
export const MAX_SOURCE_NAMES = 3;

/** `core/codemode, AGENTS.md +2 more` - one bounded list, never raw JSON. */
export function compactSources(sources: readonly string[], max = MAX_SOURCE_NAMES): string {
  const unique = [...new Set(sources.map((source) => source.trim()).filter(Boolean))];
  if (unique.length <= max) return unique.join(', ');
  return `${unique.slice(0, max).join(', ')} +${unique.length - max} more`;
}

const RECOVERY_LABELS: Record<string, string> = {
  provider: 'retrying model request',
  waiting: 'waiting for model',
  streaming: 'receiving model response',
  stall: 'provider stalled; retrying',
  context: 'reducing context',
  truncated: 'continuing truncated turn',
  empty_turn: 'continuing after empty turn',
  goal: 'checking goal',
  checking: 'checking changes',
  repair: 'repairing failed checks',
  loop: 'breaking a loop',
  resumed: 'continuing after restart',
};

/** The quiet sentence for a recovery event; `resumed` is the restart line. */
export function recoverySummary(event: RuntimeEventView): string {
  const recovery = event.recovery;
  if (!recovery) return event.summary;
  if (recovery.phase === 'resumed') return 'Continuing after restart';
  if (recovery.phase === 'reconciled') {
    return `reconciled${recovery.outcome ? ` · ${recovery.outcome}` : ''}`;
  }
  if (recovery.phase === 'abandoned') return 'abandoned';
  if (recovery.phase === 'failed') return 'failed';
  const kind = recovery.kind
    ? RECOVERY_LABELS[recovery.kind] ?? recovery.kind.replace(/[._-]+/g, ' ')
    : 'interrupted';
  const attempt =
    recovery.attempt !== undefined
      ? `attempt ${recovery.attempt}${recovery.maxAttempts ? `/${recovery.maxAttempts}` : ''}`
      : '';
  return [kind, attempt].filter(Boolean).join(' · ');
}

/** Retry deadline carried in the event payload, when the kernel sent one. */
export function recoveryWaitUntil(event: RuntimeEventView): number | undefined {
  const payload: JsonValue = event.payload;
  if (!payload || typeof payload !== 'object' || Array.isArray(payload)) return undefined;
  const record = payload as Record<string, JsonValue>;
  const wait = record.wait_seconds;
  const stamp = record.timestamp ?? record.ts ?? record.__haru_ts;
  if (typeof wait !== 'number' || typeof stamp !== 'number') return undefined;
  return stamp + wait * 1000;
}

/** Source names of an instruction revision, bounded for the one-line row. */
export function instructionSourceSummary(event: RuntimeEventView): string {
  const instruction = event.instruction;
  if (!instruction) return '';
  return compactSources([
    ...instruction.changed.map((change) => change.source),
    ...instruction.removed.map((source) => `-${source}`),
  ]);
}

/**
 * What a collapsed runtime row says: a short label and one muted detail.
 * Details (scope, time, payload) stay behind the expansion.
 */
export function runtimeRowText(group: RuntimeEventGroup): { label: string; summary: string } {
  const event = group.events[group.events.length - 1];
  if (!event) return { label: group.label, summary: '' };
  if (event.recovery) return { label: 'Recovery', summary: recoverySummary(event) };
  if (event.kind === 'context.compiled' && event.instruction) {
    return {
      label: 'Instructions updated',
      summary: instructionSourceSummary(event),
    };
  }
  if (event.namespace === 'gateway') {
    const payload =
      event.payload && typeof event.payload === 'object' && !Array.isArray(event.payload)
        ? (event.payload as Record<string, JsonValue>)
        : {};
    const attempt = typeof payload.attempt === 'number' ? payload.attempt : undefined;
    const max = typeof payload.max_attempts === 'number' ? payload.max_attempts : undefined;
    const model = typeof payload.model === 'string' ? payload.model : '';
    return {
      label: 'Model',
      summary: [
        `request ${event.status}`,
        attempt !== undefined ? `attempt ${attempt}${max ? `/${max}` : ''}` : '',
        model,
      ]
        .filter(Boolean)
        .join(' · '),
    };
  }
  // The parser's summary repeats the label ("Run running"); the row already
  // shows the label, so keep only the detail half.
  const summary = event.summary.startsWith(`${event.label} `)
    ? event.summary.slice(event.label.length + 1)
    : event.summary;
  return { label: event.label, summary };
}
