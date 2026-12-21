import type { HarnessTaskSection } from '../../lib/api/harness';
import { providerHint } from '../runFailure';

/**
 * Per-run lifecycle rows for the transcript.
 *
 * The backend owns run status: `harness_project_thread` exposes the durable
 * status on every section, and the harness emits `session.finish` /
 * `session.step.ended { finish: "aborted" }` for explicit terminal edges. This
 * module only projects those authoritative values. A persisted `running` row is
 * silence, not evidence of an interruption: startup hydration, a background
 * job, recovery, or another process may still own it.
 */

export type RunOutcome = 'completed' | 'failed' | 'stopped' | 'interrupted';

export interface RunStatusRow {
  sessionId: string;
  outcome: RunOutcome;
  label: string;
  /** Safe, known reason when one is available. Never raw provider output. */
  reason?: string;
  ts: number;
}

export interface LiveRunStatus {
  sessionId: string;
  outcome: RunOutcome;
  ts: number;
}

const COMPLETED_LABEL = 'Run completed';
const FAILED_LABEL = 'Run failed';
const STOPPED_LABEL = 'Run stopped';
const INTERRUPTED_LABEL = 'Run interrupted';
const STOPPED_REASON = 'Stopped by you.';
const PLAN_REJECTED_REASON = 'Plan rejected.';
const GENERIC_FAILURE_REASON = 'The run ended with an error.';

const STOP_PHRASE =
  /(?:aborted|stopped|cancell?ed)\s+by\s+(?:the\s+)?user|user\s+(?:aborted|stopped|cancell?ed)|plan\s+rejected/i;

/** Outcome rank: a later event may never upgrade a worse terminal outcome. */
const OUTCOME_RANK: Record<RunOutcome, number> = {
  completed: 0,
  interrupted: 1,
  stopped: 2,
  failed: 3,
};

/** The honest terminal outcome when two sources disagree. */
export function worseRunOutcome(a: RunOutcome, b: RunOutcome): RunOutcome {
  return OUTCOME_RANK[a] >= OUTCOME_RANK[b] ? a : b;
}

const RUNNING_VALUES = new Set(['running', 'queued', 'starting', 'review']);

/** The outcome a durable or live status represents, or null while in flight. */
export function classifyRunOutcome(
  status: string | null | undefined,
  error?: string | null,
): RunOutcome | null {
  const value = (status ?? '').trim().toLowerCase();
  if (!value || RUNNING_VALUES.has(value)) return null;
  // A persisted stop phrase is authoritative even when the row closed as
  // `completed`: aborted runs can reach the finish path.
  if (STOP_PHRASE.test(error ?? '')) return 'stopped';
  if (value === 'completed' || value === 'done') return 'completed';
  if (value === 'interrupted') return 'interrupted';
  // `stopped` / `aborted` / `cancelled` are the backend's explicit-stop
  // vocabulary.
  if (value === 'stopped' || value === 'aborted' || value === 'cancelled' || value === 'canceled') {
    return 'stopped';
  }
  if (value === 'failed') return 'failed';
  return null;
}

function statusLabel(outcome: RunOutcome): string {
  switch (outcome) {
    case 'completed':
      return COMPLETED_LABEL;
    case 'failed':
      return FAILED_LABEL;
    case 'stopped':
      return STOPPED_LABEL;
    case 'interrupted':
      return INTERRUPTED_LABEL;
  }
}

/**
 * A failure reason is chosen from known, typed categories, never copied out of
 * the provider body or a command log. Keys and request bodies vary too much for
 * a redaction pass to be a safety boundary.
 */
export function safeFailureReason(error: string | null | undefined): string {
  const hint = providerHint(error);
  if (hint) return hint;
  const text = error ?? '';
  if (/verification failed/i.test(text)) return 'Checks failed.';
  if (/no progress|repeated no-progress/i.test(text)) return 'The run stopped making progress.';
  if (/internal error/i.test(text)) return 'An internal error stopped the run.';
  return GENERIC_FAILURE_REASON;
}

/** Reason text shown next to a non-success row, when the reason is known. */
export function runStatusReason(
  outcome: RunOutcome,
  error?: string | null,
): string | undefined {
  if (outcome === 'completed' || outcome === 'interrupted') return undefined;
  if (outcome === 'stopped') {
    if (/plan\s+rejected/i.test(error ?? '')) return PLAN_REJECTED_REASON;
    return /(?:aborted|stopped|cancell?ed)\s+by\s+(?:the\s+)?user/i.test(error ?? '')
      ? STOPPED_REASON
      : undefined;
  }
  return safeFailureReason(error);
}

function sectionEndedAt(section: HarnessTaskSection): number {
  if (typeof section.ended_at_ms === 'number' && section.ended_at_ms > 0) {
    return section.ended_at_ms;
  }
  const messages = Array.isArray(section.messages) ? section.messages : [];
  const last = [...messages]
    .reverse()
    .find((message) => message && typeof message.ts === 'number' && Number.isFinite(message.ts));
  return last?.ts ?? section.started_at_ms ?? 0;
}

function sectionStatusRow(section: HarnessTaskSection): RunStatusRow | null {
  const outcome = classifyRunOutcome(section.status, section.error);
  if (!outcome) return null;
  return {
    sessionId: section.session_id,
    outcome,
    label: statusLabel(outcome),
    reason: runStatusReason(outcome, section.error),
    ts: sectionEndedAt(section),
  };
}

function liveStatusRow(live: LiveRunStatus): RunStatusRow {
  return {
    sessionId: live.sessionId,
    outcome: live.outcome,
    label: statusLabel(live.outcome),
    reason: runStatusReason(live.outcome),
    ts: live.ts,
  };
}

/**
 * Merge durable section rows with the transient live row for an explicitly
 * terminal event. The durable section wins once it reaches a terminal state,
 * so the live edge plus the follow-up reload can never render two rows.
 */
export function buildRunStatusRows(
  sections: HarnessTaskSection[],
  live: LiveRunStatus[] = [],
): RunStatusRow[] {
  const rows = new Map<string, RunStatusRow>();

  const safeSections = (Array.isArray(sections) ? sections : []).filter(
    (section): section is HarnessTaskSection => Boolean(section) && typeof section === 'object',
  );
  for (const section of safeSections) {
    const row = sectionStatusRow(section);
    if (row) rows.set(section.session_id, row);
  }

  for (const entry of live) {
    const durable = rows.get(entry.sessionId);
    if (!durable) {
      rows.set(entry.sessionId, liveStatusRow(entry));
      continue;
    }
    // The durable row is already terminal. A late live edge may only make it
    // worse (a stopped run can emit `finish`), never restore `completed`.
    const outcome = worseRunOutcome(durable.outcome, entry.outcome);
    if (outcome === durable.outcome) continue;
    rows.set(entry.sessionId, {
      ...liveStatusRow(entry),
      outcome,
      label: statusLabel(outcome),
      reason: runStatusReason(outcome) ?? durable.reason,
    });
  }

  return [...rows.values()].sort((a, b) => a.ts - b.ts);
}
