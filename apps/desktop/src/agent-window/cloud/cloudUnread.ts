import type { ThreadSummary } from '@aleph/ui';
import { createCloudTransport } from '../../lib/transport/cloud';

const { invoke } = createCloudTransport();

/** localStorage key holding the max cloud thread timestamp the user has seen. */
export const CLOUD_SEEN_KEY = 'haru:cloud-seen-v1';

function threadAt(thread: {
  last_activity_at?: string | null;
  updated_at?: string | null;
}): number {
  const raw = thread.last_activity_at ?? thread.updated_at ?? '';
  const ts = Date.parse(raw);
  return Number.isFinite(ts) ? ts : 0;
}

export function readCloudSeen(): number {
  try {
    const raw = localStorage.getItem(CLOUD_SEEN_KEY);
    const value = raw ? Number(raw) : 0;
    return Number.isFinite(value) && value > 0 ? value : 0;
  } catch {
    return 0;
  }
}

export function writeCloudSeen(ms: number): void {
  try {
    localStorage.setItem(CLOUD_SEEN_KEY, String(ms));
  } catch {
    /* preference storage can be unavailable; badges still clear in-memory */
  }
}

/**
 * Mark every currently visible cloud task as seen. Stores the newest activity
 * timestamp rather than the local clock so clock skew between the desktop and
 * the cloud database cannot hide fresh tasks.
 */
export function markCloudSeen(threads: ThreadSummary[]): number {
  const max = threads.reduce((acc, thread) => Math.max(acc, threadAt(thread)), 0);
  const next = Math.max(readCloudSeen(), max);
  writeCloudSeen(next);
  return next;
}

/** Count cloud tasks with activity newer than the last time Cloud was opened. */
export async function cloudUnreadCount(
  seenAt: number = readCloudSeen(),
): Promise<number> {
  try {
    const rows = await invoke<ThreadSummary[]>('thread_list');
    if (!Array.isArray(rows)) return 0;
    return rows.filter((thread) => threadAt(thread) > seenAt).length;
  } catch {
    return 0;
  }
}
