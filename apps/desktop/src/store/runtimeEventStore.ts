/**
 * Bounded runtime-event store.
 *
 * One ring per thread (plus a project-wide ring for events that only name a
 * checkout, such as `quality.*`). Appends are O(1): a fixed-size ring evicts
 * its oldest slot in place instead of shifting an array. The store never holds
 * conversation messages - only the typed runtime projection - so it cannot
 * become a second copy of the chat history.
 *
 * Isolation: a bucket key is `project \0 thread`, and the timeline selects
 * only its own thread plus its own project-wide ring, so a busy multi-project
 * window can never leak another project's runtime activity into a thread.
 */

import { create } from 'zustand';
import {
  RUNTIME_NAMESPACES,
  parseRuntimeEvent,
  type RuntimeEventInput,
  type RuntimeEventView,
} from '../packages/agent-ui/events';
import { RUNTIME_PROJECTION } from '../lib/agent/stream/event-names';

/** Retained events per thread (ring capacity). */
export const RUNTIME_EVENT_CAP = 250;
/** Retained thread/project rings. Least recently updated is evicted. */
export const RUNTIME_SCOPE_CAP = 8;
/** A ring not appended to for this long is released even below the scope cap. */
export const RUNTIME_IDLE_TTL_MS = 10 * 60_000;
/** Cross-bucket dedupe memory (replayed events can arrive attributed twice). */
const RUNTIME_SEEN_CAP = 2_000;
const SESSION_THREAD_CAP = 256;
const THREAD_PROJECT_CAP = 128;

const RUNTIME_BUS_NAMES = new Set<string>(RUNTIME_PROJECTION);
const RUNTIME_HEADS = new Set<string>(RUNTIME_NAMESPACES);

const EMPTY_EVENTS: RuntimeEventView[] = [];

interface RuntimeRing {
  items: (RuntimeEventView | undefined)[];
  start: number;
  size: number;
}

export interface RuntimeScopeBucket {
  key: string;
  project: string;
  thread: string;
  /** Bumped on every append; the ring is shared with the previous snapshot. */
  revision: number;
  ring: RuntimeRing;
  /** Dedupe keys currently retained by this ring (for eviction bookkeeping). */
  seen: Set<string>;
  /** Events this ring dropped because it was full. */
  dropped: number;
  updatedAt: number;
}

export interface RuntimeEventStore {
  buckets: Record<string, RuntimeScopeBucket>;
  activeProject: string | null;
  activeThread: string | null;
  /**
   * Declare which thread a surface is showing. Registers the session ->
   * thread mapping so a payload that only names a session is attributed to
   * the right thread, and switches the active fallback scope.
   */
  registerScope: (project: string | null, thread: string | null, sessionIds?: readonly string[]) => void;
  /** Parse and append one event. Returns `null` for non-runtime or duplicate
   *  events; never throws. */
  ingest: (input: RuntimeEventInput) => RuntimeEventView | null;
  /** Drop one thread's ring (thread deleted / project closed). */
  clearThread: (project?: string | null, thread?: string | null) => void;
  clearAll: () => void;
}

// Session -> thread and thread -> project lookups are attribution hints, not
// render state: they never need to wake a subscriber, so they live outside the
// store object. Both are bounded.
const sessionThread = new Map<string, string>();
const threadProject = new Map<string, string>();

// Cross-bucket dedupe: a replayed event can arrive once attributed to the
// project ring and once to the thread ring. Keep the most recent keys.
const recentKeys = new Set<string>();
const recentOrder: string[] = [];
let recentStart = 0;

function remember(map: Map<string, string>, key: string, value: string, cap: number) {
  map.delete(key);
  map.set(key, value);
  while (map.size > cap) {
    const oldest = map.keys().next().value;
    if (oldest === undefined) break;
    map.delete(oldest);
  }
}

function rememberKey(keys: readonly string[]) {
  if (keys.length === 0) return;
  for (const key of keys) {
    if (recentKeys.has(key)) continue;
    recentKeys.add(key);
    recentOrder.push(key);
  }
  // Advance a cursor instead of shifting the array: eviction stays O(1)
  // amortised, and the dead prefix is compacted occasionally.
  while (recentOrder.length - recentStart > RUNTIME_SEEN_CAP) {
    const oldest = recentOrder[recentStart];
    recentStart += 1;
    recentKeys.delete(oldest);
  }
  if (recentStart > 1_000) {
    recentOrder.splice(0, recentStart);
    recentStart = 0;
  }
}

function resetAttribution() {
  sessionThread.clear();
  threadProject.clear();
  recentKeys.clear();
  recentOrder.length = 0;
  recentStart = 0;
}

/** `project \0 thread`; a thread-less event lives in the project-wide ring. */
export function runtimeScopeKey(project: string | null | undefined, thread: string | null | undefined): string {
  return `${project ?? ''}\u0000${thread || '*'}`;
}

function readRing(ring: RuntimeRing): RuntimeEventView[] {
  const out: RuntimeEventView[] = [];
  for (let index = 0; index < ring.size; index += 1) {
    const event = ring.items[(ring.start + index) % RUNTIME_EVENT_CAP];
    if (event) out.push(event);
  }
  return out;
}

/** Events of one ring, oldest first. */
export function readRuntimeBucket(bucket: RuntimeScopeBucket | undefined): RuntimeEventView[] {
  return bucket ? readRing(bucket.ring) : EMPTY_EVENTS;
}

/**
 * Merge a thread ring with its project-wide ring. Deduplication is by event id
 * and bus sequence, so an event attributed to both rings renders once.
 */
export function mergeRuntimeBuckets(
  ...buckets: (RuntimeScopeBucket | undefined)[]
): RuntimeEventView[] {
  const present = buckets.filter((bucket): bucket is RuntimeScopeBucket => Boolean(bucket));
  if (present.length === 0) return EMPTY_EVENTS;
  if (present.length === 1) return readRing(present[0].ring);
  const seen = new Set<string>();
  const out: RuntimeEventView[] = [];
  for (const bucket of present) {
    for (const event of readRing(bucket.ring)) {
      if (event.dedupeKeys.some((key) => seen.has(key))) continue;
      for (const key of event.dedupeKeys) seen.add(key);
      out.push(event);
    }
  }
  out.sort((a, b) => (a.ts - b.ts) || ((a.seq ?? 0) - (b.seq ?? 0)));
  return out;
}

/** Whether a bus name can carry a runtime event worth projecting. */
export function isRuntimeProjectionBus(bus: string): boolean {
  if (RUNTIME_BUS_NAMES.has(bus)) return true;
  const dot = bus.indexOf('.');
  const head = dot === -1 ? bus : bus.slice(0, dot);
  return RUNTIME_HEADS.has(head);
}

export const useRuntimeEventStore = create<RuntimeEventStore>((set, get) => ({
  buckets: {},
  activeProject: null,
  activeThread: null,

  registerScope: (project, thread, sessionIds = []) => {
    if (project && thread) remember(threadProject, thread, project, THREAD_PROJECT_CAP);
    for (const session of sessionIds) {
      if (session && thread) remember(sessionThread, session, thread, SESSION_THREAD_CAP);
    }
    set({ activeProject: project || null, activeThread: thread || null });
  },

  ingest: (input) => {
    try {
      const event = parseRuntimeEvent(input);
      if (!event) return null;

      const state = get();
      let project = event.scope.project || '';
      let thread = event.scope.thread || '';
      const session = event.scope.session;
      if (!thread && session) thread = sessionThread.get(session) ?? '';
      if (!project && thread) project = threadProject.get(thread) ?? '';
      if (!project) {
        project = state.activeProject ?? '';
        if (!thread) thread = state.activeThread ?? '';
      } else if (!thread && (event.scope.session || event.scope.run) && project === state.activeProject) {
        // An execution event that could not be mapped by session belongs to
        // the thread this surface is showing. Project-scoped events (quality)
        // stay in the project-wide ring instead.
        thread = state.activeThread ?? '';
      }

      const key = runtimeScopeKey(project, thread);
      if (event.dedupeKeys.length > 0 && event.dedupeKeys.some((k) => recentKeys.has(k))) {
        return null;
      }

      const existing = state.buckets[key];
      if (existing && event.dedupeKeys.some((k) => existing.seen.has(k))) return null;

      const ring: RuntimeRing = existing?.ring ?? {
        items: new Array<RuntimeEventView | undefined>(RUNTIME_EVENT_CAP),
        start: 0,
        size: 0,
      };
      const seen = existing?.seen ?? new Set<string>();
      let dropped = existing?.dropped ?? 0;

      if (ring.size < RUNTIME_EVENT_CAP) {
        ring.items[(ring.start + ring.size) % RUNTIME_EVENT_CAP] = event;
        ring.size += 1;
      } else {
        const evicted = ring.items[ring.start];
        if (evicted) {
          for (const evictedKey of evicted.dedupeKeys) seen.delete(evictedKey);
        }
        ring.items[ring.start] = event;
        ring.start = (ring.start + 1) % RUNTIME_EVENT_CAP;
        dropped += 1;
      }
      for (const eventKey of event.dedupeKeys) seen.add(eventKey);
      rememberKey(event.dedupeKeys);

      let buckets = state.buckets;
      // Idle release + scope cap in one pass. A ring for a thread nobody has
      // looked at for the TTL is dead weight even when the scope count is under
      // the cap (the common case: many threads touched once). The active
      // thread is never dropped, and the oldest rings go first.
      {
        const entries = Object.entries(buckets).filter(([candidateKey]) => candidateKey !== key);
        const isActive = (bucket: RuntimeScopeBucket) =>
          bucket.project === state.activeProject && bucket.thread === state.activeThread;
        const cutoff = Date.now() - RUNTIME_IDLE_TTL_MS;
        const drop = new Set<string>();
        for (const [candidateKey, bucket] of entries) {
          if (!isActive(bucket) && bucket.updatedAt < cutoff) drop.add(candidateKey);
        }
        let retained = entries.length - drop.size + 1;
        if (retained > RUNTIME_SCOPE_CAP) {
          const oldestFirst = entries
            .filter(([candidateKey, bucket]) => !drop.has(candidateKey) && !isActive(bucket))
            .sort((a, b) => a[1].updatedAt - b[1].updatedAt);
          for (const [candidateKey] of oldestFirst) {
            if (retained <= RUNTIME_SCOPE_CAP) break;
            drop.add(candidateKey);
            retained -= 1;
          }
        }
        if (drop.size > 0) {
          buckets = { ...buckets };
          for (const candidateKey of drop) delete buckets[candidateKey];
        }
      }

      set({
        buckets: {
          ...buckets,
          [key]: {
            key,
            project,
            thread,
            revision: (existing?.revision ?? 0) + 1,
            ring,
            seen,
            dropped,
            updatedAt: Date.now(),
          },
        },
      });
      return event;
    } catch {
      return null;
    }
  },

  clearThread: (project, thread) => {
    const state = get();
    const targetProject = project ?? state.activeProject ?? '';
    const targetThread = thread ?? state.activeThread ?? '';
    const key = runtimeScopeKey(targetProject, targetThread);
    if (!state.buckets[key]) return;
    const buckets = { ...state.buckets };
    delete buckets[key];
    set({ buckets });
  },

  clearAll: () => {
    resetAttribution();
    set({ buckets: {}, activeProject: null, activeThread: null });
  },
}));

/**
 * Tauri bus -> runtime store projection. Called from the harness bridge for
 * every delivered event; the bus-name check is O(1), so token deltas pay only
 * one set lookup. A malformed payload is swallowed on purpose: the runtime
 * timeline is an observer and must never break the bridge.
 */
export function projectRuntimeBusEvent(bus: string, payload: unknown): RuntimeEventView | null {
  try {
    if (!isRuntimeProjectionBus(bus)) return null;
    return useRuntimeEventStore.getState().ingest({ kind: bus, payload });
  } catch {
    return null;
  }
}
