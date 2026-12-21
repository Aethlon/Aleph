import type { ThreadMarker } from '../../../lib/api/markers';

/** Most source names shown before the line folds the rest into `+N more`. */
export const MAX_MARKER_SOURCES = 3;

function text(value: unknown): string {
  return typeof value === 'string' ? value.trim() : '';
}

/** `core/codemode, AGENTS.md +2 more` - a bounded list, never raw JSON. */
export function compactSources(sources: readonly string[], max = MAX_MARKER_SOURCES): string {
  const unique = [...new Set(sources.map((source) => source.trim()).filter(Boolean))];
  if (unique.length <= max) return unique.join(', ');
  return `${unique.slice(0, max).join(', ')} +${unique.length - max} more`;
}

function sourceList(payload: Record<string, unknown>): string[] {
  const raw = payload.sources ?? payload.changed;
  if (Array.isArray(raw)) return raw.filter((source): source is string => typeof source === 'string');
  if (raw && typeof raw === 'object') return Object.keys(raw as Record<string, unknown>);
  const scope = text(payload.scope) || text(payload.path);
  return scope ? [scope] : [];
}

function relative(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '';
  const seconds = Math.max(1, Math.round((Date.now() - ms) / 1000));
  if (seconds < 60) return `${seconds}s ago`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.round(hours / 24)}d ago`;
}

export interface MarkerLineView {
  label: string;
  detail?: string;
  tone: 'quiet' | 'warning';
  /** Hover-only context: time and any secondary detail. */
  title?: string;
}

/**
 * One short line for a thread marker. Returns `null` for markers that are
 * content (artifacts, workspace checkpoints) and keep their richer card.
 */
export function markerLine(marker: ThreadMarker): MarkerLineView | null {
  const payload = (marker.payload ?? {}) as Record<string, unknown>;
  if (marker.kind === 'instructions') {
    return {
      label: 'Instructions updated',
      detail: compactSources(sourceList(payload)) || undefined,
      tone: 'quiet',
      title: relative(marker.created_at_ms) || undefined,
    };
  }
  if (marker.kind === 'profile' || marker.kind === 'failover') {
    const from = text(payload.from_model);
    const to = text(payload.to_model);
    const failover = marker.kind === 'failover' || payload.failover === true;
    const fromThinking = text(payload.from_thinking);
    const toThinking = text(payload.to_thinking);
    const thinking =
      fromThinking !== toThinking ? `thinking ${fromThinking || 'off'} → ${toThinking || 'off'}` : '';
    return {
      label: failover ? 'Failover' : 'Model switched',
      detail: from && to ? `${from} → ${to}` : to || from || 'model updated',
      tone: failover ? 'warning' : 'quiet',
      title: [thinking, relative(marker.created_at_ms)].filter(Boolean).join(' · ') || undefined,
    };
  }
  if (marker.kind === 'compaction') {
    const before = typeof payload.before_tokens === 'number' ? payload.before_tokens : 0;
    const after = typeof payload.after_tokens === 'number' ? payload.after_tokens : 0;
    return {
      label: 'Context compacted',
      detail: before > 0 ? `${before.toLocaleString()} → ${after.toLocaleString()} tokens` : undefined,
      tone: 'quiet',
      title: relative(marker.created_at_ms) || undefined,
    };
  }
  return null;
}

export function isCompactMarker(marker: ThreadMarker): boolean {
  return markerLine(marker) !== null;
}
