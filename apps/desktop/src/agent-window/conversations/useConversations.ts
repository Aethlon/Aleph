import { useEffect, useMemo } from 'react';
import {
  harnessListQueue,
  harnessListSessions,
  type HarnessQueuedTask,
  type HarnessSession,
} from '../../lib/api/harness';
import { useHaruStore, type Project } from '../../store/haruStore';
import { isConfirmedLiveRun, useAgentRunStore, type AgentRun } from '../../store/agentRunStore';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import { compactSessionRow, useAgentWindowStore, type PendingConversation } from '../agentStore';

/**
 * Cross-project conversation loading for the agent window rail.
 * Groups `harness_list_sessions` rows by project dir (recent-first) and
 * merges optimistic pending entries until the backend list catches up.
 */

export interface ConversationItem {
  /** Latest session in the thread; used for abort/status. */
  sessionId: string;
  /** Durable thread key; the UI selection is this, not a single session. */
  threadId: string;
  /** Every session that contributed turns to this thread. */
  sessionIds: string[];
  dir: string;
  /** Isolated checkout for this thread, if it has one. */
  worktree?: string;
  worktreeBranch?: string;
  /** Saved SSH profile this thread uses for remote tools, if any. */
  remoteServerId?: string;
  /** Run mode of the latest session; `general` threads stay in General chat. */
  mode?: string;
  title: string;
  status: string;
  provider?: string | null;
  model?: string | null;
  startedAtMs: number;
  /** Latest activity timestamp, for History ordering/labels. */
  updatedAtMs?: number;
  running: boolean;
  /** Follow-ups queued behind the live run, if any. */
  queuedCount?: number;
  pending?: boolean;
}

export interface ProjectConversationGroup {
  dir: string;
  project: Project | null;
  label: string;
  lastActivity: number;
  items: ConversationItem[];
}

const RUNNING_STATUSES = new Set(['running', 'queued', 'starting']);
const TERMINAL_STATUSES = new Set([
  'completed',
  'done',
  'failed',
  'error',
  'interrupted',
  'aborted',
  'cancelled',
]);
const SESSION_CACHE_KEY = 'haru-agent-sessions-v1';

/**
 * A just-accepted session can briefly be absent from the list while the
 * backend is still registering it. The optimistic row is kept for this long so
 * a slow start never looks like a lost send. Queue rows are different: the
 * queue endpoint is authoritative and is mirrored exactly.
 */
const PENDING_SESSION_GRACE_MS = 15_000;
const PENDING_PLACEHOLDER_GRACE_MS = 120_000;

export function isLiveSession(row: Pick<HarnessSession, 'status'>): boolean {
  return RUNNING_STATUSES.has((row.status ?? '').toLowerCase());
}

export function readSessionCache(): HarnessSession[] {
  try {
    const raw = localStorage.getItem(SESSION_CACHE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    // A cached `running`/`queued` row belongs to a process that died with the
    // app. The backend normalizes those to `interrupted` on the first list,
    // but the cache paints before that, so normalize during parse too — an
    // honest first paint beats a running dot for a session that isn't there.
    return (parsed.slice(0, 240) as HarnessSession[]).map((row) => {
      const status = row?.status;
      return typeof status === 'string' && RUNNING_STATUSES.has(status.toLowerCase())
        ? { ...row, status: 'interrupted' }
        : row;
    });
  } catch {
    return [];
  }
}

function writeSessionCache(sessions: HarnessSession[]): void {
  try {
    localStorage.setItem(
      SESSION_CACHE_KEY,
      JSON.stringify(sessions.slice(0, 240).map(compactSessionRow)),
    );
  } catch {
    /* cache is an optimisation; a full quota must not break the rail */
  }
}

/**
 * Session lifecycle events that change the rail's rows. The previous 5 s
 * interval was both too slow to feel live and actively wasteful: every tick
 * listed every session in every project. The backend already publishes each
 * of these, so the rail refreshes on the transition that changed it and stays
 * quiet otherwise.
 */
const RAIL_EVENTS = [
  'session.step.started',
  'session.step.ended',
  'session.text.ended',
  'session.finish',
  'session.error',
  'session.plan.awaiting',
  'agent-stream:queued',
  'agent-stream:queued_started',
  'agent-stream:queued_failed',
  'agent-stream:queued_cancelled',
  'agent-stream:queue_full',
] as const;

/**
 * Absolute session timestamp. A relative "3d ago" is compact but cannot be
 * acted on: two threads from the same week look identical and the user cannot
 * tell whether a cleanup will touch today's work or last month's. Rows show the
 * real date and time, with the year only when it is not the current one.
 */
export function formatSessionTime(ts: number): string {
  if (!Number.isFinite(ts) || ts <= 0) return 'Unknown time';
  const date = new Date(ts);
  if (Number.isNaN(date.getTime())) return 'Unknown time';
  const sameYear = date.getFullYear() === new Date().getFullYear();
  return new Intl.DateTimeFormat(undefined, {
    ...(sameYear ? {} : { year: 'numeric' as const }),
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  }).format(date);
}

function toItems(
  sessions: HarnessSession[],
  liveRunningIds: Set<string>,
): ConversationItem[] {
  const byThread = new Map<string, HarnessSession[]>();
  for (const session of sessions) {
    const key = session.thread_id || session.session_id;
    const group = byThread.get(key);
    if (group) group.push(session);
    else byThread.set(key, [session]);
  }

  const items: ConversationItem[] = [];
  for (const [threadId, group] of byThread) {
    group.sort((a, b) => a.started_at_ms - b.started_at_ms);
    const first = group[0];
    const latest = group[group.length - 1];
    items.push({
      sessionId: latest.session_id,
      threadId,
      sessionIds: group.map((s) => s.session_id),
      dir: latest.dir,
      worktree: latest.worktree ?? undefined,
      worktreeBranch: latest.worktree_branch ?? undefined,
      remoteServerId: latest.remote_server_id ?? first.remote_server_id ?? undefined,
      mode: latest.mode,
      // The first prompt is the thread's title; follow-ups are turns in it.
      title: (first.prompt || first.current_stage || threadId).trim(),
      status: latest.status,
      provider: latest.provider,
      model: latest.model,
      startedAtMs: first.started_at_ms,
      updatedAtMs:
        latest.ended_at_ms ??
        latest.started_at_ms ??
        first.ended_at_ms ??
        first.started_at_ms,
      // A live sub-agent run may keep the parent row pulsing, but a durable
      // `Running` row from a crashed process must never do so. `isConfirmedLiveRun`
      // rejects rehydrated (source `load`) rows; a terminal session status always
      // wins over a stale run mirror.
      running: group.some((s) => {
        const status = (s.status ?? '').toLowerCase();
        return (
          RUNNING_STATUSES.has(status) ||
          (liveRunningIds.has(s.session_id) && !TERMINAL_STATUSES.has(status))
        );
      }),
    });
  }
  return items;
}

function pendingToItem(p: PendingConversation): ConversationItem {
  const starting = p.sessionId.startsWith('pending-');
  const queued = p.sessionId.startsWith('queued-');
  return {
    sessionId: p.sessionId,
    threadId: p.threadId ?? p.sessionId,
    sessionIds: [p.sessionId],
    dir: p.dir,
    worktree: p.worktree,
    worktreeBranch: p.worktreeBranch,
    remoteServerId: p.remoteServerId,
    mode: p.mode,
    title: p.prompt.trim(),
    status: starting ? 'starting' : queued ? 'queued' : 'running',
    startedAtMs: p.ts,
    updatedAtMs: p.ts,
    running: true,
    pending: starting || queued,
  };
}

export function groupConversations(
  sessions: HarnessSession[],
  pending: PendingConversation[],
  projects: Project[],
  runs: AgentRun[] = useAgentRunStore.getState().runs,
): ProjectConversationGroup[] {
  const liveRunningIds = new Set<string>();
  for (const r of runs) {
    if (r.parentSessionId && isConfirmedLiveRun(r)) liveRunningIds.add(r.parentSessionId);
  }

  const merged = new Map<string, ConversationItem>();
  for (const item of toItems(sessions, liveRunningIds)) merged.set(item.threadId, item);
  for (const item of pending.map(pendingToItem)) {
    const existing = merged.get(item.threadId);
    if (existing) {
      if (existing.sessionIds.includes(item.sessionId)) continue;
      if (!item.pending) {
        if (existing.pending || !existing.running) {
          existing.sessionId = item.sessionId;
          existing.sessionIds.push(item.sessionId);
          existing.worktree = item.worktree ?? existing.worktree;
          existing.worktreeBranch = item.worktreeBranch ?? existing.worktreeBranch;
          existing.remoteServerId = item.remoteServerId ?? existing.remoteServerId;
          existing.status = item.status;
          existing.running = true;
          existing.pending = false;
        }
        continue;
      }
      if (item.status !== 'queued') continue;
      // A queued follow-up belongs to the same rail row; count it instead of
      // hiding it behind a second conversation.
      existing.queuedCount = (existing.queuedCount ?? 0) + 1;
    } else {
      merged.set(item.threadId, item);
    }
  }

  const byDir = new Map<string, ConversationItem[]>();
  for (const item of merged.values()) {
    const list = byDir.get(item.dir);
    if (list) list.push(item);
    else byDir.set(item.dir, [item]);
  }

  const groups: ProjectConversationGroup[] = [];
  for (const [dir, list] of byDir) {
    list.sort((a, b) => b.startedAtMs - a.startedAtMs);
    const project = projects.find((p) => p.path === dir) ?? null;
    groups.push({
      dir,
      project,
      label: project?.name ?? dir.split(/[/\\]/).pop() ?? dir,
      lastActivity: list[0]?.startedAtMs ?? 0,
      items: list,
    });
  }
  // Known projects first (recent-first), unknown dirs after.
  groups.sort((a, b) => {
    const pa = a.project ? a.project.last_opened_at || a.lastActivity : a.lastActivity - 1e15;
    const pb = b.project ? b.project.last_opened_at || b.lastActivity : b.lastActivity - 1e15;
    return pb - pa;
  });
  return groups;
}

export function restoreConversationCache() {
  const cached = readSessionCache();
  if (cached.length > 0) useAgentWindowStore.getState().setSessions(cached);
}

function dropCoveredPending() {
  const { sessions, pending, dropPending } = useAgentWindowStore.getState();
  for (const p of pending) {
    const threadId = p.threadId ?? p.sessionId;
    const covered = p.sessionId.startsWith('queued-')
      ? sessions.some((s) => (s.thread_id || s.session_id) === threadId && s.started_at_ms > p.ts)
      : sessions.some((s) => s.session_id === p.sessionId);
    if (covered) dropPending(p.sessionId);
  }
}

let refreshInFlight: Promise<void> | undefined;
let refreshAgain = false;
let mirroredQueueIds = new Set<string>();
let railLiveMarked = false;
let reconcileInFlight: Promise<RunReconcileSnapshot> | undefined;
/**
 * Monotonic token for authoritative reads. A list request can start before a
 * run finishes and resolve after a newer reconciliation; without this guard the
 * older snapshot would put a terminal session back into `running` and re-arm the
 * composer's Steer mode.
 */
let authorityReadSeq = 0;

/** Cold-launch measurement only: mark the first network rail list settle. */
function markRailLiveOnce(): void {
  if (railLiveMarked) return;
  railLiveMarked = true;
  performance.mark('haru:rail-live');
}

/** Mirror the authoritative queue exactly: add missing rows, drop ended ones. */
function applyQueueSnapshot(queued: HarnessQueuedTask[]): void {
  const ids = new Set(queued.map((row) => row.id));
  const { dropPending, addPending } = useAgentWindowStore.getState();
  for (const id of mirroredQueueIds) {
    if (!ids.has(id)) dropPending(id);
  }
  mirroredQueueIds = ids;
  for (const q of queued) {
    const { pending } = useAgentWindowStore.getState();
    if (pending.some((p) => p.sessionId === q.id)) continue;
    addPending({
      sessionId: q.id,
      threadId: q.thread_id ?? q.id,
      dir: q.dir,
      remoteServerId: q.remote_server_id ?? undefined,
      prompt: q.prompt,
      ts: q.queued_at_ms,
    });
  }
  dropCoveredPending();
}

/**
 * Drop optimistic rows the authoritative list/queue no longer supports.
 *
 * A real session may be missing for a moment while the backend registers it, so
 * it gets a short grace. A `pending-*` placeholder is only used while
 * `harness_start_task` is in flight; if that call died the row must not keep the
 * composer in Steer mode forever.
 */
function dropStalePending(
  sessions: HarnessSession[],
  queuedIds: ReadonlySet<string>,
  authorityAt = 0,
): void {
  const now = Date.now();
  const sessionIds = new Set(sessions.map((row) => row.session_id));
  const { pending, dropPending } = useAgentWindowStore.getState();
  for (const p of pending) {
    const age = now - p.ts;
    if (p.sessionId.startsWith('pending-')) {
      if (age > PENDING_PLACEHOLDER_GRACE_MS) dropPending(p.sessionId);
    } else if (p.sessionId.startsWith('queued-')) {
      if (!queuedIds.has(p.sessionId)) dropPending(p.sessionId);
    } else if (
      !sessionIds.has(p.sessionId) &&
      // A row that existed before the authoritative read started and is absent
      // from that read is already proven terminal; a row created while the read
      // was in flight gets the normal grace so a fast start is not erased.
      (p.ts <= authorityAt || age > PENDING_SESSION_GRACE_MS)
    ) {
      dropPending(p.sessionId);
    }
  }
}

export interface RunReconcileSnapshot {
  at: number;
  sessions: HarnessSession[];
  queue: HarnessQueuedTask[];
  liveThreadIds: Set<string>;
  queuedThreadIds: Set<string>;
}

function threadKeyOf(row: { thread_id?: string | null; session_id?: string; id?: string }): string {
  return row.thread_id || row.session_id || row.id || '';
}

function snapshotOf(sessions: HarnessSession[], queue: HarnessQueuedTask[]): RunReconcileSnapshot {
  return {
    at: Date.now(),
    sessions,
    queue,
    liveThreadIds: new Set(
      sessions.filter(isLiveSession).map((row) => threadKeyOf(row)).filter(Boolean),
    ),
    queuedThreadIds: new Set(
      queue.map((row) => row.thread_id ?? row.id).filter(Boolean),
    ),
  };
}

function applyAuthority(
  sessions: HarnessSession[],
  queue: HarnessQueuedTask[],
  authorityAt = 0,
): void {
  const store = useAgentWindowStore.getState();
  store.setSessions(sessions);
  store.setSessionsLoading(false);
  writeSessionCache(sessions);
  applyQueueSnapshot(queue);
  dropCoveredPending();
  dropStalePending(sessions, new Set(queue.map((row) => row.id)), authorityAt);
}

/**
 * Read the authoritative session list + queue and reconcile the local mirrors.
 *
 * This is the recovery path for a missed `session.finish`: the backend
 * normalizes orphaned `running` rows to `interrupted`, so a fresh list is
 * enough to prove the run is terminal. It deliberately does not auto-start a
 * queued follow-up — the queue is surfaced to the user instead, and the backend
 * still owns auto-start after a real finish.
 */
export function reconcileRunState(): Promise<RunReconcileSnapshot> {
  if (reconcileInFlight) return reconcileInFlight;
  const token = ++authorityReadSeq;
  const readStartedAt = Date.now();
  const run = Promise.all([harnessListSessions(), harnessListQueue()])
    .then(([sessions, queue]) => {
      const nextSessions = sessions ?? [];
      const nextQueue = queue ?? [];
      if (token === authorityReadSeq) {
        applyAuthority(nextSessions, nextQueue, readStartedAt);
      }
      return snapshotOf(nextSessions, nextQueue);
    })
    .finally(() => {
      reconcileInFlight = undefined;
    });
  reconcileInFlight = run;
  return run;
}

export function refreshConversations(): Promise<void> {
  if (refreshInFlight) {
    refreshAgain = true;
    return refreshInFlight;
  }

  const token = ++authorityReadSeq;
  // Publish rail rows as soon as they arrive. A slow queue read only delays
  // the queued badges, and a new refresh cannot be overwritten by an old one.
  const sessionsRead = harnessListSessions()
    .then((list) => {
      if (token === authorityReadSeq) {
        useAgentWindowStore.getState().setSessions(list);
        writeSessionCache(list);
        dropCoveredPending();
      }
      return list;
    })
    .catch((error: unknown) => {
      console.warn('[haru-agent] harness_list_sessions failed', error);
      return null;
    })
    .finally(() => useAgentWindowStore.getState().setSessionsLoading(false))
    .finally(markRailLiveOnce);

  const queueRead = harnessListQueue()
    .then((queued) => {
      if (token === authorityReadSeq) applyQueueSnapshot(queued);
      return queued;
    })
    .catch(() => null);

  refreshInFlight = Promise.all([sessionsRead, queueRead]).then(([sessions, queue]) => {
    if (sessions && queue && token === authorityReadSeq) {
      dropStalePending(sessions, new Set(queue.map((row) => row.id)));
    }
    refreshInFlight = undefined;
    if (refreshAgain) {
      refreshAgain = false;
      return refreshConversations();
    }
  });
  return refreshInFlight;
}

/**
 * One rail-event subscription for the whole document.
 *
 * The ADE workspace and the IDE chat both call `useConversations` and both stay
 * mounted, so the old per-hook effect registered the same RAIL_EVENTS (and the
 * focus repair) twice: every event scheduled two refreshes and the hidden
 * surface reacted to the visible one. A refcounted singleton keeps exactly one
 * listener set alive while at least one surface needs it.
 */
let railSubscribers = 0;
let railRelease: (() => void) | null = null;

function acquireRailSubscription(): () => void {
  if (railSubscribers === 0) {
    let timer: number | null = null;
    const schedule = () => {
      if (timer !== null) return;
      timer = window.setTimeout(() => {
        timer = null;
        void refreshConversations();
      }, 200);
    };

    const unsubs = RAIL_EVENTS.map((name) => globalEventBus.on(name, schedule));
    // A hidden/minimised window misses nothing (the bridge still forwards),
    // but a wake is the cheap bounded repair for anything dropped while
    // suspended or offline. There is no fixed interval: no events, no reads.
    const onFocus = () => schedule();
    const onVisible = () => {
      if (document.visibilityState === 'visible') schedule();
    };
    window.addEventListener('focus', onFocus);
    window.addEventListener('online', onFocus);
    document.addEventListener('visibilitychange', onVisible);

    railRelease = () => {
      if (timer !== null) window.clearTimeout(timer);
      for (const off of unsubs) off();
      window.removeEventListener('focus', onFocus);
      window.removeEventListener('online', onFocus);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }
  railSubscribers += 1;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    railSubscribers = Math.max(0, railSubscribers - 1);
    if (railSubscribers === 0) {
      railRelease?.();
      railRelease = null;
    }
  };
}

export function useConversations() {
  const projects = useHaruStore((s) => s.projects);
  const sessions = useAgentWindowStore((s) => s.sessions);
  const sessionsLoading = useAgentWindowStore((s) => s.sessionsLoading);
  const pending = useAgentWindowStore((s) => s.pending);
  const runs = useAgentRunStore((s) => s.runs);

  useEffect(() => {
    const release = acquireRailSubscription();
    // The workspace mounts only after the auth gate verifies the account.
    // Refresh on mount so sessions/bots/rooms load even when the pre-mount
    // boot read raced the backend or the previous account's state was cleared.
    void refreshConversations();
    return release;
  }, []);

  const groups = useMemo(
    () => groupConversations(sessions, pending, projects, runs),
    [sessions, pending, projects, runs],
  );

  const flat = useMemo(() => groups.flatMap((g) => g.items), [groups]);
  return { groups, flat, loading: sessionsLoading && groups.length === 0, refresh: refreshConversations };
}
