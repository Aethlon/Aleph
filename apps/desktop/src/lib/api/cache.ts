// Tiny promise TTL cache for IPC reads that are safe to serve stale
// (e.g. the Settings Providers tab). Concurrent callers share one in-flight
// promise; a rejection evicts the entry so the next call retries.

interface CacheEntry {
  promise: Promise<unknown>;
  expiresAt: number;
}

/**
 * Hard entry cap. Keys are caller-chosen strings (often project paths or ids),
 * so a long session that visits many projects would otherwise keep one entry
 * per key forever: expired entries were only removed when looked up again.
 */
export const CACHE_MAX_ENTRIES = 64;

const entries = new Map<string, CacheEntry>();

/** Drop expired entries first, then the oldest insertions, down to the cap. */
function prune(now: number): void {
  if (entries.size <= CACHE_MAX_ENTRIES) return;
  for (const [key, entry] of entries) {
    if (entry.expiresAt <= now) entries.delete(key);
  }
  while (entries.size > CACHE_MAX_ENTRIES) {
    const oldest = entries.keys().next().value;
    if (oldest === undefined) break;
    entries.delete(oldest);
  }
}

export function cached<T>(key: string, ttlMs: number, fetcher: () => Promise<T>): Promise<T> {
  const now = Date.now();
  const hit = entries.get(key);
  if (hit && hit.expiresAt > now) {
    return hit.promise as Promise<T>;
  }
  const promise = fetcher().catch((err) => {
    entries.delete(key);
    throw err;
  });
  entries.set(key, { promise, expiresAt: now + ttlMs });
  prune(now);
  return promise as Promise<T>;
}

export function invalidateCache(key?: string): void {
  if (key === undefined) {
    entries.clear();
  } else {
    entries.delete(key);
  }
}
