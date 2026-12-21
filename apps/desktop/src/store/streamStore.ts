import { create } from 'zustand';
import type { MessagePart } from '../lib/agent/stream/types';

/**
 * Live stream entries are keyed by message id and are only needed while a
 * message is streaming (the finished message lives in the chat store). The
 * cap is a safety net for a long session where a completion path forgets to
 * clear one: without it the record grows with every streamed message.
 */
export const STREAM_ENTRY_CAP = 64;

interface LiveStreamEntry {
  parts: MessagePart[];
  streaming: boolean;
}

interface StreamStore {
  entries: Record<number, LiveStreamEntry>;
  setParts: (msgId: number, parts: MessagePart[], streaming: boolean) => void;
  clearEntry: (msgId: number) => void;
  getEntry: (msgId: number) => LiveStreamEntry | null;
}

/**
 * Evict the oldest non-streaming entries beyond `cap`. Message ids increase
 * monotonically, so the lowest keys are the oldest. A still-streaming entry is
 * never evicted while a finished one can go instead.
 */
export function pruneStreamEntries(
  entries: Record<number, LiveStreamEntry>,
  cap: number = STREAM_ENTRY_CAP,
): Record<number, LiveStreamEntry> {
  const ids = Object.keys(entries).map(Number).sort((a, b) => a - b);
  let overflow = ids.length - cap;
  if (overflow <= 0) return entries;
  const next = { ...entries };
  for (const id of ids) {
    if (overflow <= 0) break;
    if (next[id]?.streaming) continue;
    delete next[id];
    overflow -= 1;
  }
  // Every remaining entry is live: keep the newest `cap` rather than grow.
  for (const id of ids) {
    if (overflow <= 0) break;
    if (!(id in next)) continue;
    delete next[id];
    overflow -= 1;
  }
  return next;
}

export const useStreamStore = create<StreamStore>((set, get) => ({
  entries: {},
  setParts: (msgId, parts, streaming) =>
    set((s) => ({
      entries: pruneStreamEntries({ ...s.entries, [msgId]: { parts, streaming } }),
    })),
  clearEntry: (msgId) =>
    set((s) => {
      if (!(msgId in s.entries)) return s;
      const entries = { ...s.entries };
      delete entries[msgId];
      return { entries };
    }),
  getEntry: (msgId) => get().entries[msgId] ?? null,
}));
