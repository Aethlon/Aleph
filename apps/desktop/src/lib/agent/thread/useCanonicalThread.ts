import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  harnessAbort,
  harnessCancelQueued,
  harnessHistory,
  harnessProjectThread,
  harnessSendSteer,
  harnessStartTask,
  type HarnessTaskSection,
} from '../../api/harness';
import { useAgentWindowStore } from '../../../agent-window/agentStore';
import { useAgentPrefs } from '../../../agent-window/prefs';
import {
  restoreConversationCache,
  useConversations,
  type ConversationItem,
} from '../../../agent-window/conversations/useConversations';
import {
  useRunReconciliation,
  type RunReconcilePhase,
} from '../../../agent-window/conversations/runReconciliation';
import { mergeThreadSections, withSavedSummary } from '../../../agent-window/canvas/threadCache';
import { useStore } from '../../../store';
import { useSurfaceSwitch } from '../../surfaceContext';
import { globalEventBus } from '../stream/event-bus';
import {
  hasThreadIntent,
  migrateLegacyThreadSelection,
  selectedThreadFor,
  useThreadSelection,
} from './threadSelection';
import { useThreadActivity } from './threadActivity';
import { acquireThreadSend, duplicateSendMessage } from './sendGuard';
import { buildThreadHistory } from './threadHistory';

export interface CanonicalThreadMessage {
  id: string;
  role: 'user' | 'assistant' | 'system';
  content: string;
  timestamp: number;
  sessionId: string;
  status: 'done' | 'failed' | 'running' | 'pending';
  live?: boolean;
}

export interface CanonicalThreadSummary {
  threadId: string;
  title: string;
  status: string;
  running: boolean;
  startedAtMs: number;
  queuedCount: number;
  worktree: string | null;
  remoteServerId: string | null;
  pending: boolean;
}

export interface CanonicalQueueEntry {
  id: string;
  prompt: string;
  ts: number;
}

export interface CanonicalSendResult {
  ok: boolean;
  status: 'started' | 'queued' | 'steered' | 'undelivered' | 'error';
  error?: string;
  sessionId?: string;
}

export interface CanonicalThread {
  projectDir: string | null;
  threadId: string | null;
  thread: CanonicalThreadSummary | null;
  threads: CanonicalThreadSummary[];
  messages: CanonicalThreadMessage[];
  lastUserPrompt: string;
  liveText: string;
  liveTool: string | null;
  queue: CanonicalQueueEntry[];
  running: boolean;
  /** Running and not proven terminal/unknown by reconciliation. */
  canSteer: boolean;
  busy: boolean;
  loading: boolean;
  error: string | null;
  unavailable: boolean;
  reconcilePhase: RunReconcilePhase;
  reconcileChecking: boolean;
  reconcileError: string | null;
  checkStatus: () => Promise<void>;
  draftKey: string;
  selectThread: (threadId: string | null) => void;
  startNewThread: () => void;
  send: (
    text: string,
    meta?: { skills?: string[] },
    opts?: { queue?: boolean },
  ) => Promise<CanonicalSendResult>;
  steer: (text: string) => Promise<CanonicalSendResult>;
  stop: () => Promise<void>;
  cancelQueued: (id: string) => Promise<void>;
  refresh: () => Promise<void>;
}

function errorText(cause: unknown): string {
  const text = cause instanceof Error ? cause.message : typeof cause === 'string' ? cause : '';
  return text.trim() || 'The request could not be completed.';
}

function asText(value: unknown): string {
  return typeof value === 'string' ? value : value == null ? '' : String(value);
}

function newThreadId(): string {
  return typeof crypto !== 'undefined' && 'randomUUID' in crypto
    ? crypto.randomUUID()
    : `thread-${Date.now().toString(36)}`;
}

function threadIdOf(item: { thread_id?: string | null; session_id: string }): string {
  return item.thread_id || item.session_id;
}

function toSummary(item: ConversationItem): CanonicalThreadSummary {
  return {
    threadId: item.threadId,
    title: item.title || item.threadId,
    status: item.status,
    running: item.running,
    startedAtMs: item.startedAtMs,
    queuedCount: item.queuedCount ?? 0,
    worktree: item.worktree ?? null,
    remoteServerId: item.remoteServerId ?? null,
    pending: Boolean(item.pending),
  };
}

function sectionMessages(sections: HarnessTaskSection[]): CanonicalThreadMessage[] {
  const out: CanonicalThreadMessage[] = [];
  for (const section of sections) {
    if (!section || typeof section !== 'object') continue;
    const messages = Array.isArray(section.messages)
      ? section.messages.filter((message) => message && typeof message === 'object')
      : [];
    const last = messages[messages.length - 1];
    for (const message of messages) {
      out.push({
        id: `${asText(section.session_id)}:${asText(message.seq)}`,
        role: message.role === 'user' || message.role === 'assistant' ? message.role : 'system',
        content: asText(message.content),
        timestamp: typeof message.ts === 'number' ? message.ts : section.started_at_ms,
        sessionId: asText(section.session_id),
        status:
          section.status === 'failed' && message === last && message.role === 'assistant'
            ? 'failed'
            : 'done',
      });
    }
  }
  return out;
}

function historyMessages(
  history: unknown,
  sessionIds: ReadonlySet<string>,
): CanonicalThreadMessage[] {
  if (!Array.isArray(history)) return [];
  const out: CanonicalThreadMessage[] = [];
  for (const item of history) {
    if (!item || typeof item !== 'object') continue;
    const row = item as Record<string, unknown>;
    const sessionId = asText(row.session_id);
    if (!sessionIds.has(sessionId)) continue;
    out.push({
      id: `history:${sessionId}:${asText(row.seq)}`,
      role: row.role === 'user' || row.role === 'assistant' ? row.role : 'system',
      content: asText(row.content),
      timestamp: typeof row.ts === 'number' ? row.ts : 0,
      sessionId,
      status: 'done',
    });
  }
  return out;
}

/**
 * One canonical thread for a project.
 *
 * This deliberately reuses the ADE's own state paths: `useConversations` keeps
 * the thread list/status/queue canonical, `harnessProjectThread` reads the
 * durable transcript, and `globalEventBus` carries the same live deltas the ADE
 * consumes. There is no second history and no polling loop.
 */
export function useCanonicalThread(
  projectDir: string | null,
  explicitThreadId?: string | null,
): CanonicalThread {
  const { groups, loading: threadsLoading, refresh: refreshCanonical } = useConversations();
  const sessions = useAgentWindowStore((state) => state.sessions);
  const pending = useAgentWindowStore((state) => state.pending);
  const selectedFromStore = useThreadSelection((state) =>
    projectDir ? state.byProject[projectDir] ?? null : null,
  );
  // Legacy cache only. It is migrated into `useThreadSelection` once and never
  // followed afterwards, so a cleared intent cannot be resurrected by it.
  const adeThreadId = useAgentPrefs((state) => state.lastThreadId);
  // Both surfaces stay mounted; a hidden IDE must not answer the ADE's
  // selection/navigation events or overwrite its activity readout.
  const surfaceSwitch = useSurfaceSwitch();
  const surfaceActive = !surfaceSwitch || surfaceSwitch.surface === 'ide';

  const [requestedThreadId, setRequestedThreadId] = useState<string | null>(() =>
    explicitThreadId === undefined ? selectedThreadFor(projectDir) : explicitThreadId,
  );
  const [requestedNew, setRequestedNew] = useState(
    () =>
      explicitThreadId === null ||
      (explicitThreadId === undefined &&
        hasThreadIntent(projectDir) &&
        !selectedThreadFor(projectDir)),
  );
  const [sections, setSections] = useState<HarnessTaskSection[]>([]);
  const [fallbackMessages, setFallbackMessages] = useState<CanonicalThreadMessage[]>([]);
  const [liveText, setLiveText] = useState('');
  const [liveTool, setLiveTool] = useState<string | null>(null);
  const [steerEchoes, setSteerEchoes] = useState<Array<{ id: string; text: string; ts: number }>>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const loadSeq = useRef(0);
  const liveTextRef = useRef('');
  const liveFrameRef = useRef<number | null>(null);
  const reloadTimerRef = useRef<number | null>(null);
  const busyRef = useRef(false);
  const previousProjectRef = useRef(projectDir);
  const lastSelectedRef = useRef<string | null>(selectedFromStore);
  const wasRunningRef = useRef(false);

  // The agent window's boot module restores the rail cache and reads sessions;
  // the IDE never runs it. Do the same one-time read here — an initial fetch,
  // not a poll. `useConversations` then keeps the list fresh from session events.
  useEffect(() => {
    restoreConversationCache();
    void refreshCanonical();
  }, [refreshCanonical]);

  // The agent window persists its selected thread in another webview. When that
  // storage write lands, rehydrate and follow the thread if it belongs to this
  // project. This is what makes "switch mid-stream from either surface" work
  // without editing the agent-window host.
  useEffect(() => {
    if (!surfaceActive || typeof window === 'undefined') return;
    const onStorage = (event: StorageEvent) => {
      if (event.key !== 'haru-agent-storage') return;
      void useAgentPrefs.persist.rehydrate();
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, [surfaceActive]);

  useEffect(() => {
    if (explicitThreadId === undefined) return;
    setRequestedNew(explicitThreadId === null);
    setRequestedThreadId(explicitThreadId);
  }, [explicitThreadId]);

  // Follow the shared intent. A *cleared* intent (the user started a new
  // thread anywhere) propagates too: without the transition check this effect
  // used to keep the old requested id and the next render resurrected it.
  useEffect(() => {
    if (explicitThreadId !== undefined) {
      lastSelectedRef.current = selectedFromStore;
      return;
    }
    if (!surfaceActive) return;
    const previous = lastSelectedRef.current;
    lastSelectedRef.current = selectedFromStore;
    if (!selectedFromStore) {
      if (previous) {
        setRequestedNew(true);
        setRequestedThreadId(null);
      }
      return;
    }
    setRequestedNew(false);
    setRequestedThreadId(selectedFromStore);
  }, [explicitThreadId, selectedFromStore, surfaceActive]);

  // A project switch must never leave the previous project's target or data in
  // view. ChatPanel also keys this pane by project, but the guard keeps a host
  // that reuses the component honest too.
  useEffect(() => {
    if (previousProjectRef.current === projectDir) return;
    previousProjectRef.current = projectDir;
    loadSeq.current += 1;
    const selected =
      explicitThreadId === undefined ? selectedThreadFor(projectDir) : explicitThreadId;
    lastSelectedRef.current = selected;
    setRequestedNew(
      explicitThreadId === null ||
        (explicitThreadId === undefined && hasThreadIntent(projectDir) && !selected),
    );
    setRequestedThreadId(selected);
    setSections([]);
    setFallbackMessages([]);
    setLiveText('');
    setLiveTool(null);
    setSteerEchoes([]);
    setError(null);
    setBusy(false);
  }, [explicitThreadId, projectDir]);

  const threads = useMemo(() => {
    const group = projectDir ? groups.find((candidate) => candidate.dir === projectDir) : undefined;
    return (group?.items ?? []).map(toSummary).sort((a, b) => b.startedAtMs - a.startedAtMs);
  }, [groups, projectDir]);

  const effectiveThreadId =
    requestedThreadId ?? (!requestedNew ? threads[0]?.threadId ?? null : null);

  // Legacy migration only: adopt `lastThreadId` once when this project has no
  // shared intent yet, and only if it is one of *this* project's threads. A
  // thread from another project can never supply this thread's context.
  useEffect(() => {
    if (explicitThreadId !== undefined || !surfaceActive) return;
    if (!adeThreadId || threads.length === 0) return;
    migrateLegacyThreadSelection(
      projectDir,
      adeThreadId,
      threads.map((candidate) => candidate.threadId),
    );
  }, [adeThreadId, explicitThreadId, projectDir, surfaceActive, threads]);

  const thread = useMemo(
    () => threads.find((candidate) => candidate.threadId === effectiveThreadId) ?? null,
    [effectiveThreadId, threads],
  );

  const pendingForThread = useMemo(
    () =>
      pending.filter(
        (entry) =>
          entry.dir === projectDir &&
          (entry.threadId ?? entry.sessionId) === effectiveThreadId,
      ),
    [effectiveThreadId, pending, projectDir],
  );

  const sessionsForThread = useMemo(
    () =>
      sessions
        .filter(
          (session) =>
            session.dir === projectDir &&
            threadIdOf(session) === effectiveThreadId,
        )
        .sort((a, b) => b.started_at_ms - a.started_at_ms),
    [effectiveThreadId, projectDir, sessions],
  );

  const sessionIds = useMemo(() => {
    const ids = new Set<string>();
    for (const session of sessionsForThread) ids.add(session.session_id);
    for (const entry of pendingForThread) {
      if (!entry.sessionId.startsWith('queued-') && !entry.sessionId.startsWith('pending-')) {
        ids.add(entry.sessionId);
      }
    }
    return ids;
  }, [pendingForThread, sessionsForThread]);

  const runningSession = useMemo(
    () =>
      sessionsForThread.find(
        (session) =>
          session.status === 'running' ||
          session.status === 'queued' ||
          session.status === 'starting',
      ) ?? null,
    [sessionsForThread],
  );
  const activeSessionId = runningSession?.session_id ?? sessionsForThread[0]?.session_id ?? null;
  const running = Boolean(
    thread?.running ||
      runningSession ||
      pendingForThread.some(
        (entry) => !entry.sessionId.startsWith('queued-') && !entry.sessionId.startsWith('pending-'),
      ),
  );
  const reconcile = useRunReconciliation({
    active: running,
    threadId: effectiveThreadId,
    // A follow-up adds a session; the previous run's verdict must not stick.
    resetKey: activeSessionId ?? effectiveThreadId,
  });
  // Reconciliation is the authority that can prove a run terminal without a
  // finish event. Once it says `stale`, stop presenting the thread as live (no
  // Steer, no working dots). `unknown` is not proof either way: keep the run
  // visible but refuse a blind steer until the user checks the status.
  const provenTerminal = reconcile.phase === 'stale';
  const canSteer = running && !provenTerminal && reconcile.phase !== 'unknown';
  const liveRunning = running && !provenTerminal;

  // Clear the optimistic steer/live mirrors on the terminal transition so a
  // stale bubble cannot keep the composer in Steer mode.
  useEffect(() => {
    if (!provenTerminal) return;
    liveTextRef.current = '';
    setLiveText('');
    setLiveTool(null);
    setSteerEchoes([]);
  }, [provenTerminal]);

  const queue = useMemo<CanonicalQueueEntry[]>(
    () =>
      pendingForThread
        .filter((entry) => entry.sessionId.startsWith('queued-'))
        .map((entry) => ({ id: entry.sessionId, prompt: entry.prompt, ts: entry.ts })),
    [pendingForThread],
  );

  const unavailable =
    Boolean(effectiveThreadId) &&
    !thread &&
    pendingForThread.length === 0 &&
    !(threadsLoading && threads.length === 0);

  const loadThread = useCallback(
    async (initial = false) => {
      if (!projectDir || !effectiveThreadId) {
        setSections([]);
        setFallbackMessages([]);
        setLoading(false);
        return;
      }
      const seq = ++loadSeq.current;
      if (initial) setLoading(true);
      setError(null);
      const reconcile = (durable: CanonicalThreadMessage[]) => {
        const live = liveTextRef.current.trim();
        if (live && durable.some((message) => message.role === 'assistant' && message.content.trim() === live)) {
          liveTextRef.current = '';
          setLiveText('');
        }
        setSteerEchoes((previous) =>
          previous.filter(
            (echo) =>
              !durable.some(
                (message) => message.role === 'user' && message.content.trim() === echo.text.trim(),
              ),
          ),
        );
      };
      try {
        const readRaw = (await harnessProjectThread(
          projectDir,
          effectiveThreadId,
          activeSessionId ?? undefined,
        )) as HarnessTaskSection[] | null;
        const read = Array.isArray(readRaw) ? readRaw : [];
        if (seq !== loadSeq.current) return;
        const mine = read.filter(
          (section) =>
            Boolean(section) &&
            typeof section === 'object' &&
            ((section.thread_id ?? section.session_id) === effectiveThreadId ||
              sessionIds.has(section.session_id)),
        );
        if (mine.length === 0 && sessionIds.size > 0) {
          const historyRaw = (await harnessHistory(projectDir, 120)) as unknown;
          const history = Array.isArray(historyRaw) ? historyRaw : [];
          if (seq !== loadSeq.current) return;
          const fallback = historyMessages(history, sessionIds);
          setFallbackMessages(fallback);
          setSections([]);
          reconcile(fallback);
        } else {
          const merged = mine.map(withSavedSummary);
          setSections((previous) => mergeThreadSections(previous, merged));
          setFallbackMessages([]);
          reconcile(sectionMessages(merged));
        }
      } catch (cause) {
        if (seq !== loadSeq.current) return;
        if (sessionIds.size > 0) {
          try {
            const historyRaw = (await harnessHistory(projectDir, 120)) as unknown;
            const history = Array.isArray(historyRaw) ? historyRaw : [];
            if (seq !== loadSeq.current) return;
            const fallback = historyMessages(history, sessionIds);
            setFallbackMessages(fallback);
            setError(null);
            reconcile(fallback);
          } catch {
            setError(errorText(cause));
          }
        } else {
          setError(errorText(cause));
        }
      } finally {
        if (seq === loadSeq.current) setLoading(false);
      }
    },
    [activeSessionId, effectiveThreadId, projectDir, sessionIds],
  );

  const loadThreadRef = useRef(loadThread);
  loadThreadRef.current = loadThread;

  const scheduleReload = useCallback((delay = 140) => {
    if (reloadTimerRef.current !== null) window.clearTimeout(reloadTimerRef.current);
    reloadTimerRef.current = window.setTimeout(() => {
      reloadTimerRef.current = null;
      void loadThreadRef.current(false);
    }, delay);
  }, []);

  // Reconciliation can turn `running` off without a `session.finish` event.
  // Drop the optimistic live row/echo and reload the durable transcript so the
  // IDE composer cannot stay in Steer mode for a terminal run.
  useEffect(() => {
    if (wasRunningRef.current && !liveRunning) {
      liveTextRef.current = '';
      setLiveText('');
      setLiveTool(null);
      setSteerEchoes([]);
      scheduleReload(0);
    }
    wasRunningRef.current = liveRunning;
  }, [liveRunning, scheduleReload]);

  useEffect(() => {
    loadSeq.current += 1;
    setSections([]);
    setFallbackMessages([]);
    setLiveText('');
    liveTextRef.current = '';
    setLiveTool(null);
    setSteerEchoes([]);
    setError(null);
    setLoading(Boolean(projectDir && effectiveThreadId));
    if (projectDir && effectiveThreadId) void loadThreadRef.current(true);
    else setLoading(false);
  }, [effectiveThreadId, projectDir]);

  const stateRef = useRef({
    sessionIds,
    activeSessionId,
  });
  stateRef.current = { sessionIds, activeSessionId };

  useEffect(() => {
    const isMine = (payload: unknown): payload is Record<string, unknown> => {
      if (!payload || typeof payload !== 'object') return false;
      const sid = (payload as Record<string, unknown>).session_id;
      return typeof sid === 'string' && stateRef.current.sessionIds.has(sid);
    };
    const flushLive = () => {
      liveFrameRef.current = null;
      setLiveText(liveTextRef.current);
    };
    const queuePaint = () => {
      if (liveFrameRef.current !== null) return;
      liveFrameRef.current = window.requestAnimationFrame(flushLive);
    };
    const offDelta = globalEventBus.on('session.text.delta', (payload) => {
      if (!isMine(payload)) return;
      const text = typeof payload.text === 'string' ? payload.text : '';
      if (!text) return;
      liveTextRef.current += text;
      queuePaint();
    });
    const offEnded = globalEventBus.on('session.text.ended', (payload) => {
      if (!isMine(payload)) return;
      if (typeof payload.text === 'string') {
        liveTextRef.current = payload.text;
        queuePaint();
      }
      scheduleReload(40);
    });
    const offStep = globalEventBus.on('session.step.started', (payload) => {
      if (!isMine(payload)) return;
      liveTextRef.current = '';
      setLiveText('');
      setLiveTool(null);
    });
    const offToolStarted = globalEventBus.on('session.tool.started', (payload) => {
      if (!isMine(payload)) return;
      const name = typeof payload.name === 'string' ? payload.name : null;
      if (name && name !== 'stage') setLiveTool(name);
    });
    const offToolFinished = globalEventBus.on('session.tool.success', (payload) => {
      if (!isMine(payload)) return;
      setLiveTool(null);
      scheduleReload(120);
    });
    const offToolFailed = globalEventBus.on('session.tool.failed', (payload) => {
      if (!isMine(payload)) return;
      setLiveTool(null);
      scheduleReload(120);
    });
    const offFinish = globalEventBus.on('session.finish', (payload) => {
      if (!isMine(payload)) return;
      setLiveTool(null);
      scheduleReload(120);
    });
    const offError = globalEventBus.on('session.error', (payload) => {
      if (!isMine(payload)) return;
      setLiveTool(null);
      scheduleReload(120);
    });
    const offSteerUndelivered = globalEventBus.on('session.steer.undelivered', (payload) => {
      if (!isMine(payload)) return;
      const steerId = typeof payload.steer_id === 'string' ? payload.steer_id : undefined;
      const message = typeof payload.message === 'string' ? payload.message : '';
      setSteerEchoes((previous) =>
        previous.filter(
          (echo) => echo.id !== steerId && echo.text.trim() !== message.trim(),
        ),
      );
      setError('A queued steer was not delivered because the run ended first.');
    });

    return () => {
      if (liveFrameRef.current !== null) window.cancelAnimationFrame(liveFrameRef.current);
      liveFrameRef.current = null;
      if (reloadTimerRef.current !== null) window.clearTimeout(reloadTimerRef.current);
      reloadTimerRef.current = null;
      offDelta();
      offEnded();
      offStep();
      offToolStarted();
      offToolFinished();
      offToolFailed();
      offFinish();
      offError();
      offSteerUndelivered();
    };
  }, [scheduleReload]);

  // Bounded repair, not a poll: when this window wakes after being suspended
  // (or the network returns), re-read the session list and the durable
  // transcript once. Durable events replayed by the harness bridge already
  // trigger the reload above; this catches a gap the replay did not cover.
  useEffect(() => {
    if (!surfaceActive) return;
    const onWake = () => {
      if (document.visibilityState !== 'visible') return;
      void refreshCanonical().then(() => scheduleReload(0));
    };
    window.addEventListener('focus', onWake);
    window.addEventListener('online', onWake);
    document.addEventListener('visibilitychange', onWake);
    return () => {
      window.removeEventListener('focus', onWake);
      window.removeEventListener('online', onWake);
      document.removeEventListener('visibilitychange', onWake);
    };
  }, [refreshCanonical, scheduleReload, surfaceActive]);

  const durableMessages = useMemo(
    () => (fallbackMessages.length > 0 ? fallbackMessages : sectionMessages(sections)),
    [fallbackMessages, sections],
  );

  const messages = useMemo<CanonicalThreadMessage[]>(() => {
    const out = [...durableMessages];
    const durableUser = (text: string, sessionId?: string) =>
      out.some(
        (message) =>
          message.role === 'user' &&
          message.content.trim() === text.trim() &&
          (!sessionId || message.sessionId === sessionId),
      );

    for (const echo of steerEchoes) {
      if (durableUser(echo.text)) continue;
      out.push({
        id: `steer:${echo.id}`,
        role: 'user',
        content: echo.text,
        timestamp: echo.ts,
        sessionId: activeSessionId ?? '',
        status: 'done',
      });
    }

    for (const entry of pendingForThread) {
      if (entry.sessionId.startsWith('queued-')) continue;
      if (durableUser(entry.prompt, entry.sessionId)) continue;
      out.push({
        id: `pending:${entry.sessionId}`,
        role: 'user',
        content: entry.prompt,
        timestamp: entry.ts,
        sessionId: entry.sessionId,
        status: entry.sessionId.startsWith('pending-') ? 'pending' : 'running',
      });
    }

    const live = liveText.trim();
    if (live) {
      const last = out[out.length - 1];
      if (!(last?.role === 'assistant' && last.content.trim() === live)) {
        out.push({
          id: `live:${activeSessionId ?? 'thread'}`,
          role: 'assistant',
          content: live,
          timestamp: Date.now(),
          sessionId: activeSessionId ?? '',
          status: 'running',
          live: true,
        });
      }
    }
    return out;
  }, [activeSessionId, durableMessages, liveText, pendingForThread, steerEchoes]);

  const lastUserPrompt = useMemo(() => {
    for (let index = messages.length - 1; index >= 0; index -= 1) {
      const message = messages[index];
      if (message.role === 'user' && message.content.trim()) return message.content.trim();
    }
    return '';
  }, [messages]);

  // The status bar reads this instead of `pilotChatHistory`; one canonical
  // thread, one count, no second read.
  useEffect(() => {
    // The hidden IDE must not overwrite the activity the visible ADE published.
    if (!surfaceActive) return;
    useThreadActivity
      .getState()
      .publish(projectDir, effectiveThreadId, messages.length, liveRunning);
  }, [effectiveThreadId, liveRunning, messages.length, projectDir, surfaceActive]);

  const selectThread = useCallback(
    (threadId: string | null) => {
      setRequestedNew(false);
      setRequestedThreadId(threadId);
      if (projectDir) useThreadSelection.getState().selectThread(projectDir, threadId);
      if (threadId) useAgentWindowStore.getState().openConversation(threadId);
    },
    [projectDir],
  );

  const startNewThread = useCallback(() => {
    setRequestedNew(true);
    setRequestedThreadId(null);
    if (projectDir) useThreadSelection.getState().selectThread(projectDir, null);
    useAgentWindowStore.getState().closeConversation();
  }, [projectDir]);

  const refresh = useCallback(async () => {
    await refreshCanonical();
    await loadThreadRef.current(false);
  }, [refreshCanonical]);

  const send = useCallback(
    async (
      text: string,
      meta?: { skills?: string[] },
      opts?: { queue?: boolean },
    ): Promise<CanonicalSendResult> => {
      const prompt = text.trim();
      if (!prompt) return { ok: false, status: 'error', error: 'The message is empty.' };
      if (!projectDir) return { ok: false, status: 'error', error: 'Select a project first.' };
      if (unavailable) {
        return {
          ok: false,
          status: 'error',
          error: 'This thread is not in this project. Select a thread or start a new one.',
        };
      }
      // Shared with the ADE's ConversationView: a duplicate prompt from either
      // surface must not start a second session for this thread.
      const releaseSend = acquireThreadSend(projectDir, effectiveThreadId, prompt);
      if (!releaseSend || busyRef.current) {
        releaseSend?.();
        return {
          ok: false,
          status: 'error',
          error: duplicateSendMessage(projectDir, effectiveThreadId),
        };
      }
      busyRef.current = true;
      setBusy(true);
      setError(null);

      const targetThreadId = effectiveThreadId ?? newThreadId();
      const isNew = !effectiveThreadId;
      const existing = threads.find((candidate) => candidate.threadId === targetThreadId);
      const targetSession = activeSessionId;
      let placeholderId: string | null = null;

      try {
        if (running && targetSession && !opts?.queue && reconcile.phase !== 'stale') {
          // Unknown is not proof of a live run. A blind steer would be dropped
          // at best; ask for a status check instead of pretending it landed.
          if (reconcile.phase === 'unknown') {
            const message = 'Run status could not be verified. Check status before steering.';
            setError(message);
            return { ok: false, status: 'error', error: message };
          }
          const receipt = await harnessSendSteer(targetSession, prompt);
          if (receipt.status === 'undelivered') {
            const reason = receipt.reason ?? 'terminal';
            const message = `Not delivered: the run had already stopped (${reason}).`;
            setError(message);
            return { ok: false, status: 'undelivered', error: message };
          }
          setSteerEchoes((previous) => [
            ...previous.filter((echo) => echo.text.trim() !== prompt),
            {
              id: receipt.steer_id ?? `steer-${Date.now().toString(36)}`,
              text: prompt,
              ts: Date.now(),
            },
          ]);
          return { ok: true, status: 'steered' };
        }

        if (isNew) {
          setRequestedNew(false);
          setRequestedThreadId(targetThreadId);
          useThreadSelection.getState().selectThread(projectDir, targetThreadId);
        }

        const ts = Date.now();
        placeholderId = `pending-${targetThreadId}-${ts}`;
        useAgentWindowStore.getState().addPending({
          sessionId: placeholderId,
          threadId: targetThreadId,
          dir: projectDir,
          worktree: existing?.worktree ?? undefined,
          remoteServerId: existing?.remoteServerId ?? undefined,
          prompt,
          ts,
        });
        useAgentWindowStore.getState().openConversation(targetThreadId);

        const profile = useStore.getState().profile;
        const executionMode = useAgentPrefs.getState().executionMode;
        const sessionId = await harnessStartTask({
          dir: projectDir,
          thread_id: targetThreadId,
          worktree: existing?.worktree ?? undefined,
          remote_server_id: existing?.remoteServerId ?? undefined,
          prompt,
          history: buildThreadHistory({ messages: durableMessages }),
          mode: executionMode,
          provider: profile?.aiEditApiProvider || undefined,
          model: profile?.aiModel || undefined,
          thinking_mode: profile?.aiThinkingMode || undefined,
          thinking_level: profile?.aiThinkingLevel || undefined,
          skills: meta?.skills,
          fresh: true,
          auto_approve_plan: useAgentPrefs.getState().autoApprovePlans || undefined,
        });
        useAgentWindowStore.getState().addPending({
          sessionId,
          threadId: targetThreadId,
          dir: projectDir,
          worktree: existing?.worktree ?? undefined,
          remoteServerId: existing?.remoteServerId ?? undefined,
          prompt,
          ts,
        });
        if (placeholderId) useAgentWindowStore.getState().dropPending(placeholderId);
        void refreshCanonical().then(() => scheduleReload(80));
        return {
          ok: true,
          status: sessionId.startsWith('queued-') ? 'queued' : 'started',
          sessionId,
        };
      } catch (cause) {
        if (placeholderId) useAgentWindowStore.getState().dropPending(placeholderId);
        if (isNew) {
          // A failed start must not leave a phantom thread selected.
          setRequestedNew(true);
          setRequestedThreadId(null);
          if (projectDir) useThreadSelection.getState().selectThread(projectDir, null);
          useAgentWindowStore.getState().closeConversation();
        }
        const message = errorText(cause);
        setError(message);
        return { ok: false, status: 'error', error: message };
      } finally {
        busyRef.current = false;
        setBusy(false);
        releaseSend();
      }
    },
    [
      activeSessionId,
      durableMessages,
      effectiveThreadId,
      projectDir,
      reconcile.phase,
      refreshCanonical,
      running,
      scheduleReload,
      threads,
      unavailable,
    ],
  );

  const steer = useCallback(
    async (text: string): Promise<CanonicalSendResult> => {
      const prompt = text.trim();
      if (!prompt) return { ok: false, status: 'error', error: 'The message is empty.' };
      if (!activeSessionId) {
        return { ok: false, status: 'undelivered', error: 'The run is no longer active.' };
      }
      try {
        const receipt = await harnessSendSteer(activeSessionId, prompt);
        if (receipt.status === 'undelivered') {
          const message = `Not delivered: the run had already stopped (${receipt.reason ?? 'terminal'}).`;
          setError(message);
          return { ok: false, status: 'undelivered', error: message };
        }
        setSteerEchoes((previous) => [
          ...previous.filter((echo) => echo.text.trim() !== prompt),
          {
            id: receipt.steer_id ?? `steer-${Date.now().toString(36)}`,
            text: prompt,
            ts: Date.now(),
          },
        ]);
        return { ok: true, status: 'steered' };
      } catch (cause) {
        const message = errorText(cause);
        setError(message);
        return { ok: false, status: 'error', error: message };
      }
    },
    [activeSessionId],
  );

  const stop = useCallback(async () => {
    if (!activeSessionId) return;
    try {
      await harnessAbort(activeSessionId);
      setError(null);
      void refreshCanonical().then(() => scheduleReload(80));
    } catch (cause) {
      setError(errorText(cause));
    }
  }, [activeSessionId, refreshCanonical, scheduleReload]);

  const cancelQueued = useCallback(
    async (id: string) => {
      try {
        await harnessCancelQueued(id);
        useAgentWindowStore.getState().dropPending(id);
        void refreshCanonical().then(() => scheduleReload(80));
      } catch (cause) {
        setError(errorText(cause));
      }
    },
    [refreshCanonical, scheduleReload],
  );

  return {
    projectDir,
    threadId: effectiveThreadId,
    thread,
    threads,
    messages,
    lastUserPrompt,
    liveText,
    liveTool,
    queue,
    running: liveRunning,
    canSteer,
    busy,
    loading,
    error,
    unavailable,
    reconcilePhase: reconcile.phase,
    reconcileChecking: reconcile.checking,
    reconcileError: reconcile.error,
    checkStatus: reconcile.checkNow,
    draftKey: effectiveThreadId ?? `home:${projectDir ?? 'none'}`,
    selectThread,
    startNewThread,
    send,
    steer,
    stop,
    cancelQueued,
    refresh,
  };
}
