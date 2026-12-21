import { harnessProjectThread, type HarnessTaskSection } from '../../lib/api/harness';

type ProjectionRead = Promise<HarnessTaskSection[]>;
const initialReads = new Map<string, ProjectionRead>();
let preload: { scope: string; read: ProjectionRead } | undefined;

export function threadProjectionScope(
  cacheKey: string,
  sessionKey: string,
  sessionId: string,
  running: boolean,
) {
  return JSON.stringify([cacheKey, sessionKey, sessionId, running]);
}

export function readThreadProjection(
  dir: string,
  threadId: string,
  sessionId?: string,
  initialScope?: string,
): ProjectionRead {
  if (!initialScope) return harnessProjectThread(dir, threadId, sessionId);
  if (preload?.scope === initialScope) return preload.read;
  const pending = initialReads.get(initialScope);
  if (pending) return pending;

  const read = harnessProjectThread(dir, threadId, sessionId).finally(() => {
    initialReads.delete(initialScope);
  });
  initialReads.set(initialScope, read);
  return read;
}

/** Start a cold transcript read alongside the lazily loaded conversation view. */
export function preloadThreadProjection(dir: string, threadId: string, scope: string) {
  const read = readThreadProjection(dir, threadId, undefined, scope);
  const selection = { scope, read };
  preload = selection;
  void read.catch(() => {});
  return () => {
    if (preload === selection) preload = undefined;
  };
}

export function mergeThreadSections(
  previous: HarnessTaskSection[],
  incoming: HarnessTaskSection[],
): HarnessTaskSection[] {
  const safePrevious = (Array.isArray(previous) ? previous : []).filter(
    (section): section is HarnessTaskSection => Boolean(section) && typeof section === 'object',
  );
  const safeIncoming = (Array.isArray(incoming) ? incoming : []).filter(
    (section): section is HarnessTaskSection => Boolean(section) && typeof section === 'object',
  );
  if (!safeIncoming.length) return safePrevious;
  const sections = new Map(safePrevious.map((section) => [section.session_id, section]));
  for (const section of safeIncoming) {
    const prior = sections.get(section.session_id);
    const messages = new Map(
      (Array.isArray(prior?.messages) ? prior.messages : [])
        .filter((message) => message && typeof message === 'object')
        .map((message) => [message.seq, message]),
    );
    for (const message of Array.isArray(section.messages) ? section.messages : []) {
      if (!message || typeof message !== 'object') continue;
      const priorMessage = messages.get(message.seq);
      // A refresh can project a streaming placeholder for a seq that already
      // holds the finished reply. Never let empty text erase saved content.
      if (
        priorMessage &&
        typeof priorMessage.content === 'string' &&
        priorMessage.content.trim() &&
        !(typeof message.content === 'string' && message.content.trim())
      ) {
        continue;
      }
      messages.set(message.seq, message);
    }
    sections.set(section.session_id, {
      ...section,
      summary: section.summary ?? prior?.summary,
      remote_server_id: section.remote_server_id ?? prior?.remote_server_id,
      messages: [...messages.values()].sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0)),
    });
  }
  return [...sections.values()].sort(
    (a, b) => (a.task_seq ?? 0) - (b.task_seq ?? 0) || (a.started_at_ms ?? 0) - (b.started_at_ms ?? 0),
  );
}

export function withSavedSummary(section: HarnessTaskSection): HarnessTaskSection {
  if (!section || typeof section !== 'object') return section;
  if (section.status !== 'completed' && section.status !== 'done') return section;
  const summary = typeof section.summary === 'string' ? section.summary.trim() : '';
  const rawMessages = Array.isArray(section.messages) ? section.messages : null;
  if (!summary) return rawMessages ? section : { ...section, messages: [] };
  const messages = rawMessages ?? [];
  if (rawMessages && messages.some((message) => message?.role === 'assistant' && typeof message.content === 'string' && message.content.trim())) {
    return section;
  }
  return {
    ...section,
    messages: [
      ...messages,
      {
        seq: (messages[messages.length - 1]?.seq ?? 0) + 1,
        role: 'assistant',
        content: summary,
        ts: section.ended_at_ms ?? section.started_at_ms,
      },
    ],
  };
}

interface ThreadCacheEntry {
  sections: HarnessTaskSection[];
  sessionKey?: string;
  fullReadAt?: number;
  scrollTop?: number;
}

/**
 * The cache is a warm start, not a transcript archive: the open thread already
 * owns its rows in React state, so an entry is only needed until the next
 * thread mounts. Both bounds apply together - the entry cap keeps the LRU
 * small, the byte budget keeps one huge thread from pinning dozens of MB per
 * entry. Live entries beyond the budget are still evicted; the entry just
 * written is always kept so a read-back right after a load never misses.
 */
export const THREAD_CACHE_ENTRY_CAP = 6;
export const THREAD_CACHE_BYTE_BUDGET = 24 * 1024 * 1024;

/** Rough retained size of an arbitrary cached value, in UTF-16 bytes. */
function roughBytes(value: unknown, depth = 0): number {
  if (value === null || value === undefined) return 8;
  switch (typeof value) {
    case 'string':
      return value.length * 2 + 16;
    case 'number':
    case 'boolean':
      return 8;
    case 'bigint':
      return 16;
    case 'function':
    case 'symbol':
      return 0;
  }
  if (depth > 6) return 64;
  if (Array.isArray(value)) {
    let total = 32;
    const limit = Math.min(value.length, 200);
    for (let index = 0; index < limit; index += 1) total += roughBytes(value[index], depth + 1);
    return total;
  }
  const record = value as Record<string, unknown>;
  let total = 32;
  let keys = 0;
  for (const key of Object.keys(record)) {
    if (keys >= 200) break;
    keys += 1;
    total += key.length * 2 + roughBytes(record[key], depth + 1);
  }
  return total;
}

/** Approximate retained bytes of one cache entry (sections dominate). */
export function threadCacheEntryBytes(entry: ThreadCacheEntry): number {
  let total = 128 + roughBytes(entry.sessionKey);
  for (const section of entry.sections ?? []) total += roughBytes(section);
  return total;
}

const cache = new Map<string, ThreadCacheEntry>();

export function readThreadCache(key: string): ThreadCacheEntry | undefined {
  return cache.get(key);
}

export function writeThreadCache(key: string, entry: ThreadCacheEntry) {
  cache.delete(key);
  cache.set(key, entry);
  evictThreadCache();
}

/**
 * Evict oldest-first until both bounds hold. The most recent entry (last in
 * insertion order) is never evicted, even when it alone exceeds the budget:
 * dropping it would just make the next mount refetch the same thread.
 */
function evictThreadCache() {
  let total = 0;
  for (const entry of cache.values()) total += threadCacheEntryBytes(entry);
  for (const [key, entry] of cache) {
    if (cache.size <= 1) break;
    if (cache.size <= THREAD_CACHE_ENTRY_CAP && total <= THREAD_CACHE_BYTE_BUDGET) break;
    cache.delete(key);
    total -= threadCacheEntryBytes(entry);
  }
}

/** Current retained shape, for debug surfaces and the bounds tests. */
export function threadCacheStats(): { entries: number; bytes: number } {
  let bytes = 0;
  for (const entry of cache.values()) bytes += threadCacheEntryBytes(entry);
  return { entries: cache.size, bytes };
}

/** Drop one thread projection so Retry refetches instead of replaying bad state. */
export function clearThreadCache(key: string) {
  cache.delete(key);
}

/**
 * Drop every cached projection of one thread (a thread is cached under
 * `[dir, threadId]`, so the key has to be parsed). Called when the thread is
 * closed from the rail: its rows are no longer one click away and must not stay
 * retained until the LRU happens to evict them.
 */
export function clearThreadCacheForThread(threadId: string) {
  if (!threadId) return;
  for (const key of [...cache.keys()]) {
    try {
      const parsed: unknown = JSON.parse(key);
      if (Array.isArray(parsed) && parsed[1] === threadId) cache.delete(key);
    } catch {
      /* not a thread key: leave it alone */
    }
  }
}

/** Drop the whole cache (surface idle / window teardown). */
export function releaseThreadCache() {
  cache.clear();
}
