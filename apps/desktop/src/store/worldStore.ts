import { create } from 'zustand';
import { getTransport, invoke, listen, type UnlistenFn } from '../lib/transport';

export type WorldEntry = Record<string, unknown>;

export interface WorldSnapshot {
  sessions?: WorldEntry[];
  dags?: WorldEntry[];
  ts_ms?: number;
}

/**
 * Live mirror of the backend harness world (`backend/src/world.rs`).
 *
 * The backend owns truth and pushes `world.session.*` / `world.dag.*` deltas;
 * this store only reflects them. It is not persisted - it is rebuilt from
 * `world_get_state` plus the deltas.
 *
 * Tauri v2 rejects dots in event names, so the wire names below are the
 * hyphenated form of the bus names (`world.session.upsert` ?
 * `world-session-upsert`, sanitized in `event_bus.rs`).
 */
const WORLD_EVENTS: ReadonlyArray<{ listen: string; key: 'sessions' | 'dags'; idField: string }> = [
  { listen: 'world.session.upsert', key: 'sessions', idField: 'session_id' },
  { listen: 'world.session.update', key: 'sessions', idField: 'session_id' },
  { listen: 'world.dag.upsert', key: 'dags', idField: 'dag_id' },
  { listen: 'world.dag.update', key: 'dags', idField: 'dag_id' },
];

interface WorldState {
  activeDir: string;
  sessions: Record<string, WorldEntry>;
  dags: Record<string, WorldEntry>;
  init: () => Promise<void>;
  dispose: () => void;
  apply: (dir: string) => Promise<void>;
  refresh: (dir: string) => Promise<void>;
  clear: () => void;
}

/**
 * Retained mirror entries. The backend removes finished sessions from its
 * registry, but a long-lived window still accumulates DAG rows and any entry a
 * delta ever named, and the whole-world snapshot in the agent window is every
 * project at once. These caps make retention independent of uptime; the active
 * project's entries are always kept.
 */
export const WORLD_SESSION_CAP = 400;
export const WORLD_DAG_CAP = 100;

/**
 * Drop oldest-inserted entries beyond `cap`, never touching `keepDir`'s rows.
 * Insertion order is the recency order because every upsert re-inserts its id.
 */
export function boundWorldEntries(
  entries: Record<string, WorldEntry>,
  cap: number,
  keepDir = '',
): Record<string, WorldEntry> {
  const keys = Object.keys(entries);
  if (keys.length <= cap) return entries;
  const keep = keepDir ? keepDir.replace(/\\/g, '/').toLowerCase() : '';
  let overflow = keys.length - cap;
  const next = { ...entries };
  for (const entryKey of keys) {
    if (overflow <= 0) break;
    const dir = entryDir(entries[entryKey]);
    if (keep && dir && dir.replace(/\\/g, '/').toLowerCase() === keep) continue;
    delete next[entryKey];
    overflow -= 1;
  }
  return next;
}

/** Upsert one delta entry as most-recent, then bound the record. */
function upsertWorldEntry(
  entries: Record<string, WorldEntry>,
  id: string,
  entry: WorldEntry,
  cap: number,
  keepDir: string,
): Record<string, WorldEntry> {
  const next: Record<string, WorldEntry> = {};
  for (const [entryKey, value] of Object.entries(entries)) {
    if (entryKey !== id) next[entryKey] = value;
  }
  next[id] = { ...entries[id], ...entry };
  return boundWorldEntries(next, cap, keepDir);
}

let _init = false;
let _unlisteners: UnlistenFn[] = [];
/** Latest refresh wins: a slow snapshot for a project we left must not merge. */
let _refreshSeq = 0;

function sameDir(a: string, b: string): boolean {
  return a.replace(/\\/g, '/').toLowerCase() === b.replace(/\\/g, '/').toLowerCase();
}

function entryDir(entry: WorldEntry): string {
  return typeof entry.dir === 'string' ? entry.dir : '';
}

function toEntries(
  sessions: Record<string, WorldEntry>,
  dags: Record<string, WorldEntry>,
  snapshot: WorldSnapshot,
  activeDir: string,
): { sessions: Record<string, WorldEntry>; dags: Record<string, WorldEntry> } {
  const nextSessions = { ...sessions };
  const nextDags = { ...dags };
  for (const raw of snapshot.sessions ?? []) {
    const id = raw.session_id;
    if (typeof id !== 'string' || !id) continue;
    if (activeDir && entryDir(raw) && !sameDir(entryDir(raw), activeDir)) continue;
    nextSessions[id] = { ...nextSessions[id], ...raw };
  }
  for (const raw of snapshot.dags ?? []) {
    const id = raw.dag_id;
    if (typeof id !== 'string' || !id) continue;
    if (activeDir && entryDir(raw) && !sameDir(entryDir(raw), activeDir)) continue;
    nextDags[id] = { ...nextDags[id], ...raw };
  }
  return {
    sessions: boundWorldEntries(nextSessions, WORLD_SESSION_CAP, activeDir),
    dags: boundWorldEntries(nextDags, WORLD_DAG_CAP, activeDir),
  };
}

export const useWorldStore = create<WorldState>((set, get) => ({
  activeDir: '',
  sessions: {},
  dags: {},

  init: async () => {
    if (_init) return;
    _init = true;

    for (const { listen: listenName, key, idField } of WORLD_EVENTS) {
      if (!getTransport().isAvailable()) continue;
      try {
        const unlisten = await listen<WorldEntry>(listenName, (entry) => {
          if (!entry || typeof entry !== 'object') return;
          const id = entry[idField];
          if (typeof id !== 'string' || !id) return;
          const { activeDir } = get();
          // The backend scopes world queries by project dir - ignore strays.
          if (activeDir && entryDir(entry) && !sameDir(entryDir(entry), activeDir)) return;
          set((s) =>
            key === 'sessions'
              ? { sessions: upsertWorldEntry(s.sessions, id, entry, WORLD_SESSION_CAP, activeDir) }
              : { dags: upsertWorldEntry(s.dags, id, entry, WORLD_DAG_CAP, activeDir) },
          );
        });
        _unlisteners.push(unlisten);
      } catch (err) {
        console.error('[world] listen failed', listenName, err);
      }
    }
  },

  dispose: () => {
    for (const unlisten of _unlisteners) unlisten();
    _unlisteners = [];
    _init = false;
  },

  apply: async (dir) => {
    if (get().activeDir !== dir) set({ activeDir: dir, sessions: {}, dags: {} });
    await get().refresh(dir);
  },

  refresh: async (dir) => {
    const seq = ++_refreshSeq;
    try {
      // `dir: null` = whole-world snapshot (cross-project agent window).
      const snapshot = await invoke<WorldSnapshot>('world_get_state', { dir: dir || null });
      if (seq !== _refreshSeq) return;
      const activeDir = get().activeDir || dir;
      set(toEntries(get().sessions, get().dags, snapshot ?? {}, activeDir));
    } catch (e) {
      console.error('world_get_state failed:', e);
    }
  },

  clear: () => set({ activeDir: '', sessions: {}, dags: {} }),
}));
