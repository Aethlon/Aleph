import type { DurableRun } from '../../lib/api/runs';

/** Shared presentation helpers for the durable run tables. */
export function runStatusTone(status: string): string {
  switch (status) {
    case 'running':
      return 'var(--accent)';
    case 'completed':
      return 'var(--success)';
    case 'failed':
      return 'var(--error)';
    case 'aborted':
    case 'interrupted':
      return 'var(--warning)';
    default:
      return 'var(--text-dim)';
  }
}

export function shortRunId(id: string): string {
  return id.length > 10 ? id.slice(0, 8) : id;
}

export function runAge(ms: number): string {
  const seconds = Math.max(1, Math.round((Date.now() - ms) / 1000));
  if (seconds < 60) return `${seconds}s ago`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.round(hours / 24)}d ago`;
}

export function runDuration(run: DurableRun): string {
  const end = run.ended_at_ms ?? Date.now();
  const seconds = Math.max(0, Math.round((end - run.started_at_ms) / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  if (minutes < 60) return rest ? `${minutes}m ${rest}s` : `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  return `${hours}h ${minutes % 60}m`;
}
