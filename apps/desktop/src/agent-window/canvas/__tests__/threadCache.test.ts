import { describe, expect, it, vi } from 'vitest';
import { harnessProjectThread, type HarnessTaskSection } from '../../../lib/api/harness';
import {
  THREAD_CACHE_BYTE_BUDGET,
  THREAD_CACHE_ENTRY_CAP,
  clearThreadCache,
  clearThreadCacheForThread,
  mergeThreadSections,
  preloadThreadProjection,
  readThreadCache,
  readThreadProjection,
  releaseThreadCache,
  threadCacheEntryBytes,
  threadCacheStats,
  withSavedSummary,
  writeThreadCache,
} from '../threadCache';

vi.mock('../../../lib/api/harness', () => ({ harnessProjectThread: vi.fn() }));

function section(id: string, seq: number, content?: string): HarnessTaskSection {
  return {
    session_id: id,
    task_seq: seq,
    goal: id,
    status: 'completed',
    started_at_ms: seq,
    ended_at_ms: seq + 1,
    turns_used: 1,
    files_changed: [],
    messages: content ? [{ seq: 1, ts: seq, role: 'assistant', content }] : [],
  };
}

describe('thread history', () => {
  it('keeps earlier replies when a refresh returns only the latest session or no messages', () => {
    const first = section('first', 1, 'First reply');
    const second = section('second', 2, 'Second reply');
    const history = mergeThreadSections([first], [second]);
    const refreshed = mergeThreadSections(history, [section('second', 2)]);
    expect(refreshed.flatMap((run) => run.messages.map((message) => message.content)))
      .toEqual(['First reply', 'Second reply']);
  });

  it('restores summary-only runs without duplicating an existing reply', () => {
    const saved = { ...section('first', 1), summary: 'Saved summary' };
    expect(withSavedSummary(saved).messages.map((message) => message.content)).toEqual(['Saved summary']);
    const complete = { ...section('second', 2, 'Full reply'), summary: 'Saved summary' };
    expect(withSavedSummary(complete)).toBe(complete);
  });

  it('never lets a refresh erase a saved reply with an empty placeholder', () => {
    const full = section('first', 1, 'The answer');
    const refreshed = {
      ...section('first', 1),
      status: 'running' as const,
      messages: [{ seq: 1, ts: 2, role: 'assistant' as const, content: '' }],
    };
    const merged = mergeThreadSections([full], [refreshed]);
    expect(merged[0].messages?.map((message) => message.content)).toEqual(['The answer']);
  });

  it('shares a cold read with the conversation view, then starts a fresh read after deselection', async () => {
    const original = section('first', 1, 'Cold preload');
    const newer = section('first', 1, 'Updated history');
    vi.mocked(harnessProjectThread).mockResolvedValueOnce([original]).mockResolvedValueOnce([newer]);

    const deselect = preloadThreadProjection('dir', 'thread', 'scope');
    expect(await readThreadProjection('dir', 'thread', undefined, 'scope')).toEqual([original]);
    expect(await readThreadProjection('dir', 'thread', undefined, 'scope')).toEqual([original]);
    expect(harnessProjectThread).toHaveBeenCalledTimes(1);

    deselect();
    expect(await readThreadProjection('dir', 'thread', undefined, 'scope')).toEqual([newer]);
    expect(harnessProjectThread).toHaveBeenCalledTimes(2);
  });

  it('drops a cached projection so Retry refetches instead of replaying bad state', () => {
    const key = 'clear:thread';
    writeThreadCache(key, { sections: [section('first', 1, 'Cached')] });
    expect(readThreadCache(key)).toBeTruthy();
    clearThreadCache(key);
    expect(readThreadCache(key)).toBeUndefined();
  });

  it('ignores null/undefined section entries in a persisted projection', () => {
    const good = section('first', 1, 'Good');
    const merged = mergeThreadSections(
      [null as unknown as HarnessTaskSection],
      [good, undefined as unknown as HarnessTaskSection],
    );
    expect(merged.map((item) => item.session_id)).toEqual(['first']);
    expect(withSavedSummary(null as unknown as HarnessTaskSection)).toBeNull();
  });
});

describe('thread cache bounds', () => {
  it('keeps at most the entry cap, evicting the oldest projection', () => {
    releaseThreadCache();
    for (let index = 0; index < THREAD_CACHE_ENTRY_CAP + 4; index += 1) {
      writeThreadCache(`["C:/p","t${index}"]`, { sections: [section(`s${index}`, index, 'x')] });
    }
    const stats = threadCacheStats();
    expect(stats.entries).toBe(THREAD_CACHE_ENTRY_CAP);
    expect(readThreadCache('["C:/p","t0"]')).toBeUndefined();
    expect(readThreadCache(`["C:/p","t${THREAD_CACHE_ENTRY_CAP + 3}"]`)).toBeTruthy();
    releaseThreadCache();
  });

  it('evicts by byte budget as well as entry count', () => {
    releaseThreadCache();
    // One message just over half the budget: two fit, the third must evict.
    const half = Math.ceil(THREAD_CACHE_BYTE_BUDGET / 2 / 2) + 1024;
    const big = 'x'.repeat(half);
    writeThreadCache('a', { sections: [section('a', 1, big)] });
    writeThreadCache('b', { sections: [section('b', 2, big)] });
    writeThreadCache('c', { sections: [section('c', 3, big)] });
    const stats = threadCacheStats();
    expect(stats.bytes).toBeLessThanOrEqual(THREAD_CACHE_BYTE_BUDGET);
    // The newest entry always survives; the oldest is gone.
    expect(readThreadCache('c')).toBeTruthy();
    expect(readThreadCache('a')).toBeUndefined();
    releaseThreadCache();
  });

  it('keeps the newest entry even when it alone exceeds the budget', () => {
    releaseThreadCache();
    const huge = 'x'.repeat(THREAD_CACHE_BYTE_BUDGET);
    writeThreadCache('small', { sections: [section('small', 1, 'x')] });
    writeThreadCache('huge', { sections: [section('huge', 2, huge)] });
    expect(readThreadCache('huge')).toBeTruthy();
    expect(readThreadCache('small')).toBeUndefined();
    releaseThreadCache();
  });

  it('estimates bytes from content instead of object identity', () => {
    const small = threadCacheEntryBytes({ sections: [section('a', 1, 'short')] });
    const large = threadCacheEntryBytes({ sections: [section('a', 1, 'x'.repeat(10_000))] });
    expect(large).toBeGreaterThan(small + 10_000);
  });

  it('drops only one thread in clearThreadCacheForThread', () => {
    releaseThreadCache();
    writeThreadCache('["C:/p","t1"]', { sections: [section('a', 1, 'one')] });
    writeThreadCache('["C:/p","t2"]', { sections: [section('b', 2, 'two')] });
    clearThreadCacheForThread('t1');
    expect(readThreadCache('["C:/p","t1"]')).toBeUndefined();
    expect(readThreadCache('["C:/p","t2"]')).toBeTruthy();
    // A non-thread key is left alone instead of throwing.
    writeThreadCache('plain', { sections: [] });
    clearThreadCacheForThread('t1');
    expect(readThreadCache('plain')).toBeTruthy();
    releaseThreadCache();
  });

  it('releaseThreadCache drops every projection', () => {
    writeThreadCache('a', { sections: [] });
    writeThreadCache('b', { sections: [] });
    releaseThreadCache();
    expect(threadCacheStats()).toEqual({ entries: 0, bytes: 0 });
  });
});
