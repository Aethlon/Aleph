/**
 * Grouping and filter counts for runtime events.
 *
 * Consecutive events of the same kind fold into one row; the filter chips
 * count events per family so the numbers always match what expanding shows.
 */

import type {
  RuntimeEventGroup,
  RuntimeEventView,
  RuntimeFamily,
  RuntimeFilter,
  RuntimeFilterChip,
  RuntimeSeverity,
} from './types';

export const RUNTIME_FILTERS: readonly { id: RuntimeFilter; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'ark', label: 'ARK' },
  { id: 'quality', label: 'Quality' },
  { id: 'memory', label: 'Memory' },
  { id: 'skills', label: 'Skills' },
  { id: 'recovery', label: 'Recovery' },
  { id: 'tools', label: 'Tools' },
];

const SEVERITY_RANK: Record<RuntimeSeverity, number> = {
  info: 0,
  success: 1,
  warning: 2,
  error: 3,
};

function worse(a: RuntimeSeverity, b: RuntimeSeverity): RuntimeSeverity {
  return SEVERITY_RANK[a] >= SEVERITY_RANK[b] ? a : b;
}

/**
 * Fold consecutive events of the same kind. Events are assumed to be in
 * delivery order (the store keeps them ordered); the group keeps the first
 * and last timestamp so a repeated retry reads as one row with a span.
 */
export function groupRuntimeEvents(events: readonly RuntimeEventView[]): RuntimeEventGroup[] {
  const groups: RuntimeEventGroup[] = [];
  for (const event of events) {
    const previous = groups[groups.length - 1];
    if (previous && previous.kind === event.kind) {
      previous.events.push(event);
      previous.count += 1;
      previous.lastTs = event.ts;
      previous.severity = worse(previous.severity, event.severity);
      previous.status = event.status;
      continue;
    }
    groups.push({
      key: `${event.kind}:${event.id}`,
      kind: event.kind,
      family: event.family,
      label: event.label,
      severity: event.severity,
      status: event.status,
      count: 1,
      firstTs: event.ts,
      lastTs: event.ts,
      events: [event],
    });
  }
  return groups;
}

/** Counts for every chip, including zero. `all` is the total event count. */
export function runtimeFilterChips(groups: readonly RuntimeEventGroup[]): RuntimeFilterChip[] {
  const counts: Partial<Record<RuntimeFamily, number>> = {};
  let total = 0;
  for (const group of groups) {
    counts[group.family] = (counts[group.family] ?? 0) + group.count;
    total += group.count;
  }
  return RUNTIME_FILTERS.map(({ id, label }) => ({
    id,
    label,
    count: id === 'all' ? total : counts[id] ?? 0,
  }));
}

export function filterRuntimeGroups(
  groups: readonly RuntimeEventGroup[],
  filter: RuntimeFilter,
): RuntimeEventGroup[] {
  if (filter === 'all') return groups as RuntimeEventGroup[];
  return groups.filter((group) => group.family === filter);
}

/** Events represented by a slice of groups. */
export function runtimeEventCount(groups: readonly RuntimeEventGroup[]): number {
  return groups.reduce((total, group) => total + group.count, 0);
}
