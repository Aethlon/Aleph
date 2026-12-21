/**
 * The shared IPC cache is keyed by caller-chosen strings (project paths, ids).
 * It must stay useful for concurrent reads without retaining one entry per key
 * forever.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { CACHE_MAX_ENTRIES, cached, invalidateCache } from '../cache';

afterEach(() => {
  invalidateCache();
  vi.useRealTimers();
});

describe('api cache', () => {
  it('shares one in-flight promise between concurrent callers', async () => {
    const fetcher = vi.fn(async () => ({ value: 1 }));
    const [a, b] = await Promise.all([
      cached('k', 1000, fetcher),
      cached('k', 1000, fetcher),
    ]);
    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(a).toBe(b);
  });

  it('evicts a rejected entry so the next call retries', async () => {
    const fetcher = vi
      .fn()
      .mockRejectedValueOnce(new Error('boom'))
      .mockResolvedValueOnce('ok');
    await expect(cached('k', 1000, fetcher)).rejects.toThrow('boom');
    await expect(cached('k', 1000, fetcher)).resolves.toBe('ok');
    expect(fetcher).toHaveBeenCalledTimes(2);
  });

  it('does not grow past the cap', async () => {
    const fetcher = vi.fn(async () => 'v');
    for (let i = 0; i < CACHE_MAX_ENTRIES + 5; i += 1) {
      await cached(`key-${i}`, 60_000, fetcher);
    }
    // The oldest keys were evicted; asking again goes back to the fetcher.
    await cached('key-0', 60_000, fetcher);
    expect(fetcher).toHaveBeenCalledTimes(CACHE_MAX_ENTRIES + 6);
  });

  it('drops expired entries before evicting fresh ones', async () => {
    vi.useFakeTimers();
    vi.setSystemTime(0);
    const fetcher = vi.fn(async () => 'v');
    await cached('expired', 10, fetcher);
    await cached('fresh', 60_000, fetcher);
    vi.setSystemTime(1000);
    // One short of the cap: the expired entry must make room, not `fresh`.
    for (let i = 0; i < CACHE_MAX_ENTRIES - 1; i += 1) {
      await cached(`fill-${i}`, 60_000, fetcher);
    }
    await cached('fresh', 60_000, fetcher);
    expect(fetcher).toHaveBeenCalledTimes(2 + CACHE_MAX_ENTRIES - 1);
  });
});
