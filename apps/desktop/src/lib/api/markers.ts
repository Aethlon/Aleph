import { invoke } from '../transport';

export type ThreadMarkerKind = 'profile' | 'compaction' | 'artifact' | 'plan' | 'instructions';

export interface ThreadMarker {
  id: string;
  thread_id: string;
  session_id: string | null;
  kind: ThreadMarkerKind | string;
  payload: Record<string, unknown>;
  created_at_ms: number;
}

export async function harnessThreadMarkerAdd(opts: {
  threadId: string;
  sessionId?: string | null;
  kind: ThreadMarkerKind | string;
  payload: Record<string, unknown>;
}): Promise<ThreadMarker> {
  return invoke<ThreadMarker>('harness_thread_marker_add', {
    threadId: opts.threadId,
    sessionId: opts.sessionId ?? null,
    kind: opts.kind,
    payload: opts.payload,
  });
}

export async function harnessThreadMarkerList(threadId: string): Promise<ThreadMarker[]> {
  return invoke<ThreadMarker[]>('harness_thread_marker_list', { threadId });
}
