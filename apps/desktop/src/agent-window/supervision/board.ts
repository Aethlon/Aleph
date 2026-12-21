import type {
  SupervisionDispatch,
  SupervisionInboxEntry,
  SupervisionMessage,
} from '../../lib/api/supervision';

/** Pure projections the Supervisor view renders. */

export function statusTone(status: string): string {
  const s = status.toLowerCase();
  if (s === 'running') return 'var(--accent)';
  if (s === 'done' || s === 'completed') return 'var(--success)';
  if (s === 'failed' || s === 'denied') return 'var(--error)';
  if (s === 'blocked' || s === 'pending' || s === 'queued' || s === 'paused') return 'var(--warning)';
  return 'var(--text-dim)';
}

/** Latest dispatch per task; the board query is newest-first. */
export function latestDispatchByTask(
  dispatches: SupervisionDispatch[],
): Map<string, SupervisionDispatch> {
  const map = new Map<string, SupervisionDispatch>();
  for (const d of dispatches) {
    if (!map.has(d.task_id)) map.set(d.task_id, d);
  }
  return map;
}

/** Messages grouped by task, preserving newest-first order. */
export function messagesByTask(
  messages: SupervisionMessage[],
): Map<string, SupervisionMessage[]> {
  const map = new Map<string, SupervisionMessage[]>();
  for (const m of messages) {
    const list = map.get(m.task_id);
    if (list) list.push(m);
    else map.set(m.task_id, [m]);
  }
  return map;
}

/** Delivery rows that need a person: failed or cancelled parent wake-ups. */
export function deliveryProblems(entries: SupervisionInboxEntry[]): SupervisionInboxEntry[] {
  return entries.filter(isDeliveryProblem);
}

/** Panel rows: problems first, then the rest in board order (newest first). */
export function deliveryRows(
  entries: SupervisionInboxEntry[],
  max = 8,
): SupervisionInboxEntry[] {
  const problems = entries.filter(isDeliveryProblem);
  const rest = entries.filter((entry) => !isDeliveryProblem(entry));
  return [...problems, ...rest].slice(0, max);
}

function isDeliveryProblem(entry: SupervisionInboxEntry): boolean {
  return entry.status === 'failed' || entry.status === 'cancelled';
}

/**
 * Tone key for a delivery row, mapped onto the message row kinds the
 * Supervisor CSS already styles (no new classes): failed reads as an error,
 * a delivered result as a success, everything else neutral.
 */
export function deliveryTone(status: string): string {
  if (status === 'failed') return 'gate_denied';
  if (status === 'delivered' || status === 'notified') return 'worker_done';
  return status;
}
