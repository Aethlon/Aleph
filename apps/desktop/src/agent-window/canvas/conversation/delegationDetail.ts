/**
 * Pure helpers for the delegated worker inspector (`WorkerDetail` inside
 * `DelegationGroup.tsx`).
 *
 * The inspector is "what is this worker doing" at a glance, so its derived
 * values - active state, timing, message labels, which messages are recent,
 * whether raw output still adds anything - are kept here, away from React,
 * and unit tested directly.
 */
import type {
  DelegateFinding,
  DelegateStatus,
  DelegateToolLike,
  DelegateWorker,
  LiveRunLike,
} from '../../../components/ai-elements/delegation';
import type {
  SupervisionDispatch,
  SupervisionMessage,
  SupervisionTask,
} from '../../../lib/api/supervision';

export type DelegationTab = 'progress' | 'details' | 'transcript' | 'results';

export const DELEGATION_TABS: ReadonlyArray<{ id: DelegationTab; label: string }> = [
  { id: 'progress', label: 'Progress' },
  { id: 'details', label: 'Details' },
  { id: 'transcript', label: 'Transcript' },
  { id: 'results', label: 'Results' },
];

/** One worker resolved against the live run store and the supervision board. */
export interface ResolvedWorker {
  worker: DelegateWorker;
  tool: DelegateToolLike;
  status: DelegateStatus;
  stateLabel: string;
  live?: LiveRunLike;
  dispatch?: SupervisionDispatch;
  task?: SupervisionTask;
  messages: SupervisionMessage[];
  summary?: string;
  error?: string;
  changedFiles: string[];
  findings: DelegateFinding[];
}

/** Statuses that can still change: the live indicator shows for these. */
export function isActiveStatus(status: DelegateStatus): boolean {
  return status === 'running' || status === 'dispatched' || status === 'paused' || status === 'queued';
}

export function formatWhen(ms?: number | null): string | null {
  if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return null;
  return new Date(ms).toLocaleString();
}

export function formatDuration(ms?: number | null): string | null {
  if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return null;
  const seconds = Math.max(1, Math.round(ms / 1000));
  if (seconds < 60) return `${seconds}s`;
  return `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

export function basename(path: string): string {
  return path.split(/[/\\]/).pop() || path;
}

export interface WorkerTiming {
  started: string | null;
  ended: string | null;
  duration: string | null;
}

/**
 * Timing for one worker: the live run's clock wins, then the supervision
 * dispatch window, then the tool result's own timestamps.
 */
export function workerTiming(
  entry: Pick<ResolvedWorker, 'worker' | 'live' | 'dispatch'>,
): WorkerTiming {
  const liveDuration = formatDuration(entry.live?.timeMs);
  const dispatchStart = entry.dispatch?.started_at_ms;
  const dispatchEnd = entry.dispatch?.ended_at_ms;
  const dispatchDuration =
    typeof dispatchStart === 'number' && typeof dispatchEnd === 'number' && dispatchEnd > dispatchStart
      ? formatDuration(dispatchEnd - dispatchStart)
      : null;
  return {
    started: formatWhen(entry.live?.startedAt ?? dispatchStart ?? entry.worker.startedAt),
    ended: formatWhen(dispatchEnd ?? entry.worker.endedAt),
    duration: liveDuration ?? dispatchDuration,
  };
}

const MESSAGE_KIND_LABELS: Record<string, string> = {
  dispatched: 'Dispatched',
  status: 'Status',
  worker_note: 'Note',
  worker_done: 'Done',
  worker_cancelled: 'Cancelled',
  question: 'Question',
  heartbeat: 'Heartbeat',
  escalation: 'Escalation',
  gate_request: 'Gate',
  gate_resolved: 'Gate',
  parent_note: 'Parent',
  parent_steer: 'Steer',
};

/** Short human label for a supervision message kind. */
export function messageKindLabel(kind: string): string {
  const key = kind.trim().toLowerCase();
  if (!key) return 'Message';
  const known = MESSAGE_KIND_LABELS[key];
  if (known) return known;
  const words = key.split(/[^a-z0-9]+/).filter(Boolean).join(' ');
  if (!words) return 'Message';
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** Newest messages for the Progress glance; the Transcript tab keeps all. */
export function recentMessages(
  messages: readonly SupervisionMessage[],
  limit = 4,
): SupervisionMessage[] {
  if (limit <= 0) return [];
  return messages.slice(-limit);
}

export interface OutputContext {
  worker: Pick<DelegateWorker, 'outputText' | 'structured'>;
  summary?: string;
  error?: string;
  changedFiles: readonly string[];
  findings: readonly DelegateFinding[];
  messages: readonly SupervisionMessage[];
}

/**
 * Raw output is worth a section only when it is the result itself, or when a
 * structured result carried nothing else the reader can use.
 */
export function showsOutputText(context: OutputContext): boolean {
  if (!context.worker.outputText) return false;
  if (!context.worker.structured) return true;
  return (
    !context.summary &&
    !context.error &&
    context.changedFiles.length === 0 &&
    context.findings.length === 0 &&
    context.messages.length === 0
  );
}
