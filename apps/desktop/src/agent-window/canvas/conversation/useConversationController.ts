import { invoke } from '@tauri-apps/api/core';
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type UIEvent as ReactUIEvent,
} from 'react';
import {
  harnessHistory,
  harnessStartTask,
  harnessSendSteer,
  harnessApprovePlan,
  harnessRejectPlan,
  harnessCancelQueued,
  type HarnessTaskSection,
} from '../../../lib/api/harness';
import { classifyRevertError, harnessRevert, harnessSnapshotSources } from '../../../lib/api/dap';
import { snapshotStats } from '../../review/diff';
import {
  defaultCheckpointLabel,
  harnessCheckpointCreate,
  harnessCheckpointList,
  harnessCheckpointRestore,
  type ThreadCheckpoint,
} from '../../../lib/api/checkpoints';
import { harnessThreadMarkerAdd, harnessThreadMarkerList, type ThreadMarker } from '../../../lib/api/markers';
import { harnessThreadDiff } from '../../../lib/api/worktree';
import { useAgentRunStore } from '../../../store/agentRunStore';
import { globalEventBus } from '../../../lib/agent/stream/event-bus';
import type { ComposerSubmitMeta } from '../../composer/ComposerShell';
import type { ChangedFileStats } from '../ChangedFiles';
import { useAgentWindowStore } from '../../agentStore';
import { useAgentPrefs } from '../../prefs';
import type { CommandEntry } from '../../right/TerminalPanel';
import type { ReviewComment } from '../../review/types';
import type { GraphNote } from '../../../lib/api/graphNotes';
import { readRunRecovery, type RunRecovery } from '../RunStatus';
import { acquireThreadSend, duplicateSendMessage } from '../../../lib/agent/thread/sendGuard';
import { buildThreadHistory } from '../../../lib/agent/thread/threadHistory';
import { useSurfaceSwitch } from '../../../lib/surfaceContext';
import {
  buildRunStatusRows,
  classifyRunOutcome,
  worseRunOutcome,
  type LiveRunStatus,
  type RunOutcome,
} from '../runLifecycle';
import { mergeThreadSections, readThreadCache, readThreadProjection, threadProjectionScope, withSavedSummary, writeThreadCache, clearThreadCache } from '../threadCache';
import { extractAttachmentDisplay } from '../attachmentDisplay';
import { HARU_COMPOSER_QUOTE_EVENT, type ComposerElementQuoteDetail } from '../../../lib/api/componentInspector';
import { OPEN_LOGIC_CANVAS_EVENT } from '../../../components/chat/logicCanvasEvents';
import type { ConversationItem } from '../../conversations/useConversations';
import { useRunReconciliation } from '../../conversations/runReconciliation';
import { useHaruStore } from '../../../store/haruStore';
import { useStore } from '../../../store';
import { useRuntimeEventStore } from '../../../store/runtimeEventStore';
import {
  buildActivityRuns,
  capActivityRuns,
  orderActivityAfterAnswer,
} from '../../conversations/activityGrouping';
import { extractQuestionSpec } from '../../../components/ai-elements/question';
import type { RemoteCredentialRequest } from '../RemoteCredentialCard';
import type { ContextSnapshot } from '../../../components/ai-elements/context';
import { XW_EVENTS, emitToAgentWindow, openProjectInMainWindow } from '../../../lib/windowAgent';
import { isConfigFailure, isVisionFailure, providerHint } from '../../runFailure';
import {
  isVisionMediaType,
  type AttachmentData,
} from '../../../components/ai-elements/attachments';
import { planflowListTasks } from '../../../lib/api/planflow';
import { tasksToPlan } from '../../plan/planTasks';
import type { ExecutionPlan } from '../../../lib/agent/plan-store';
import {
  absoluteIn,
  asRecord,
  blockActivitySignal,
  buildMinimapMessages,
  buildTimeline,
  flattenSections,
  foldTimelineBlocks,
  isAnswerBlock,
  isUserBlock,
  isWorkOnlyMessage,
  mergeThreadMessages,
  messageAnswerText,
  readReasoning,
  readTools,
  summarizeActivityBlocks,
  planFromEventList,
  type ThreadMessage,
  type ThreadTool,
  type TimelineBlock,
  type TimelineItem,
} from './conversationModel';

export interface ConversationControllerInput {
  conversation: ConversationItem;
  streaming: boolean;
  onStop: () => void;
  /**
   * False for an unfocused split pane. Stream, run and question events stay
   * scoped per conversation either way; only window-level UI intents (quote a
   * selection, open a surface) are answered by the focused pane alone, so one
   * gesture cannot land in two composers.
   */
  uiActive?: boolean;
}

export function useConversationController({
  conversation,
  streaming,
  onStop,
  uiActive = true,
}: ConversationControllerInput) {
  const surfaceSwitch = useSurfaceSwitch();
  // The ADE stays mounted behind the IDE; only the visible surface may answer
  // global keys, selection and navigation events.
  const surfaceActive = !surfaceSwitch || surfaceSwitch.surface === 'agent';
  const dockOpen = useAgentWindowStore((s) => s.dockOpen);
  const setDockOpen = useAgentWindowStore((s) => s.setDockOpen);
  const pending = useAgentWindowStore((s) => s.pending);
  const executionMode = useAgentPrefs((s) => s.executionMode);
  const reconcile = useRunReconciliation({
    active: streaming,
    threadId: conversation.threadId,
    // A follow-up session joined the thread: re-check instead of inheriting
    // the previous run's stale verdict.
    resetKey: conversation.sessionIds.join('|') || conversation.sessionId,
  });
  // Reconciliation can prove the run terminal without a finish event. Never
  // keep offering Steer then. `unknown` is not proof: keep the run visible but
  // disable Steer (Queue and "Check status" remain) rather than steer blindly.
  const provenTerminal = reconcile.phase === 'stale';
  const runVisible = streaming && !provenTerminal;
  const canSteer = streaming && !provenTerminal && reconcile.phase !== 'unknown';

  const projects = useHaruStore((s) => s.projects);
  // The context readout must also exist before the first send: `ContextUsage`
  // previews the window for the selected model, so the gate needs the profile's
  // model as a live subscription, not a `getState()` read that never re-renders.
  const selectedModel = useStore((s) => s.profile?.aiModel);
  const projectName =
    projects.find((p) => p.path === conversation.dir)?.name ??
    conversation.dir.split(/[/\\]/).pop() ??
    conversation.dir;

  const cacheKey = JSON.stringify([conversation.dir, conversation.threadId]);
  const [storedSections, setSections] = useState<HarnessTaskSection[]>(() => {
    const cached = readThreadCache(cacheKey)?.sections;
    return Array.isArray(cached) ? cached : [];
  });
  const sections = useMemo(
    () => storedSections
      .filter((section): section is HarnessTaskSection => Boolean(section) && typeof section === 'object')
      .map(withSavedSummary),
    [storedSections],
  );
  const [fallbackMsgs, setFallbackMsgs] = useState<ThreadMessage[]>([]);
  const [liveText, setLiveText] = useState('');
  const [liveReasoning, setLiveReasoning] = useState('');
  const [answeredQuestionKey, setAnsweredQuestionKey] = useState<string | null>(null);
  const [remoteCredential, setRemoteCredential] = useState<RemoteCredentialRequest | null>(null);
  const [dismissedRemote, setDismissedRemote] = useState<string | null>(null);
  const [liveTools, setLiveTools] = useState<ThreadTool[]>([]);
  const [liveRunStatuses, setLiveRunStatuses] = useState<Record<string, LiveRunStatus>>({});
  // A terminal run's live text is held here until the durable transcript
  // contains it. Clearing the live mirror first is how a finished answer used
  // to disappear when the reload raced persistence.
  const [heldReply, setHeldReply] = useState<{ text: string; outcome: RunOutcome | null } | null>(null);
  const lastRunOutcomeRef = useRef<RunOutcome | null>(null);
  const [pendingReasoning, setPendingReasoning] = useState<string[]>([]);
  const [steerEchoes, setSteerEchoes] = useState<{ id: string; text: string }[]>([]);
  const [localEchoes, setLocalEchoes] = useState<
    { id: string; text: string; attachments?: AttachmentData[]; sessionId?: string }[]
  >([]);
  const starting = pending.some((entry) => entry.threadId === conversation.threadId && entry.sessionId.startsWith('pending-'));
  const wasStreamingRef = useRef(streaming);
  const panelOpen = useAgentWindowStore((s) => s.workspacePanelOpen);
  const panelTabs = useAgentWindowStore((s) => s.workspacePanelTabs);
  const panelActive = useAgentWindowStore((s) => s.workspacePanelActive);
  const panelRecentClosed = useAgentWindowStore((s) => s.workspacePanelRecentClosed);
  const openWorkspacePanel = useAgentWindowStore((s) => s.openWorkspacePanel);
  const closeWorkspacePanel = useAgentWindowStore((s) => s.closeWorkspacePanel);
  const openWorkspaceTab = useAgentWindowStore((s) => s.openWorkspaceTab);
  const closeWorkspaceTab = useAgentWindowStore((s) => s.closeWorkspaceTab);
  const setWorkspaceTab = useAgentWindowStore((s) => s.setWorkspaceTab);
  const [reviewRequest, setReviewRequest] = useState(0);
  const [graphTarget, setGraphTarget] = useState<{ query: string }>();
  const [flowTarget, setFlowTarget] = useState<{ source: string }>();
  const openReview = useCallback(() => {
    openWorkspaceTab('review');
    setReviewRequest((request) => request + 1);
  }, [openWorkspaceTab]);
  useEffect(() => {
    if (!surfaceActive || !uiActive) return;
    const openFlow = (event: Event) => {
      const source = (event as CustomEvent<string>).detail;
      if (typeof source !== 'string') return;
      event.preventDefault();
      setFlowTarget({ source });
      openWorkspaceTab('canvas');
    };
    const onElementQuote = (event: Event) => {
      const detail = (event as CustomEvent<ComposerElementQuoteDetail>).detail;
      if (!detail?.text.trim()) return;
      setQuoteRequest({ text: detail.text, nonce: Date.now() });
    };
    const onSurface = (event: Event) => {
      const kind = (event as CustomEvent<{ kind?: import('../../right/types').RightPanelKind }>).detail?.kind;
      if (kind) openWorkspaceTab(kind);
    };
    window.addEventListener(OPEN_LOGIC_CANVAS_EVENT, openFlow);
    window.addEventListener(HARU_COMPOSER_QUOTE_EVENT, onElementQuote);
    window.addEventListener('haru:open-surface', onSurface);
    return () => {
      window.removeEventListener(OPEN_LOGIC_CANVAS_EVENT, openFlow);
      window.removeEventListener(HARU_COMPOSER_QUOTE_EVENT, onElementQuote);
      window.removeEventListener('haru:open-surface', onSurface);
    };
  }, [openWorkspaceTab, surfaceActive, uiActive]);
  const findInGraph = useCallback((path: string) => {
    const normalized = path.replace(/\\/g, '/').replace(/\/+$/, '');
    setGraphTarget({ query: normalized.slice(normalized.lastIndexOf('/') + 1) });
    openWorkspaceTab('graph');
  }, [openWorkspaceTab]);

  const [runError, setRunError] = useState<string | null>(null);
  const [runErrorAt, setRunErrorAt] = useState<number | null>(null);
  const [errorCopied, setErrorCopied] = useState(false);
  const [selectionMenu, setSelectionMenu] = useState<{ x: number; y: number; text: string } | null>(null);
  const [quoteRequest, setQuoteRequest] = useState<{ text: string; nonce: number } | null>(null);
  const seedRequest = useAgentWindowStore((s) => s.composerSeed?.threadId === conversation.threadId ? s.composerSeed : null);
  const seedComposer = useAgentWindowStore((s) => s.seedComposer);
  const [planPendingId, setPlanPendingId] = useState<string | null>(null);
  const [planHandled, setPlanHandled] = useState<string | null>(null);
  const [planEditorOpen, setPlanEditorOpen] = useState(false);
  const [planPreview, setPlanPreview] = useState<ExecutionPlan | null>(null);
  const [planRevision, setPlanRevision] = useState(0);
  /** Sessions whose plan was already answered from this view. Checked before
   *  every call so a double click or two surfaces cannot approve twice. */
  const planActionRef = useRef(new Set<string>());
  const activePlanGoalRef = useRef('Review execution plan');
  const [atBottom, setAtBottom] = useState(true);
  const stickRef = useRef(readThreadCache(cacheKey)?.scrollTop === undefined);
  const [moreOpen, setMoreOpen] = useState(false);
  const [stalled, setStalled] = useState(false);
  const [recovery, setRecovery] = useState<RunRecovery | null>(null);
  const [contextSnapshot, setContextSnapshot] = useState<ContextSnapshot | null>(null);
  const lastActivityRef = useRef(Date.now());
  const currentToolRef = useRef<string | null>(null);
  const [checkpointBusy, setCheckpointBusy] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [historyLoading, setHistoryLoading] = useState(() => storedSections.length === 0);
  // Reopening a thread used to replay the entrance on every row: each timeline
  // `motion.div` mounts with `initial={{ opacity: 0, y: 4 }}`, so cached or
  // freshly loaded history faded and slid in at once and read as buffering.
  // Rows now mount with `initial={false}` until the first history read has
  // committed - cached rows are already in the first commit, uncached rows land
  // in the commit that clears `historyLoading` - and only rows that arrive
  // afterwards get the 180ms entrance. A post-commit effect (not a render-time
  // flag) keeps this safe under StrictMode: the first paint is always static and
  // the double-invoked effect only schedules the same state set.
  const [animateRows, setAnimateRows] = useState(false);
  useEffect(() => {
    if (!historyLoading) setAnimateRows(true);
  }, [historyLoading]);

  // Cold-launch measurement only: mark the first commit that has transcript
  // rows, once per conversation. Streamed updates after that do not re-mark.
  const firstPaintMarkRef = useRef<string | null>(null);
  useEffect(() => {
    if (sections.length === 0) return;
    if (firstPaintMarkRef.current === conversation.threadId) return;
    firstPaintMarkRef.current = conversation.threadId;
    performance.mark('haru:thread-first-paint');
  }, [sections.length, conversation.threadId]);

  // The agent window skips IDE project activation. Warm the index once the
  // thread is visible, without competing with its initial database read.
  useEffect(() => {
    if (!conversation.dir || historyLoading) return;
    void invoke('ensure_project_indexing', { dir: conversation.dir }).catch(() => {});
  }, [conversation.dir, historyLoading]);
  const [markers, setMarkers] = useState<ThreadMarker[]>([]);
  const [threadCheckpoints, setThreadCheckpoints] = useState<ThreadCheckpoint[]>([]);
  const [fileStats, setFileStats] = useState<Record<string, ChangedFileStats>>({});
  const bodyRef = useRef<HTMLDivElement>(null);
  const liveTextRef = useRef('');
  const liveReasoningRef = useRef('');
  const liveFrameRef = useRef<number | null>(null);
  const sessionKey = conversation.sessionIds.join('|');
  const activeWorktree = conversation.worktree ?? [...sections].reverse().find((s) => s.worktree)?.worktree ?? null;
  const activeBranch =
    conversation.worktreeBranch ?? [...sections].reverse().find((s) => s.worktree_branch)?.worktree_branch ?? null;
  // The remote-tool target is thread-scoped: every follow-up keeps the target
  // the thread started with, even after the session list cache is refreshed.
  const activeRemoteServerId =
    conversation.remoteServerId ??
    [...sections].reverse().find((s) => s.remote_server_id)?.remote_server_id ??
    null;
  const sessionIdSet = useMemo(
    () => new Set([...sessionKey.split('|'), conversation.sessionId].filter(Boolean)),
    [sessionKey, conversation.sessionId],
  );
  const sessionIdSetRef = useRef(sessionIdSet);
  sessionIdSetRef.current = sessionIdSet;
  // Runtime events are attributed by session -> thread. Declare this thread's
  // sessions so a payload that only carries `session_id` lands in this thread
  // instead of the project-wide ring.
  useEffect(() => {
    useRuntimeEventStore
      .getState()
      .registerScope(conversation.dir, conversation.threadId, [...sessionIdSet]);
  }, [conversation.dir, conversation.threadId, sessionIdSet]);
  const previousSessionIdsRef = useRef(sessionIdSet);
  const threadScope = threadProjectionScope(cacheKey, sessionKey, conversation.sessionId, conversation.running);
  const threadScopeRef = useRef(threadScope);
  threadScopeRef.current = threadScope;
  const requests = useRef({ transcript: 0, details: 0 });
  const fullRead = useRef<{ scope: string; request: number } | undefined>(undefined);

  const mounted = useRef(false);
  useLayoutEffect(() => {
    const generation = requests.current;
    mounted.current = true;
    return () => {
      mounted.current = false;
      generation.transcript++;
      generation.details++;
    };
  }, []);

  const loadThread = useCallback(async (refreshDetails = true, activeOnly = false, detailsOnly = false, initial = false) => {
    if (!mounted.current || threadScopeRef.current !== threadScope || conversation.pending) return;
    const loadDetails = async (sectionsForStats: HarnessTaskSection[]) => {
      const request = ++requests.current.details;
      const current = () => mounted.current && threadScopeRef.current === threadScope && requests.current.details === request;
      const markers = harnessThreadMarkerList(conversation.threadId)
        .then((list) => { if (current()) setMarkers(list); })
        .catch(() => {});
      const checkpoints = harnessCheckpointList(conversation.threadId)
        .then((list) => { if (current()) setThreadCheckpoints(list); })
        .catch(() => {});
      const fileSections = sectionsForStats.filter(
        (section) => section && Array.isArray(section.files_changed) && section.files_changed.length > 0,
      );
      if (fileSections.length > 0) {
        const diff = await harnessThreadDiff(conversation.threadId).catch(() => null);
        if (!current()) return;
        if (diff && Array.isArray(diff.files)) {
          setFileStats(Object.fromEntries(
            diff.files.map((file) => [file.path, { additions: file.additions, deletions: file.deletions }]),
          ));
        } else if (!conversation.worktree) {
          const batches = await Promise.all(fileSections.map((section) =>
            harnessSnapshotSources(conversation.dir, section.session_id, []).catch(() => []),
          ));
          if (current()) setFileStats(snapshotStats(batches));
        }
      }
      await Promise.all([markers, checkpoints]);
    };
    if (detailsOnly) {
      await loadDetails((() => { const cached = readThreadCache(cacheKey)?.sections; return Array.isArray(cached) ? cached : []; })());
      return;
    }
    const request = ++requests.current.transcript;
    const current = () => mounted.current && threadScopeRef.current === threadScope && requests.current.transcript === request;
    const reconcileLocal = (assistant: string[], user: string[]) => {
      const live = liveTextRef.current.trim();
      if (live && assistant.some((c) => c.trim() === live)) {
        liveTextRef.current = '';
        setLiveText('');
      }
      // A steer is only optimistic until the loop persists it as a user turn.
      setSteerEchoes((prev) => prev.filter((e) => !user.includes(e.text.trim())));
    };
    if (!activeOnly) fullRead.current = { scope: threadScope, request };
    try {
      const sessions = sessionIdSet;
      const secs = await readThreadProjection(
        conversation.dir,
        conversation.threadId,
        activeOnly ? conversation.sessionId : undefined,
        initial ? threadScope : undefined,
      );
      if (!current()) return;
      const mine = secs.filter((s) => s.thread_id === conversation.threadId || sessions.has(s.session_id));
      if (mine.length > 0) {
        // A full projection supersedes the flat-history fallback. Keeping the
        // fallback state around left stale rows behind when its keys could not
        // match the projection (e.g. a host that omitted `seq`).
        if (!activeOnly) setFallbackMsgs((previous) => (previous.length > 0 ? [] : previous));
        const cached = readThreadCache(cacheKey);
        const next = mergeThreadSections(cached?.sections ?? [], mine);
        writeThreadCache(cacheKey, {
          ...cached,
          sections: next,
          ...(!activeOnly ? { sessionKey, fullReadAt: conversation.running ? undefined : Date.now() } : {}),
        });
        setSections(next);
        const all = mine.flatMap((section) => (Array.isArray(section.messages) ? section.messages : []));
        const activeSection = mine.find((section) => section.session_id === conversation.sessionId);
        const activeMessages = Array.isArray(activeSection?.messages) ? activeSection.messages : [];
        const saved = activeMessages.filter((message) => message.role === 'assistant');
        const savedTools = new Map(saved.flatMap((message) => readTools(message.parts))
          .filter((tool) => tool.id).map((tool) => [tool.id, tool]));
        setLiveTools((previous) => previous.filter((tool) => {
          const persisted = savedTools.get(tool.id);
          return !tool.id || !persisted?.output;
        }));
        const savedReasoning = new Set(saved.map((message) => readReasoning(message.parts)?.trim()));
        setPendingReasoning((previous) => previous.filter((reasoning) => !savedReasoning.has(reasoning.trim())));
        if (liveReasoningRef.current.trim() && saved.some((message) =>
          readReasoning(message.parts)?.trim() === liveReasoningRef.current.trim()
        )) {
          liveReasoningRef.current = '';
          setLiveReasoning('');
        }
        reconcileLocal(
          saved.map((m) => m.content),
          all.filter((m) => m.role === 'user').map((m) => m.content),
        );
        setLoadError(null);
        return;
      }
      if (activeOnly) return;
      // The thread may not be durably projected yet - try flat history.
      const hist = await harnessHistory(conversation.dir, 80);
      if (!current()) return;
      const mineHist = hist.filter((h) => sessions.has(h.session_id));
      const fallback: ThreadMessage[] = mineHist.map((h, index) => ({
        // Older hosts did not attach `seq`; still give every row a distinct key
        // so a user/assistant pair cannot collide in the fallback transcript.
        key: `${h.session_id}:${Number.isFinite(h.seq) ? h.seq : `h${index}`}`,
        role: h.role,
        content: h.content,
        ts: h.ts,
      }));
      const finalAssistant = [...fallback].reverse().find((message) => message.role === 'assistant');
      for (const message of fallback) message.showActions = message === finalAssistant;
      setFallbackMsgs(fallback);
      reconcileLocal(
        mineHist.filter((h) => h.role === 'assistant').map((h) => h.content),
        mineHist.filter((h) => h.role === 'user').map((h) => h.content),
      );
      setLoadError(null);
    } catch (e) {
      // Event-driven reloads surface failures inline instead of console.warn,
      // which left an empty thread with no explanation.
      if (current()) setLoadError(e instanceof Error ? e.message : String(e));
    } finally {
      if (fullRead.current?.request === request) fullRead.current = undefined;
      if (current()) {
        setHistoryLoading(false);
        if (refreshDetails) await loadDetails((() => { const cached = readThreadCache(cacheKey)?.sections; return Array.isArray(cached) ? cached : []; })());
      }
    }
  }, [cacheKey, conversation.dir, conversation.pending, conversation.running, conversation.sessionId, conversation.threadId, conversation.worktree, sessionIdSet, sessionKey, threadScope]);

  // A follow-up adds a new session to the thread. The event subscription is
  // keyed by the full session set, so a new id re-subscribes; this reload also
  // merges its durable rows instead of waiting for the next boundary event.
  useEffect(() => {
    const previous = previousSessionIdsRef.current;
    previousSessionIdsRef.current = sessionIdSet;
    if (sessionIdSet.size === 0) return;
    const added = [...sessionIdSet].some((id) => !previous.has(id));
    if (!added) return;
    if (!mounted.current) return;
    void loadThread();
  }, [loadThread, sessionIdSet]);

  /**
   * The thread-level boundary is the last resort: re-rendering the same cached
   * projection would throw again. Drop the cache, clear the live mirrors and
   * refetch the durable thread from the backend instead.
   */
  const retryThread = useCallback(() => {
    clearThreadCache(cacheKey);
    setSections([]);
    setFallbackMsgs([]);
    setLiveText('');
    liveTextRef.current = '';
    setLiveReasoning('');
    liveReasoningRef.current = '';
    setLiveTools([]);
    setLiveRunStatuses({});
    setPendingReasoning([]);
    setSteerEchoes([]);
    setLocalEchoes([]);
    setRecovery(null);
    setStalled(false);
    setRunError(null);
    setRunErrorAt(null);
    setPlanPreview(null);
    setLoadError(null);
    setHistoryLoading(true);
    window.setTimeout(() => {
      if (mounted.current) void loadThread(true);
    }, 0);
  }, [cacheKey, loadThread]);

  // The backend records the instruction sources it applied after the first
  // successful provider step and publishes this event post-commit. Refresh just
  // the marker block so "Instructions updated" appears in the open thread
  // without waiting for the next transcript reload. The refs keep this listener
  // stable while tokens stream (loadThread is recreated when run state changes).
  const loadThreadRef = useRef(loadThread);
  loadThreadRef.current = loadThread;
  const threadIdRef = useRef(conversation.threadId);
  threadIdRef.current = conversation.threadId;
  useEffect(() => globalEventBus.on('session.instructions.updated', (payload) => {
    const row = asRecord(payload);
    if (!row) return;
    const sessionId = row.session_id;
    const threadId = row.thread_id;
    if (
      !(typeof sessionId === 'string' && sessionIdSetRef.current.has(sessionId)) &&
      !(typeof threadId === 'string' && threadId === threadIdRef.current)
    ) {
      return;
    }
    if (!mounted.current) return;
    void loadThreadRef.current(true, false, true);
  }), []);

  useEffect(() => globalEventBus.on('session.notice', (payload) => {
    const id = asRecord(payload)?.session_id;
    if (typeof id === 'string' && sessionIdSetRef.current.has(id)) void loadThread();
  }), [loadThread]);

  // A remote tool that needs a key or a trusted host key opens the same dock
  // as a questionnaire. The event names the session; only surface it in the
  // thread that produced it so the retry follow-up lands in the right place.
  useEffect(() => {
    return globalEventBus.on<RemoteCredentialRequest>('remote.credential_required', (payload) => {
      if (!payload || typeof payload.server_id !== 'string') return;
      if (
        payload.session_id &&
        conversation.sessionId &&
        payload.session_id !== conversation.sessionId
      ) {
        return;
      }
      setRemoteCredential(payload);
      setDismissedRemote(null);
    });
  }, [conversation.sessionId]);

  useEffect(() => {
    setRemoteCredential(null);
    setDismissedRemote(null);
  }, [conversation.sessionId]);

  // A restore from the rail rewrites the checkout but emits no session event,
  // so the thread asks for a reload explicitly.
  useEffect(() => {
    if (!surfaceActive) return;
    const onRefresh = () => void loadThread();
    window.addEventListener('haru:thread-refresh', onRefresh);
    return () => window.removeEventListener('haru:thread-refresh', onRefresh);
  }, [loadThread, surfaceActive]);

  // Bounded repair, not a poll: a wake re-reads the durable transcript once so
  // anything missed while the window was suspended is picked up. Durable events
  // replayed by the harness bridge already land in the subscriptions above.
  useEffect(() => {
    if (!surfaceActive) return;
    const onWake = () => {
      if (document.visibilityState !== 'visible') return;
      if (!mounted.current) return;
      void loadThread();
    };
    window.addEventListener('focus', onWake);
    window.addEventListener('online', onWake);
    document.addEventListener('visibilitychange', onWake);
    return () => {
      window.removeEventListener('focus', onWake);
      window.removeEventListener('online', onWake);
      document.removeEventListener('visibilitychange', onWake);
    };
  }, [loadThread, surfaceActive]);

  // Model/thinking changes are recorded by the composer; reload so the
  // checkpoint block lands at the right point in the timeline.
  useEffect(() => {
    if (!surfaceActive) return;
    const onMarker = () => void loadThread(true, false, true);
    window.addEventListener('haru:thread-marker', onMarker);
    window.addEventListener('haru:checkpoints-changed', onMarker);
    return () => {
      window.removeEventListener('haru:thread-marker', onMarker);
      window.removeEventListener('haru:checkpoints-changed', onMarker);
    };
  }, [loadThread, surfaceActive]);

  // Instructions saved from Settings are a transcript event: record them on
  // the open thread so the update is visible where it matters.
  useEffect(() => {
    if (!surfaceActive) return;
    const onInstructions = (event: Event) => {
      const scope =
        (event as CustomEvent<{ scope?: string }>).detail?.scope ?? 'agent instructions';
      if (!conversation.threadId) return;
      void harnessThreadMarkerAdd({
        threadId: conversation.threadId,
        kind: 'instructions',
        payload: { scope },
      })
        .then(() => window.dispatchEvent(new Event('haru:thread-marker')))
        .catch(() => {
          /* the marker is informational */
        });
    };
    window.addEventListener('haru:instructions-updated', onInstructions);
    return () => window.removeEventListener('haru:instructions-updated', onInstructions);
  }, [conversation.threadId, surfaceActive]);

  // The thread is event-driven. While a run is live the backend publishes
  // text deltas (batched below into one paint) and boundary events; the old
  // 2.5 s poll made the window feel laggy and re-read every section even when
  // nothing had happened.
  useEffect(() => {
    setLiveText('');
    liveTextRef.current = '';
    setLiveReasoning('');
    liveReasoningRef.current = '';
    setLiveTools([]);
    setPendingReasoning([]);
    setLiveRunStatuses({});
    setContextSnapshot(null);
    setPlanPendingId(null);
    setPlanHandled(null);
    setPlanPreview(null);
    setPlanEditorOpen(false);
    setRecovery((previous) => previous?.sessionId === conversation.sessionId ? previous : null);
  }, [conversation.sessionId, conversation.threadId]);

  // Terminal transition proven by reconciliation: drop every optimistic steer
  // and live mirror so the composer cannot stay in Steer mode. The visible
  // reply is not dropped with them: it moves to `heldReply` until the durable
  // transcript contains it.
  const holdLiveReply = useCallback(() => {
    const text = liveTextRef.current.trim();
    if (!text) return;
    const outcome = lastRunOutcomeRef.current;
    setHeldReply((previous) =>
      previous && previous.text.trim().length >= text.length ? previous : { text, outcome },
    );
  }, []);

  useEffect(() => {
    if (!provenTerminal) return;
    holdLiveReply();
    liveTextRef.current = '';
    liveReasoningRef.current = '';
    setLiveText('');
    setLiveReasoning('');
    setLiveTools([]);
    setLiveRunStatuses({});
    setPendingReasoning([]);
    setSteerEchoes([]);
    setRecovery(null);
  }, [provenTerminal, holdLiveReply]);

  useEffect(() => {
    const cached = readThreadCache(cacheKey);
    const sameSessions = cached?.sessionKey === sessionKey;
    const fresh = sameSessions && Date.now() - (cached.fullReadAt ?? 0) < 15_000;
    if (cached && conversation.running) cached.fullReadAt = undefined;
    void loadThread(true, sameSessions && conversation.running, fresh && !conversation.running, true);
    if (!conversation.running) return;

    let timer: number | null = null;
    let reloadDetails = false;
    const scheduleLoad = (delay = 120, refreshDetails = false) => {
      reloadDetails ||= refreshDetails;
      if (timer !== null) window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        timer = null;
        if (fullRead.current?.scope === threadScope) {
          scheduleLoad(120);
          return;
        }
        void loadThread(reloadDetails, true);
        reloadDetails = false;
      }, delay);
    };

    const flushLive = () => {
      liveFrameRef.current = null;
      setLiveText(liveTextRef.current);
      setLiveReasoning(liveReasoningRef.current);
    };
    const queuePaint = () => {
      if (liveFrameRef.current !== null) return;
      liveFrameRef.current = window.requestAnimationFrame(flushLive);
    };
    const markActivity = () => {
      lastActivityRef.current = Date.now();
      setStalled(false);
    };
    const sessionIdOf = (payload: unknown): string | null => {
      if (!payload || typeof payload !== 'object') return null;
      const sid = (payload as Record<string, unknown>).session_id;
      return typeof sid === 'string' ? sid : null;
    };
    const markLiveRunStatus = (status: string, sessionId: string | null) => {
      const outcome = classifyRunOutcome(status);
      if (!outcome || !sessionId) return;
      setLiveRunStatuses((previous) => {
        const prior = previous[sessionId];
        // A later `finish` must not upgrade an aborted run to completed: the
        // worst terminal outcome of the session is the honest one.
        const merged = prior ? worseRunOutcome(prior.outcome, outcome) : outcome;
        return { ...previous, [sessionId]: { sessionId, outcome: merged, ts: Date.now() } };
      });
    };

    // Every session that ever contributed to this thread, not only the one
    // that happened to be latest when the view mounted.
    const isMine = (payload: unknown): payload is Record<string, unknown> => {
      const sid = sessionIdOf(payload);
      return Boolean(sid && sessionIdSetRef.current.has(sid));
    };

    const offDelta = globalEventBus.on('session.text.delta', (payload) => {
      if (!isMine(payload)) return;
      markActivity();
      setRecovery(null);
      const text = typeof payload.text === 'string' ? payload.text : '';
      if (!text) return;
      liveTextRef.current += text;
      queuePaint();
    });

    const offEnded = globalEventBus.on('session.text.ended', (payload) => {
      if (!isMine(payload)) return;
      markActivity();
      if (typeof payload.text === 'string') {
        liveTextRef.current = payload.text;
        queuePaint();
      }
      // Persist the finished message before dropping the optimistic copy.
      scheduleLoad(0);
    });

    const offReasoning = globalEventBus.on('session.reasoning.delta', (payload) => {
      if (!isMine(payload)) return;
      markActivity();
      setRecovery(null);
      const text = typeof payload.text === 'string' ? payload.text : '';
      if (!text) return;
      liveReasoningRef.current += text;
      queuePaint();
    });

    const offReasoningEnded = globalEventBus.on('session.reasoning.ended', (payload) => {
      if (!isMine(payload)) return;
      markActivity();
      if (typeof payload.text === 'string' && payload.text.trim()) {
        liveReasoningRef.current = payload.text;
        queuePaint();
      }
    });

    const updateTool = (payload: unknown, status: 'running' | 'ok' | 'error') => {
      if (!isMine(payload)) return;
      markActivity();
      const row = payload as Record<string, unknown>;
      const name = typeof row.name === 'string' ? row.name : '';
      if (!name || name === 'stage') return;
      const id = typeof row.call_id === 'string' ? row.call_id : undefined;
      const input = asRecord(row.input) ?? asRecord(row.arguments);
      const output =
        typeof row.output === 'string' ? row.output : typeof row.error === 'string' ? row.error : undefined;
      const now = Date.now();
      setLiveTools((prev) => {
        let at = -1;
        if (id) {
          at = prev.findIndex((t) => t.id === id);
        } else {
          const ridx = [...prev].reverse().findIndex((t) => t.name === name && t.status === 'running');
          if (ridx >= 0) at = prev.length - 1 - ridx;
        }
        if (at >= 0) {
          const next = [...prev];
          next[at] = {
            ...next[at],
            status,
            input: input ?? next[at].input,
            output: output ?? next[at].output,
            startedAt: next[at].startedAt ?? (status === 'running' ? now : undefined),
            endedAt: status === 'running' ? next[at].endedAt : now,
          };
          return next;
        }
        return [
          ...prev,
          {
            id,
            sessionId: sessionIdOf(payload) ?? conversation.sessionId,
            name,
            status,
            input,
            output,
            startedAt: status === 'running' ? now : undefined,
            endedAt: status === 'running' ? undefined : now,
          },
        ];
      });
    };

    const providerStatusKinds: Record<string, RunRecovery['kind']> = {
      'session.provider.waiting': 'waiting',
      'session.provider.streaming': 'streaming',
      'session.provider.stall': 'stall',
      'session.compaction.started': 'context',
      'session.context.truncated': 'context',
    };
    const offProviderStatus = Object.entries(providerStatusKinds).map(([name, kind]) =>
      globalEventBus.on(name, (payload) => {
        if (!isMine(payload)) return;
        markActivity();
        setRecovery({ sessionId: sessionIdOf(payload) ?? conversation.sessionId, kind });
      }),
    );
    const clearProviderStatus = (payload: unknown) => {
      if (!isMine(payload)) return;
      const sid = sessionIdOf(payload);
      setRecovery((previous) => (!sid || previous?.sessionId === sid ? null : previous));
    };
    const offProviderSettled = globalEventBus.on('session.provider.responded', clearProviderStatus);
    const offProviderCancelled = globalEventBus.on('session.provider.cancelled', clearProviderStatus);

    const offSteerUndelivered = globalEventBus.on('session.steer.undelivered', (payload) => {
      const data = payload as Record<string, unknown>;
      if (!isMine(payload)) return;
      const steerId = typeof data.steer_id === 'string' ? data.steer_id : undefined;
      const message = typeof data.message === 'string' ? data.message : '';
      setSteerEchoes((prev) =>
        prev.filter((echo) => echo.id !== steerId && echo.text.trim() !== message.trim()),
      );
      useAgentWindowStore
        .getState()
        .showSyncNote('A queued steer was not delivered because the run ended first.');
    });

    const offRecovery = globalEventBus.on('session.run.recovery', (payload) => {
      if (!isMine(payload)) return;
      const next = readRunRecovery(payload);
      if (!next) return;
      markActivity();
      liveTextRef.current = '';
      if (next.kind === 'provider' || next.kind === 'context') {
        liveReasoningRef.current = '';
      }
      queuePaint();
      setRecovery(next);
    });

    const boundary = [
      'session.step.started',
      'session.tool.started',
      'session.tool.success',
      'session.tool.failed',
      'session.context.snapshot',
      'session.step.ended',
      'session.plan.awaiting',
      'session.plan.approved',
      'session.plan.rejected',
      'session.plan.expired',
      'session.planflow.ready',
      'session.finish',
      'session.error',
      'session.steer.delivered',
      'session.checkpoint.created',
      'session.compaction.ended',
      'session.artifact.created',
    ].map((name) =>
      globalEventBus.on(name, (payload) => {
        if (!isMine(payload)) return;
        markActivity();
        if (name === 'session.context.snapshot') {
          setContextSnapshot(payload as ContextSnapshot);
          return;
        }
        if (name === 'session.step.started') {
          const reasoning = liveReasoningRef.current;
          if (reasoning.trim()) {
            setPendingReasoning((previous) => [...previous, reasoning]);
          }
          liveTextRef.current = '';
          liveReasoningRef.current = '';
          queuePaint();
          return;
        }
        if (name === 'session.tool.started') {
          setRecovery(null);
          updateTool(payload, 'running');
        } else if (name === 'session.tool.success') updateTool(payload, 'ok');
        else if (name === 'session.tool.failed') updateTool(payload, 'error');
        if (name === 'session.step.ended') {
          const finish = (payload as Record<string, unknown>).finish;
          if (finish === 'aborted') markLiveRunStatus('aborted', sessionIdOf(payload));
        }
        if (name === 'session.checkpoint.created') {
          window.dispatchEvent(new Event('haru:checkpoint-created'));
        }
        if (name === 'session.error') {
          const message = (payload as Record<string, unknown>).message;
          const text = typeof message === 'string' && message.trim() ? message : 'The run failed.';
          // `session.error` is also used for recoverable mid-run problems.
          // Do not invent a terminal row here; the durable section status (or
          // an explicit finish/abort event) is the authority.
          setRunError(text);
          setRunErrorAt(Date.now());
        }
        if (name === 'session.plan.awaiting') {
          const data = payload as Record<string, unknown>;
          const sid = data.session_id;
          if (typeof sid === 'string') setPlanPendingId(sid);
          const eventGoal = typeof data.goal === 'string' && data.goal.trim() ? data.goal.trim() : activePlanGoalRef.current;
          const nextPlan = planFromEventList(data.tasks, eventGoal);
          if (nextPlan) setPlanPreview(nextPlan);
          setPlanRevision((revision) => revision + 1);
        }
        if (name === 'session.planflow.ready') {
          const data = payload as Record<string, unknown>;
          const eventGoal = typeof data.goal === 'string' && data.goal.trim() ? data.goal.trim() : activePlanGoalRef.current;
          const nextPlan = planFromEventList(data.items, eventGoal);
          if (nextPlan) setPlanPreview(nextPlan);
          setPlanRevision((revision) => revision + 1);
        }
        if (name === 'session.plan.rejected' || name === 'session.plan.expired') {
          const sid = (payload as Record<string, unknown>).session_id;
          if (typeof sid === 'string') {
            setPlanHandled(sid);
            setPlanPendingId((prev) => (prev === sid ? null : prev));
            setPlanPreview(null);
          }
          setPlanRevision((revision) => revision + 1);
        }
        if (name === 'session.plan.approved') {
          // Approved by the user in another surface, or auto-approved by the
          // saved preference: the gate is settled, never answer it twice.
          const sid = (payload as Record<string, unknown>).session_id;
          if (typeof sid === 'string') {
            planActionRef.current.add(sid);
            setPlanHandled(sid);
            setPlanPendingId((prev) => (prev === sid ? null : prev));
            setPlanPreview(null);
          }
          setPlanRevision((revision) => revision + 1);
        }
        if (name === 'session.step.ended' || name === 'session.finish' || name === 'session.error') {
          setPlanRevision((revision) => revision + 1);
        }
        if (name === 'session.finish' || name === 'session.error') {
          const sid = (payload as Record<string, unknown>).session_id;
          setPlanPendingId((prev) => (prev === sid ? null : prev));
          setPlanPreview(null);
          setRecovery(null);
          queuePaint();
          if (name === 'session.finish') markLiveRunStatus('completed', sessionIdOf(payload));
        }
        if (name === 'session.tool.started') return;
        scheduleLoad(120, name === 'session.finish' || name === 'session.error' ||
          name === 'session.checkpoint.created' || name === 'session.artifact.created');
      }),
    );

    return () => {
      if (timer !== null) window.clearTimeout(timer);
      if (liveFrameRef.current !== null) window.cancelAnimationFrame(liveFrameRef.current);
      liveFrameRef.current = null;
      offDelta();
      offEnded();
      offReasoning();
      offReasoningEnded();
      offRecovery();
      offSteerUndelivered();
      offProviderSettled();
      offProviderCancelled();
      for (const off of offProviderStatus) off();
      for (const off of boundary) off();
    };
  }, [cacheKey, loadThread, conversation.running, conversation.sessionId, sessionKey, threadScope]);

  useLayoutEffect(() => {
    const top = readThreadCache(cacheKey)?.scrollTop;
    const body = bodyRef.current;
    if (top === undefined || !body) return;
    body.scrollTop = top;
    setAtBottom(body.scrollHeight - body.scrollTop - body.clientHeight < 48);
  }, [cacheKey]);

  useEffect(() => {
    // Only follow new output when the reader is already at the bottom. Yanking
    // a transcript down while someone is reading an earlier turn is the most
    // common complaint about chat UIs.
    if (!stickRef.current) return;
    bodyRef.current?.scrollTo({ top: bodyRef.current.scrollHeight });
  }, [sections, fallbackMsgs.length, liveText.length, liveReasoning.length, liveTools.length, localEchoes.length]);

  // A new run clears the old failure; a successful reload clears a live error
  // that the reload has now explained.
  useEffect(() => {
    if (streaming) {
      setRunError(null);
      setRunErrorAt(null);
      return;
    }
    const last = sections[sections.length - 1];
    const lastEnded = last?.ended_at_ms ?? last?.started_at_ms ?? 0;
    // Keep an error that arrived after the last persisted section ended: a
    // dropped finish can leave the provider/vision rejection only in the live
    // event, and the durable row may already look completed. A newer successful
    // section clears it, but a vision rejection stays until a new run starts so
    // the actionable "switch model / resend" guidance is never swallowed.
    if (
      last &&
      last.status !== 'failed' &&
      lastEnded > (runErrorAt ?? 0) &&
      !isVisionFailure(runError)
    ) {
      setRunError(null);
      setRunErrorAt(null);
    }
  }, [streaming, sections, runErrorAt, runError]);

  // Reconciliation can flip `streaming` off without a `session.finish` event.
  // Drop the local live mirrors and reload the durable transcript so the
  // "Working 9 steps" block cannot survive a terminal run. The reply text is
  // held (not cleared) until the reload proves it was persisted.
  useEffect(() => {
    if (wasStreamingRef.current && !streaming) {
      holdLiveReply();
      liveTextRef.current = '';
      liveReasoningRef.current = '';
      setLiveText('');
      setLiveReasoning('');
      setLiveTools([]);
      setLiveRunStatuses({});
      setPendingReasoning([]);
      setSteerEchoes([]);
      setLocalEchoes([]);
      setRecovery(null);
      setStalled(false);
      // Keep `runError`: a dropped finish can be the only place a terminal
      // vision/provider failure is described. The reload merges the durable
      // transcript; the banner above stays visible.
      window.setTimeout(() => {
        if (mounted.current) void loadThread();
      }, 250);
    }
    wasStreamingRef.current = streaming;
  }, [holdLiveReply, loadThread, streaming]);

  const lastSection = sections[sections.length - 1];
  const sectionError = lastSection && lastSection.status === 'failed' ? (lastSection.error ?? null) : null;
  const failure = runError ?? sectionError;

  // A persisted pending plan is only actionable while its run is live: after a
  // restart the recovery toast resumes the run first, so the card must not
  // offer an approval the backend has no session to receive.
  const planCandidate =
    planPendingId ??
    (streaming
      ? [...sections].reverse().find((section) => section.plan_pending)?.session_id ?? null
      : null);
  const pendingPlan = planCandidate && planCandidate !== planHandled ? planCandidate : null;
  const pendingSection = useMemo(
    () => (pendingPlan ? sections.find((section) => section.session_id === pendingPlan) : undefined),
    [pendingPlan, sections],
  );
  const rawPlanGoal = (
    pendingSection?.goal ||
    sections[sections.length - 1]?.goal ||
    conversation.title ||
    'Plan ready'
  ).trim();
  const activePlanGoal =
    extractAttachmentDisplay(rawPlanGoal).text.trim() || 'Review execution plan';
  activePlanGoalRef.current = activePlanGoal;

  useEffect(() => {
    if (!pendingPlan) {
      setPlanPreview(null);
      return;
    }
    let alive = true;
    void planflowListTasks(conversation.dir)
      .then((tasks) => {
        if (!alive) return;
        if (!tasks.length) {
          setPlanPreview((prev) => prev ?? null);
          return;
        }
        setPlanPreview(tasksToPlan(tasks, activePlanGoal));
      })
      .catch(() => {
        if (alive) setPlanPreview((prev) => prev ?? null);
      });
    return () => {
      alive = false;
    };
  }, [pendingPlan, planRevision, conversation.dir, activePlanGoal]);

  const approvePlan = useCallback(async () => {
    if (!pendingPlan || planActionRef.current.has(pendingPlan)) return;
    const sid = pendingPlan;
    planActionRef.current.add(sid);
    useAgentPrefs.getState().setExecutionMode('work');
    setPlanHandled(sid);
    setPlanPendingId(null);
    setPlanPreview(null);
    try {
      await harnessApprovePlan(sid);
    } catch (e) {
      useAgentWindowStore
        .getState()
        .showSyncNote(`Could not approve the plan: ${e instanceof Error ? e.message : String(e)}`);
    }
    window.setTimeout(() => void loadThread(), 600);
  }, [pendingPlan, loadThread]);

  const rejectPlan = useCallback(async () => {
    if (!pendingPlan || planActionRef.current.has(pendingPlan)) return;
    const sid = pendingPlan;
    planActionRef.current.add(sid);
    setPlanHandled(sid);
    setPlanPendingId(null);
    setPlanPreview(null);
    try {
      await harnessRejectPlan(sid);
    } catch {
      onStop();
    }
    window.setTimeout(() => void loadThread(), 400);
  }, [pendingPlan, loadThread, onStop]);
  const hint = useMemo(() => providerHint(failure), [failure]);
  const configFailure = useMemo(() => isConfigFailure(failure), [failure]);

  useEffect(() => {
    setErrorCopied(false);
  }, [failure]);

  useEffect(() => {
    if (!streaming) {
      setStalled(false);
      return;
    }
    lastActivityRef.current = Date.now();
    const timer = window.setInterval(() => {
      // A running tool (a long shell, a build, a test run) is work, not a
      // dead stream. The old fixed 90-second limit flagged those even though
      // the agent was still doing exactly what it was asked to do.
      if (currentToolRef.current || recovery) {
        setStalled(false);
        return;
      }
      if (Date.now() - lastActivityRef.current > 300_000) setStalled(true);
    }, 5000);
    return () => window.clearInterval(timer);
  }, [streaming, recovery]);

  useEffect(() => {
    if (!moreOpen) return;
    const onDown = (event: MouseEvent) => {
      const target = event.target as Element | null;
      if (!target?.closest('.haw-conv-more')) setMoreOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    return () => document.removeEventListener('mousedown', onDown);
  }, [moreOpen]);

  // Select-to-quote. The menu only appears for a real selection inside an
  // assistant reply: quoting the user's own words back at them is noise.
  const captureSelection = useCallback(() => {
    window.requestAnimationFrame(() => {
      const sel = window.getSelection();
      if (!sel || sel.isCollapsed || sel.rangeCount === 0) {
        setSelectionMenu(null);
        return;
      }
      const text = sel.toString().trim();
      if (text.length < 2) {
        setSelectionMenu(null);
        return;
      }
      const range = sel.getRangeAt(0);
      const node = range.commonAncestorContainer;
      const el = node.nodeType === Node.TEXT_NODE ? node.parentElement : (node as Element);
      if (!el || !bodyRef.current?.contains(el) || !el.closest('.haw-bubble-assistant')) {
        setSelectionMenu(null);
        return;
      }
      const rect = range.getBoundingClientRect();
      if (!rect.width && !rect.height) {
        setSelectionMenu(null);
        return;
      }
      setSelectionMenu({
        x: Math.min(window.innerWidth - 90, Math.max(90, rect.left + rect.width / 2)),
        y: Math.max(64, rect.top - 8),
        text: text.slice(0, 4000),
      });
    });
  }, []);

  useEffect(() => {
    if (!surfaceActive) return;
    const onDown = (event: MouseEvent) => {
      const target = event.target as Element | null;
      if (!target?.closest('.haw-selection-toolbar')) setSelectionMenu(null);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('mouseup', captureSelection);
    document.addEventListener('keyup', captureSelection);
    document.addEventListener('touchend', captureSelection);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('mouseup', captureSelection);
      document.removeEventListener('keyup', captureSelection);
      document.removeEventListener('touchend', captureSelection);
    };
  }, [captureSelection, surfaceActive]);

  const quoteSelection = useCallback(() => {
    if (!selectionMenu) return;
    setQuoteRequest({ text: selectionMenu.text, nonce: Date.now() });
    setSelectionMenu(null);
    window.getSelection()?.removeAllRanges();
  }, [selectionMenu]);

  const handleScroll = useCallback((event: ReactUIEvent<HTMLDivElement>) => {
    setSelectionMenu(null);
    const el = event.currentTarget;
    const nearBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
    stickRef.current = nearBottom;
    // Scroll fires in bursts; only commit when the derived state changes so a
    // long transcript is not re-rendered once per scroll event.
    setAtBottom((previous) => (previous === nearBottom ? previous : nearBottom));
    const cached = readThreadCache(cacheKey);
    if (cached) cached.scrollTop = nearBottom ? undefined : el.scrollTop;
  }, [cacheKey]);

  const openComponent = useCallback((id: string) => {
    try {
      sessionStorage.setItem('haru:canvas-target', id);
    } catch {
      /* storage can be unavailable */
    }
    openWorkspaceTab('canvas');
    window.setTimeout(() => {
      window.dispatchEvent(new CustomEvent('haru:open-component', { detail: { id } }));
    }, 120);
  }, [openWorkspaceTab]);

  const jumpToLatest = useCallback(() => {
    const el = bodyRef.current;
    if (!el) return;
    stickRef.current = true;
    setAtBottom(true);
    el.scrollTo({ top: el.scrollHeight, behavior: 'smooth' });
  }, []);

  useEffect(() => {
    if (!surfaceActive) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && panelOpen) {
        closeWorkspacePanel();
      }
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [panelOpen, closeWorkspacePanel, surfaceActive]);

  const flat = useMemo(() => flattenSections(sections), [sections]);
  const runStatusRows = useMemo(
    () =>
      buildRunStatusRows(sections, Object.values(liveRunStatuses)),
    [sections, liveRunStatuses],
  );
  lastRunOutcomeRef.current = runStatusRows[runStatusRows.length - 1]?.outcome ?? null;
  const messages = useMemo(
    () => mergeThreadMessages(flat, fallbackMsgs, liveTools, sessionIdSet),
    [flat, fallbackMsgs, liveTools, sessionIdSet],
  );

  // The held reply is a stopgap: drop it as soon as the durable transcript
  // carries the same text, so the answer never renders twice and is never
  // lost to a reload race.
  useEffect(() => {
    if (!heldReply) return;
    const normalize = (value: string) => value.replace(/\s+/g, ' ').trim();
    const held = normalize(heldReply.text);
    if (!held) {
      setHeldReply(null);
      return;
    }
    const persisted = flat.some(
      (message) =>
        message.role === 'assistant' && normalize(messageAnswerText(message)).includes(held),
    );
    if (persisted) setHeldReply(null);
  }, [flat, heldReply]);

  // A new run or another thread makes a held reply irrelevant.
  useEffect(() => {
    setHeldReply(null);
  }, [conversation.threadId]);
  useEffect(() => {
    if (streaming) setHeldReply(null);
  }, [streaming]);

  const lastRunRow = runStatusRows[runStatusRows.length - 1];
  const replyAfterLastUser = useMemo(() => {
    for (let index = messages.length - 1; index >= 0; index -= 1) {
      const message = messages[index];
      if (message.role === 'user') return false;
      if (message.role === 'assistant' && messageAnswerText(message).trim()) return true;
    }
    return false;
  }, [messages]);
  const terminalNoReply = Boolean(
    !runVisible &&
      lastRunRow &&
      (lastRunRow.outcome === 'stopped' || lastRunRow.outcome === 'failed') &&
      !heldReply &&
      !replyAfterLastUser,
  );

  const activeQuestion = useMemo(() => {
    if (conversation.running) return null;
    // Only the latest reply can be waiting on an answer. Scanning older turns
    // would resurrect a question the thread already moved past, and a user
    // message after it means the thread has already answered.
    let latest = -1;
    for (let index = messages.length - 1; index >= 0; index -= 1) {
      const candidate = messages[index];
      if (candidate.role === 'assistant' && candidate.content.trim()) {
        latest = index;
        break;
      }
    }
    if (latest < 0) return null;
    if (messages.slice(latest + 1).some((candidate) => candidate.role === 'user')) return null;
    const message = messages[latest];
    const spec = extractQuestionSpec(message.content);
    // The card replaces the composer; only dock questions the card can answer.
    // A free-form question stays inline with the composer visible.
    if (!spec || spec.questions.some((item) => item.options.length === 0)) return null;
    return { key: message.key, spec };
  }, [conversation.running, messages]);
  const dockedQuestion =
    activeQuestion && activeQuestion.key !== answeredQuestionKey ? activeQuestion : null;
  const remoteKey = remoteCredential
    ? `${remoteCredential.server_id}:${remoteCredential.kind}:${remoteCredential.fingerprint ?? ''}`
    : null;
  const activeRemote =
    remoteCredential && remoteKey !== dismissedRemote ? remoteCredential : null;

  const unmatchedTools = useMemo(() => {
    const attached = new Set(messages
      .filter((message) =>
        sessionIdSet.has(message.key.slice(0, Math.max(0, message.key.indexOf(':')))))
      .flatMap((message) => (Array.isArray(message.tools) ? message.tools : []).map((tool) => tool.id)));
    return liveTools.filter((tool) => !tool.id || !attached.has(tool.id));
  }, [messages, liveTools, sessionIdSet]);

  const userMessages = useMemo(() => messages.filter((message) => message.role === 'user'), [messages]);
  const currentTool = useMemo(
    () => unmatchedTools.find((tool) => tool.status === 'running')?.name ?? null,
    [unmatchedTools],
  );
  currentToolRef.current = currentTool;
  const jumpToMessage = useCallback((key: string) => {
    const escaped = typeof CSS !== 'undefined' && CSS.escape ? CSS.escape(key) : key;
    const scroll = bodyRef.current;
    const node = scroll?.querySelector(`[data-thread-key="${escaped}"]`);
    if (!scroll || !node) return;
    const top = scroll.scrollTop + node.getBoundingClientRect().top - scroll.getBoundingClientRect().top;
    scroll.scrollTo({
      top: top - 24,
      behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth',
    });
  }, []);

  const lastUserMessage = userMessages[userMessages.length - 1];
  const visionFailure = useMemo(() => isVisionFailure(failure), [failure]);
  const canResendVision = Boolean(
    visionFailure &&
    (lastUserMessage?.attachments ?? []).some((file) => isVisionMediaType(file.mediaType)),
  );

  // Context is the size of the last prompt, not the sum of every turn: the
  // provider re-sends the window each time, so adding turn totals would count
  // the same tokens many times over.
  const latestUsage = useMemo(() => {
    const assistant = [...messages].reverse().find((message) =>
      message.role === 'assistant' &&
      sessionIdSet.has(message.key.slice(0, Math.max(0, message.key.indexOf(':')))) &&
      message.usage,
    );
    return assistant?.usage;
  }, [messages, sessionIdSet]);
  const currentContextSnapshot =
    contextSnapshot?.session_id === conversation.sessionId ? contextSnapshot : null;

  // A thread without a worktree still knows which files it touched. The review
  // pane uses this list when an inline diff is unavailable, so "Changes" is
  // never an empty screen after a normal project-checkout run.
  const threadChangedFiles = useMemo(() => {
    const map = new Map<string, string>();
    for (const section of sections) {
      for (const file of section.files_changed ?? []) map.set(file.path, file.action);
    }
    return [...map].map(([path, action]) => ({ path, action }));
  }, [sections]);

  // Messages and state markers share one timeline. Sorting by timestamp is
  // enough because both are recorded at the moment they happen; a marker is
  // never back-dated.
  // The overview is the user's side of the conversation only. Each bar is one
  // prompt; its preview pairs that prompt with the assistant reply that
  // followed it. The reply is read from the slice between this prompt and the
  // next one rather than a global key map, so a reordered or multi-session
  // transcript cannot attach the wrong answer.
  const minimapMessages = useMemo(() => buildMinimapMessages(messages), [messages]);

  const timeline = useMemo<TimelineItem[]>(
    () => buildTimeline(messages, markers, threadCheckpoints, runStatusRows),
    [markers, messages, runStatusRows, threadCheckpoints],
  );

  const timelineBlocks = useMemo<TimelineBlock[]>(() => foldTimelineBlocks(timeline), [timeline]);

  const lastBlock = timelineBlocks[timelineBlocks.length - 1];
  // `false` = mount at the animate values, so the row is visible on the first
  // paint instead of fading in. See `animateRows` above.
  const rowInitial = animateRows ? { opacity: 0, y: 4 } : false;
  const trailingWork = lastBlock?.kind === 'work'
    ? lastBlock.messages
    : lastBlock?.item.kind === 'message' && isWorkOnlyMessage(lastBlock.item.message)
      ? [lastBlock.item.message]
      : [];
  const liveStoredWork = conversation.running && trailingWork.every(
    (message) => message.key.startsWith(`${conversation.sessionId}:`),
  ) ? trailingWork : [];

  // The live agent block already carries the trailing stored work, so the
  // duplicate timeline block is dropped before grouping.
  const displayBlocks = useMemo(
    () => timelineBlocks.filter((block) => !(block === lastBlock && liveStoredWork.length > 0)),
    [timelineBlocks, lastBlock, liveStoredWork.length],
  );
  // Consecutive activity rows become one ultra-light group; older groups fold
  // into "Earlier activity" so a long thread keeps a constant number of them.
  const activityRuns = useMemo(
    () =>
      capActivityRuns(
        buildActivityRuns(
          displayBlocks,
          (block) => blockActivitySignal(block) !== null,
          (block) => block.key,
        ),
        undefined,
        // An error group stays its own row instead of being folded into a
        // possibly huge "Earlier activity" group.
        (entries) => summarizeActivityBlocks(entries).hasError,
      ),
    [displayBlocks],
  );
  // The answer leads and the trace follows: in each run segment the collapsed
  // activity row moves behind the assistant's final message instead of
  // stacking above it.
  const orderedActivityRuns = useMemo(
    () => orderActivityAfterAnswer(activityRuns, isUserBlock, isAnswerBlock),
    [activityRuns],
  );


  const handleSubmit = useCallback(
    async (text: string, meta: ComposerSubmitMeta | undefined) => {
      // Same module-level lock as the IDE chat: a duplicate prompt from either
      // surface is a no-op instead of a second session for this thread.
      const releaseSend = acquireThreadSend(conversation.dir, conversation.threadId, text);
      if (!releaseSend) {
        useAgentWindowStore
          .getState()
          .showSyncNote(duplicateSendMessage(conversation.dir, conversation.threadId));
        return;
      }
      const placeholderId = `pending-${Date.now().toString(36)}`;
      const echoId = `echo-${Date.now().toString(36)}`;
      const ts = Date.now();
      stickRef.current = true;
      setAtBottom(true);
      setLocalEchoes((prev) => [
        ...prev,
        { id: echoId, text, attachments: meta?.attachments },
      ]);
      useAgentWindowStore.getState().addPending({
        sessionId: placeholderId,
        threadId: conversation.threadId,
        dir: conversation.dir,
        worktree: activeWorktree ?? undefined,
        worktreeBranch: activeBranch ?? undefined,
        remoteServerId: activeRemoteServerId ?? undefined,
        prompt: text,
        ts,
      });
      try {
        // The profile is read here rather than discarded. `void meta` used to sit
        // in this function, so the composer's model, thinking mode and thinking
        // level applied to the FIRST message and silently reverted on every
        // follow-up - the controls were on screen and did nothing.
        const profile = useStore.getState().profile;
        const history = buildThreadHistory({ sections, messages: fallbackMsgs });
        // Every file is recorded on the turn for the transcript; the backend
        // additionally encodes the images as vision content and re-validates each
        // path against the checkout, so this list is a hint, not a trust grant.
        const files = (meta?.attachments ?? []).map((file) => ({
          path: file.path,
          media_type: file.mediaType ?? '',
        }));
        const executionMode = useAgentPrefs.getState().executionMode;
        const sessionMode = conversation.mode === 'general' ? 'general' : executionMode;
        const sessionId = await harnessStartTask({
          dir: conversation.dir,
          thread_id: conversation.threadId,
          worktree: activeWorktree ?? undefined,
          remote_server_id: activeRemoteServerId ?? undefined,
          prompt: text,
          history,
          mode: sessionMode,
          provider: profile?.aiEditApiProvider || undefined,
          model: profile?.aiModel || undefined,
          thinking_mode: profile?.aiThinkingMode || undefined,
          thinking_level: profile?.aiThinkingLevel || undefined,
          skills: meta?.skills,
          attachments: files.length > 0 ? files : undefined,
          fresh: true,
          auto_approve_plan: useAgentPrefs.getState().autoApprovePlans || undefined,
        });
        useAgentWindowStore.getState().addPending({
          sessionId,
          threadId: conversation.threadId,
          dir: conversation.dir,
          mode: sessionMode,
          worktree: activeWorktree ?? undefined,
          worktreeBranch: activeBranch ?? undefined,
          remoteServerId: activeRemoteServerId ?? undefined,
          prompt: text,
          ts,
        });
        useAgentWindowStore.getState().dropPending(placeholderId);
        // `queued-*` is a placeholder, not a session; the backend emits the real
        // id when the queue drains.
        if (!sessionId.startsWith('queued-')) {
          setLocalEchoes((prev) => prev.map((echo) => echo.id === echoId ? { ...echo, sessionId } : echo));
          void emitToAgentWindow(XW_EVENTS.sessionStarted, { sessionId, projectId: conversation.dir });
        } else {
          setLocalEchoes((prev) => prev.filter((echo) => echo.id !== echoId));
        }
        useAgentWindowStore.getState().openConversation(conversation.threadId, conversation.dir);
      } catch (e) {
        console.error('[haru-agent] follow-up task failed', e);
        setLocalEchoes((prev) => prev.filter((echo) => echo.id !== echoId));
        useAgentWindowStore.getState().dropPending(placeholderId);
        useAgentWindowStore.getState().showSyncNote(`Failed to send: ${String(e)}`);
      } finally {
        releaseSend();
      }
    },
    [conversation.dir, conversation.threadId, conversation.mode, sections, fallbackMsgs, activeWorktree, activeBranch, activeRemoteServerId],
  );

  const submitFromComposer = useCallback(
    (text: string, meta: ComposerSubmitMeta | undefined) => {
      const question = dockedQuestion;
      if (question && text.trim()) setAnsweredQuestionKey(question.key);
      return handleSubmit(text, meta);
    },
    [dockedQuestion, handleSubmit],
  );

  useEffect(() => {
    const acknowledged = new Set(localEchoes.filter((echo) => echo.sessionId && userMessages.some((message) =>
      message.key.startsWith(`${echo.sessionId}:`) && message.content.trim() === echo.text.trim(),
    )).map((echo) => echo.id));
    if (acknowledged.size) setLocalEchoes((prev) => prev.filter((echo) => !acknowledged.has(echo.id)));
  }, [userMessages, localEchoes]);

  const handleSendReview = useCallback(
    async (comments: ReviewComment[]) => {
      if (comments.length === 0) return;
      const notes = comments.map((c) => `- ${c.path}:${c.line} (${c.side} side): ${c.body}`).join('\n');
      await handleSubmit(
        `Address these review comments on the current changes. Keep working in this thread and worktree; do not discard unrelated work.\n\n${notes}`,
        undefined,
      );
      closeWorkspacePanel();
    },
    [handleSubmit, closeWorkspacePanel],
  );

  const handleAnswer = useCallback(
    (answer: string) => {
      void handleSubmit(answer, undefined);
    },
    [handleSubmit],
  );

  // A graph note is a pinned question about one symbol. Sending it turns the
  // pin into a prompt that names the node, so the agent can answer with the
  // actual logic rather than searching for what the user meant.
  const handleSendGraphNote = useCallback(
    async (note: GraphNote) => {
      const where = note.file
        ? `${note.file}${note.line ? `:${note.line}` : ''}`
        : note.node_id;
      await handleSubmit(
        `Graph note on ${note.label} (${where}) [${note.kind}]:\n\n${note.body}\n\nExplain how this part of the code actually works, what breaks or is missing, and propose a plan before changing anything.`,
        undefined,
      );
      closeWorkspacePanel();
    },
    [handleSubmit, closeWorkspacePanel],
  );

  const handleSteer = useCallback(
    async (text: string, meta?: ComposerSubmitMeta) => {
      // The live steer channel carries text only. Queue attachments for a
      // follow-up so the provider receives the image bytes with the message.
      if (meta?.attachments?.length) {
        await handleSubmit(text, meta);
        return;
      }
      try {
        const receipt = await harnessSendSteer(conversation.sessionId, text);
        if (receipt.status === 'undelivered') {
          // The run ended before this message could reach a turn boundary.
          // Say so instead of showing an echo the model will never see.
          useAgentWindowStore
            .getState()
            .showSyncNote(`Not delivered: the run had already stopped (${receipt.reason ?? 'terminal'}).`);
          return;
        }
        setSteerEchoes((prev) => [
          ...prev.filter((e) => e.text !== text),
          { id: receipt.steer_id ?? `steer-${Date.now().toString(36)}`, text },
        ]);
      } catch (e) {
        console.error('[haru-agent] steer failed', e);
        useAgentWindowStore.getState().showSyncNote(`Could not steer: ${String(e)}`);
      }
    },
    [conversation.sessionId, handleSubmit],
  );

  const queuedForThread = useMemo(
    () =>
      pending.filter((p) => p.sessionId.startsWith('queued-') && (p.threadId ?? p.sessionId) === conversation.threadId),
    [pending, conversation.threadId],
  );

  const cancelQueued = useCallback(async (sessionId: string) => {
    try {
      const removed = await harnessCancelQueued(sessionId);
      useAgentWindowStore.getState().dropPending(sessionId);
      if (!removed) {
        useAgentWindowStore
          .getState()
          .showSyncNote('That follow-up was no longer queued; it may have already started.');
      }
    } catch (e) {
      useAgentWindowStore
        .getState()
        .showSyncNote(`Could not cancel the follow-up: ${e instanceof Error ? e.message : String(e)}`);
    }
  }, []);

  const handleOpenInIde = useCallback(
    (path: string) => {
      void openProjectInMainWindow({
        dir: conversation.dir,
        worktree: activeWorktree ?? undefined,
        path: absoluteIn(activeWorktree, path),
      });
    },
    [conversation.dir, activeWorktree],
  );
  const openReadInIde = useCallback((messageKey: string, path: string, line?: number) => {
    const sessionId = messageKey.split(':', 1)[0];
    const section = sections.find((item) => item.session_id === sessionId);
    const worktree = section ? section.worktree : activeWorktree;
    void openProjectInMainWindow({
      dir: conversation.dir,
      worktree: worktree ?? undefined,
      path: absoluteIn(worktree ?? conversation.dir, path),
      line,
    });
  }, [activeWorktree, conversation.dir, sections]);

  // The Terminal tab is a log of the commands this thread already ran, built
  // from the same tool traces the transcript shows — one source of truth.
  const commands = useMemo<CommandEntry[]>(() => {
    const isRun = (name: string) => /^(run_command|run_terminal|execute_command|bash|shell)$/i.test(name);
    const out: CommandEntry[] = [];
    for (const message of messages) {
      for (const tool of message.tools ?? []) {
        if (!isRun(tool.name)) continue;
        const raw = tool.input?.command ?? tool.input?.cmd;
        if (typeof raw !== 'string' || !raw.trim()) continue;
        out.push({
          id: `${message.key}:${tool.id ?? out.length}`,
          command: raw,
          output: tool.output,
          status: tool.status,
        });
      }
    }
    for (const tool of unmatchedTools) {
      if (!isRun(tool.name)) continue;
      const raw = tool.input?.command ?? tool.input?.cmd;
      if (typeof raw !== 'string' || !raw.trim()) continue;
      out.push({ id: `live:${tool.id ?? out.length}`, command: raw, output: tool.output, status: tool.status });
    }
    return out;
  }, [messages, unmatchedTools]);

  const handleRevert = useCallback(async () => {
    if (conversation.running) return;
    const ok = window.confirm(
      'Restore the files the latest run wrote back to their pre-run content?\n\n' +
        'Haru only snapshots files it edited itself. Files it created are not deleted, ' +
        'and your own edits are untouched. The conversation is not rewritten.',
    );
    if (!ok) return;
    try {
      const { restored } = await harnessRevert(activeWorktree ?? conversation.dir, conversation.sessionId);
      useAgentWindowStore
        .getState()
        .showSyncNote(`Restored ${restored} file${restored === 1 ? '' : 's'} from the latest run.`);
      void loadThread();
    } catch (e) {
      const failure = classifyRevertError(e);
      useAgentWindowStore.getState().showSyncNote(failure.message);
    }
  }, [conversation.dir, conversation.sessionId, conversation.running, activeWorktree, loadThread]);

  const handleCheckpoint = useCallback(async () => {
    if (conversation.running || checkpointBusy) return;
    setCheckpointBusy(true);
    try {
      const created = await harnessCheckpointCreate({
        threadId: conversation.threadId,
        projectDir: conversation.dir,
        worktree: activeWorktree,
        sessionId: conversation.sessionId,
        label: defaultCheckpointLabel(),
      });
      useAgentWindowStore
        .getState()
        .showSyncNote(
          `Checkpoint saved: ${created.label} (${created.changed_files} file${
            created.changed_files === 1 ? '' : 's'
          } changed).`,
        );
      window.dispatchEvent(new Event('haru:checkpoints-changed'));
    } catch (e) {
      useAgentWindowStore.getState().showSyncNote(e instanceof Error ? e.message : String(e));
    } finally {
      setCheckpointBusy(false);
    }
  }, [
    activeWorktree,
    checkpointBusy,
    conversation.dir,
    conversation.running,
    conversation.sessionId,
    conversation.threadId,
  ]);

  const restoreCheckpoint = useCallback(
    async (checkpoint: ThreadCheckpoint) => {
      if (conversation.running) return;
      const ok = window.confirm(
        `Restore this checkpoint?\n\n${checkpoint.label}\n\nA safety checkpoint is saved first, so this is undoable.`,
      );
      if (!ok) return;
      try {
        await harnessCheckpointRestore(checkpoint.id);
        useAgentWindowStore.getState().showSyncNote('Checkpoint restored.');
        window.dispatchEvent(new Event('haru:checkpoints-changed'));
        await loadThread();
      } catch (e) {
        useAgentWindowStore
          .getState()
          .showSyncNote(`Could not restore checkpoint: ${e instanceof Error ? e.message : String(e)}`);
      }
    },
    [conversation.running, loadThread],
  );

  // A worker's parent is a run ID, not necessarily the conversation thread ID.
  const [inspectedId, setInspectedId] = useState<string | null>(null);
  const runs = useAgentRunStore((s) => s.runs);
  const dags = useAgentRunStore((s) => s.dags);

  const scopedRuns = useMemo(() => {
    const parents = new Set([conversation.threadId, conversation.sessionId, ...conversation.sessionIds]);
    return runs.filter((run) => run.parentSessionId && parents.has(run.parentSessionId));
  }, [runs, conversation.threadId, conversation.sessionId, conversation.sessionIds]);
  const inspected = scopedRuns.find((run) => run.id === inspectedId);
  const matchedRun = inspected ?? scopedRuns.find((run) => run.parentSessionId === conversation.sessionId)
    ?? scopedRuns[0] ?? null;

  const matchedDag = useMemo(() => {
    const byDir = dags.filter((d) => d.dir === conversation.dir).sort((a, b) => b.startedAt - a.startedAt);
    return byDir[0] ?? null;
  }, [dags, conversation.dir]);

  const showDock = dockOpen && (Boolean(matchedRun) || Boolean(matchedDag));



  return {
    surfaceSwitch,
    surfaceActive,
    dockOpen,
    setDockOpen,
    pending,
    executionMode,
    reconcile,
    provenTerminal,
    runVisible,
    canSteer,
    projects,
    selectedModel,
    projectName,
    cacheKey,
    storedSections,
    setSections,
    sections,
    fallbackMsgs,
    setFallbackMsgs,
    liveText,
    setLiveText,
    liveReasoning,
    setLiveReasoning,
    answeredQuestionKey,
    setAnsweredQuestionKey,
    remoteCredential,
    setRemoteCredential,
    dismissedRemote,
    setDismissedRemote,
    liveTools,
    setLiveTools,
    liveRunStatuses,
    setLiveRunStatuses,
    heldReply,
    setHeldReply,
    lastRunOutcomeRef,
    pendingReasoning,
    setPendingReasoning,
    steerEchoes,
    setSteerEchoes,
    localEchoes,
    setLocalEchoes,
    starting,
    wasStreamingRef,
    panelOpen,
    panelTabs,
    panelActive,
    panelRecentClosed,
    openWorkspacePanel,
    closeWorkspacePanel,
    openWorkspaceTab,
    closeWorkspaceTab,
    setWorkspaceTab,
    reviewRequest,
    setReviewRequest,
    graphTarget,
    setGraphTarget,
    flowTarget,
    setFlowTarget,
    openReview,
    findInGraph,
    runError,
    setRunError,
    runErrorAt,
    setRunErrorAt,
    errorCopied,
    setErrorCopied,
    selectionMenu,
    setSelectionMenu,
    quoteRequest,
    setQuoteRequest,
    seedRequest,
    seedComposer,
    planPendingId,
    setPlanPendingId,
    planHandled,
    setPlanHandled,
    planEditorOpen,
    setPlanEditorOpen,
    planPreview,
    setPlanPreview,
    planRevision,
    setPlanRevision,
    planActionRef,
    activePlanGoalRef,
    atBottom,
    setAtBottom,
    stickRef,
    moreOpen,
    setMoreOpen,
    stalled,
    setStalled,
    recovery,
    setRecovery,
    contextSnapshot,
    setContextSnapshot,
    lastActivityRef,
    currentToolRef,
    checkpointBusy,
    setCheckpointBusy,
    loadError,
    setLoadError,
    historyLoading,
    setHistoryLoading,
    animateRows,
    setAnimateRows,
    firstPaintMarkRef,
    markers,
    setMarkers,
    threadCheckpoints,
    setThreadCheckpoints,
    fileStats,
    setFileStats,
    bodyRef,
    liveTextRef,
    liveReasoningRef,
    liveFrameRef,
    sessionKey,
    activeWorktree,
    activeBranch,
    activeRemoteServerId,
    sessionIdSet,
    sessionIdSetRef,
    previousSessionIdsRef,
    threadScope,
    threadScopeRef,
    requests,
    fullRead,
    mounted,
    loadThread,
    retryThread,
    loadThreadRef,
    threadIdRef,
    holdLiveReply,
    lastSection,
    sectionError,
    failure,
    planCandidate,
    pendingPlan,
    pendingSection,
    rawPlanGoal,
    activePlanGoal,
    approvePlan,
    rejectPlan,
    hint,
    configFailure,
    captureSelection,
    quoteSelection,
    handleScroll,
    openComponent,
    jumpToLatest,
    flat,
    runStatusRows,
    messages,
    lastRunRow,
    replyAfterLastUser,
    terminalNoReply,
    activeQuestion,
    dockedQuestion,
    remoteKey,
    activeRemote,
    unmatchedTools,
    userMessages,
    currentTool,
    jumpToMessage,
    lastUserMessage,
    visionFailure,
    canResendVision,
    latestUsage,
    currentContextSnapshot,
    threadChangedFiles,
    minimapMessages,
    timeline,
    timelineBlocks,
    lastBlock,
    rowInitial,
    trailingWork,
    liveStoredWork,
    displayBlocks,
    activityRuns,
    orderedActivityRuns,
    handleSubmit,
    submitFromComposer,
    handleSendReview,
    handleAnswer,
    handleSendGraphNote,
    handleSteer,
    queuedForThread,
    cancelQueued,
    handleOpenInIde,
    openReadInIde,
    commands,
    handleRevert,
    handleCheckpoint,
    restoreCheckpoint,
    runs,
    dags,
    matchedRun,
    matchedDag: inspected ? null : matchedDag,
    inspectWorker: (id: string) => {
      setInspectedId(id);
      setDockOpen(true);
    },
    showDock,
  };
}
