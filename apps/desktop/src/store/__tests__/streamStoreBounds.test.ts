/**
 * Live stream entries are per-message scratch space. The cap keeps a missed
 * clear from turning the record into a second, unbounded copy of the chat.
 */
import { describe, expect, it } from 'vitest';
import { pruneStreamEntries, STREAM_ENTRY_CAP } from '../streamStore';

const entry = (streaming: boolean) => ({ parts: [], streaming });

describe('stream entry bounds', () => {
  it('keeps the record identity when under the cap', () => {
    const entries = { 1: entry(false), 2: entry(true) };
    expect(pruneStreamEntries(entries)).toBe(entries);
  });

  it('evicts the oldest finished entries first', () => {
    const entries: Record<number, ReturnType<typeof entry>> = {};
    for (let id = 1; id <= STREAM_ENTRY_CAP + 4; id += 1) entries[id] = entry(false);
    const pruned = pruneStreamEntries(entries);
    expect(Object.keys(pruned)).toHaveLength(STREAM_ENTRY_CAP);
    expect(pruned[1]).toBeUndefined();
    expect(pruned[STREAM_ENTRY_CAP + 4]).toBeDefined();
  });

  it('never evicts a live stream while a finished entry can go', () => {
    const entries: Record<number, ReturnType<typeof entry>> = { 1: entry(true) };
    for (let id = 2; id <= STREAM_ENTRY_CAP + 1; id += 1) entries[id] = entry(false);
    const pruned = pruneStreamEntries(entries);
    expect(pruned[1]).toBeDefined();
    expect(Object.keys(pruned)).toHaveLength(STREAM_ENTRY_CAP);
  });

  it('falls back to evicting the oldest live entries when all are streaming', () => {
    const entries: Record<number, ReturnType<typeof entry>> = {};
    for (let id = 1; id <= STREAM_ENTRY_CAP + 2; id += 1) entries[id] = entry(true);
    const pruned = pruneStreamEntries(entries);
    expect(Object.keys(pruned)).toHaveLength(STREAM_ENTRY_CAP);
    expect(pruned[1]).toBeUndefined();
    expect(pruned[STREAM_ENTRY_CAP + 2]).toBeDefined();
  });
});
