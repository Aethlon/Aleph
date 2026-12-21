/** Small, pure formatters shared by the config-driven Crew views. */

/** "3m ago", "in 2h", or "never" for a missing/zero stamp. */
export function formatRelative(ms: number | null | undefined, now = Date.now()): string {
  if (!ms || ms <= 0) return 'never';
  const diff = now - ms;
  const abs = Math.abs(diff);
  const minutes = Math.round(abs / 60_000);
  if (minutes < 1) return diff >= 0 ? 'just now' : 'in <1m';
  if (minutes < 60) return diff >= 0 ? `${minutes}m ago` : `in ${minutes}m`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return diff >= 0 ? `${hours}h ago` : `in ${hours}h`;
  const days = Math.round(hours / 24);
  return diff >= 0 ? `${days}d ago` : `in ${days}d`;
}

/** A full local date-time, or an em dash for a missing stamp. */
export function formatTimestamp(ms: number | null | undefined): string {
  if (!ms || ms <= 0) return '—';
  const date = new Date(ms);
  return Number.isNaN(date.getTime()) ? '—' : date.toLocaleString();
}

/** Clock time for event rows, 24h. */
export function formatClock(ms: number | null | undefined): string {
  if (!ms || ms <= 0) return '--:--:--';
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return '--:--:--';
  return date.toLocaleTimeString([], { hour12: false });
}

/**
 * Visual tone for a status string, mapped to a `data-tone` the CSS colours
 * with theme tokens. Unknown statuses stay neutral instead of guessing.
 */
export type CrewTone = 'live' | 'running' | 'idle' | 'warning' | 'failed' | 'neutral';

export function statusTone(status: string): CrewTone {
  const value = status.trim().toLowerCase();
  if (['running', 'working', 'in_progress', 'in-progress'].includes(value)) return 'running';
  if (['queued', 'pending', 'starting', 'awaiting', 'suspended'].includes(value)) return 'warning';
  if (['failed', 'error', 'cancelled', 'canceled', 'retired'].includes(value)) return 'failed';
  if (['active', 'idle', 'enabled', 'completed', 'done', 'ready'].includes(value)) return 'live';
  if (['disabled', 'archived', 'paused'].includes(value)) return 'idle';
  return 'neutral';
}

/** One-line provider/model label, or a plain fallback. */
export function modelLabel(provider: string, model: string): string {
  const parts = [provider.trim(), model.trim()].filter(Boolean);
  return parts.length > 0 ? parts.join(' · ') : 'no model set';
}

/** Trim a string to `max` characters with an ellipsis. */
export function truncate(value: string, max: number): string {
  if (value.length <= max) return value;
  return `${value.slice(0, Math.max(0, max - 1))}…`;
}
