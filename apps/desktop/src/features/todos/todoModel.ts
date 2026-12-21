// TODO / FIXME explorer model.
//
// The scan itself is `agent_grep` (ripgrep with a manual fallback), so this
// module only owns the part that a test can pin down without a Tauri runtime:
// which marker a line carries, and how flat grep hits become per-file groups.
import type { GrepMatch } from '../../store/haruStore';

export const TODO_MARKERS = ['TODO', 'FIXME', 'HACK', 'XXX'] as const;
export type TodoMarker = (typeof TODO_MARKERS)[number];

export interface TodoItem {
  path: string;
  line: number;
  text: string;
  marker: TodoMarker;
}

export interface TodoFileGroup {
  path: string;
  items: TodoItem[];
  counts: Record<TodoMarker, number>;
}

function markerOf(line: string): TodoMarker {
  const upper = line.toUpperCase();
  // Marker names never overlap, so the first hit is unambiguous.
  for (const marker of TODO_MARKERS) {
    if (new RegExp(`\\b${marker}\\b`).test(upper)) return marker;
  }
  return 'TODO';
}

/** Group grep hits by file, preserving the backend's order. */
export function groupTodoMatches(matches: readonly GrepMatch[]): TodoFileGroup[] {
  const byPath = new Map<string, TodoFileGroup>();
  for (const m of matches) {
    let group = byPath.get(m.path);
    if (!group) {
      group = {
        path: m.path,
        items: [],
        counts: { TODO: 0, FIXME: 0, HACK: 0, XXX: 0 },
      };
      byPath.set(m.path, group);
    }
    const marker = markerOf(m.line);
    group.items.push({ path: m.path, line: m.line_number, text: m.line.trim(), marker });
    group.counts[marker] += 1;
  }
  return [...byPath.values()];
}

/** Count every marker across the whole result. */
export function countMarkers(groups: readonly TodoFileGroup[]): Record<TodoMarker, number> {
  const counts: Record<TodoMarker, number> = { TODO: 0, FIXME: 0, HACK: 0, XXX: 0 };
  for (const group of groups) {
    for (const marker of TODO_MARKERS) counts[marker] += group.counts[marker];
  }
  return counts;
}

/** Project-relative path, for a compact row label. */
export function relativeTodoPath(path: string, root: string): string {
  const p = path.replace(/\\/g, '/');
  const r = root.replace(/\\/g, '/').replace(/\/+$/, '');
  return r && p.toLowerCase().startsWith(`${r.toLowerCase()}/`) ? p.slice(r.length + 1) : p;
}
