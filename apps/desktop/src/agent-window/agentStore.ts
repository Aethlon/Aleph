import { create } from 'zustand';
import type { HarnessSession } from '../lib/api/harness';
import type { RightPanelKind } from './right/types';
import { MAX_WORKSPACE_TABS, normalizeWorkspaceActive, useAgentPrefs } from './prefs';
import { clearThreadCacheForThread } from './canvas/threadCache';
import { clearThreadSelection, publishThreadSelection } from './threadSelectionBridge';

/**
 * Append a workspace tab, honouring the six-tab strip cap.
 *
 * The strip UI hides its "+" at six, but the Ctrl+Alt chords bypass it, and
 * prefs clamps on write. If the store kept seven and prefs kept six, a thread
 * switch would silently drop a tab - so the cap is applied where the strip is
 * built, dropping the oldest tab (never the one being opened, which is always
 * the newest and the active one).
 */
function withWorkspaceTab(tabs: RightPanelKind[], tab: RightPanelKind): RightPanelKind[] {
  if (tabs.includes(tab)) return tabs;
  const next = [...tabs, tab];
  return next.length > MAX_WORKSPACE_TABS ? next.slice(next.length - MAX_WORKSPACE_TABS) : next;
}

/**
 * Agent-window runtime state (NOT persisted - prefs live in prefs.ts).
 * Owns the view switch, conversation selection, back/forward history and
 * the cross-project session cache.
 */

// 'orchestrator' (Mel) is intentionally not a view: the personal-assistant
// surface was removed from the window. Keep the component for reference/tests,
// but there is no navigation target that can open it.
export type AgentView =
  | 'dashboard'
  | 'home'
  | 'history'
  | 'inbox'
  | 'tasks'
  | 'rooms'
  | 'bots'
  | 'crew'
  | 'cloud'
  | 'vanta'
  | 'scm'
  | 'prototype'
  | 'conversation';

export interface AgentNavEntry {
  view: AgentView;
  conversationId?: string | null;
}

/**
 * Named selectors for "can I step back / forward".
 *
 * These existed only as store methods, and the one caller that needed them for
 * rendering re-derived the same two comparisons inline from `navIndex` and
 * `navStack.length`. Two copies of the same rule is one copy too many: the store
 * method is now defined in terms of these, so there is a single answer.
 */
export const selectCanGoBack = (s: { navIndex: number }): boolean => s.navIndex > 0;
export const selectCanGoForward = (s: { navIndex: number; navStack: unknown[] }): boolean =>
  s.navIndex < s.navStack.length - 1;

/** Which side of the split owns focus. The left pane is always the canonical
 *  `openConversationId`; the right pane is the secondary thread. */
export type SplitPane = 'primary' | 'secondary';

export interface SplitViewState {
  active: boolean;
  /** Primary (left) share of the width, 0.3-0.7. */
  ratio: number;
  /** Right-pane thread. Null while the right pane shows its picker. */
  secondaryConversationId: string | null;
  focusedPane: SplitPane;
}

export const SPLIT_RATIO_MIN = 0.3;
export const SPLIT_RATIO_MAX = 0.7;
export const SPLIT_RATIO_DEFAULT = 0.5;

/** Keep a dragged or restored ratio inside the 30/70 contract. */
export function clampSplitRatio(ratio: number): number {
  if (!Number.isFinite(ratio)) return SPLIT_RATIO_DEFAULT;
  return Math.min(SPLIT_RATIO_MAX, Math.max(SPLIT_RATIO_MIN, ratio));
}

/**
 * Restore the persisted split layout. A stored right-pane thread that is no
 * longer in the session list falls back to the single view instead of leaving
 * half the canvas empty. `conversationIds` is omitted at store creation (the
 * list is not loaded yet); Canvas reconciles once the list arrives.
 */
export function restoreSplitView(
  saved:
    | { active?: boolean; ratio?: number; secondaryConversationId?: string | null }
    | null
    | undefined,
  conversationIds?: Iterable<string>,
): SplitViewState {
  const ratio = clampSplitRatio(saved?.ratio ?? SPLIT_RATIO_DEFAULT);
  const secondary = saved?.secondaryConversationId ?? null;
  if (!saved?.active) {
    return { active: false, ratio, secondaryConversationId: null, focusedPane: 'primary' };
  }
  if (!secondary) {
    return { active: true, ratio, secondaryConversationId: null, focusedPane: 'primary' };
  }
  if (conversationIds && !new Set(conversationIds).has(secondary)) {
    return { active: false, ratio, secondaryConversationId: null, focusedPane: 'primary' };
  }
  return { active: true, ratio, secondaryConversationId: secondary, focusedPane: 'primary' };
}

/** Mirror the runtime split into the agent-window prefs (the persisted copy). */
function persistSplit(split: SplitViewState): void {
  useAgentPrefs.getState().setSplitView({
    active: split.active,
    ratio: split.ratio,
    secondaryConversationId: split.secondaryConversationId,
  });
}

/** The persisted half of the workspace panel: chrome only, never tab content. */
type WorkspacePanelSnapshot = Pick<
  AgentWindowState,
  'workspacePanelOpen' | 'workspacePanelTabs' | 'workspacePanelActive' | 'workspacePanelRecentClosed'
>;

/** Mirror the runtime panel into the agent-window prefs (the persisted copy). */
function persistWorkspacePanel(panel: WorkspacePanelSnapshot): void {
  useAgentPrefs.getState().setWorkspacePanel({
    open: panel.workspacePanelOpen,
    tabs: panel.workspacePanelTabs,
    active: panel.workspacePanelActive,
    recentClosed: panel.workspacePanelRecentClosed,
  });
}

/** Optimistic local echo shown until the session appears in list refreshes. */
export interface PendingConversation {
  sessionId: string;
  threadId?: string;
  dir: string;
  /** Isolated checkout this thread runs in, when one was created. */
  worktree?: string;
  worktreeBranch?: string;
  /** Saved SSH profile used for remote tools; the agent still runs locally. */
  remoteServerId?: string;
  /** Run mode: general chat, plan, or work. */
  mode?: string;
  prompt: string;
  ts: number;
}

interface AgentWindowState {
  view: AgentView;
  selectedProjectId: string | null;
  openConversationId: string | null;
  /** Room the Rooms workspace should open when navigated from the rail. */
  openRoomId: string | null;
  /** Crew member shown in the crew chat view (before its first thread). */
  crewBotId: string | null;
  /** Side-by-side conversation layout. The left pane is `openConversationId`. */
  split: SplitViewState;

  navStack: AgentNavEntry[];
  navIndex: number;

  sessions: HarnessSession[];
  sessionsLoading: boolean;
  pending: PendingConversation[];
  /**
   * Threads closed from the rail. Closing is a view action: the persisted
   * session, runs, transcript and worktree stay untouched. History (Ctrl K)
   * still lists them and reopening removes the id here.
   */
  closedThreadIds: string[];

  dockOpen: boolean;
  settingsOpen: boolean;
  /** The right workspace panel is thread-independent: switching chats keeps
   *  the same tabs, active tab and open state. */
  workspacePanelOpen: boolean;
  workspacePanelTabs: RightPanelKind[];
  workspacePanelActive: RightPanelKind;
  workspacePanelRecentClosed: RightPanelKind[];
  workspacePanelWidth: number;
  /** One-shot request for the in-app browser to navigate somewhere. */
  browserRequest: { url: string; nonce: number; shared?: boolean } | null;
  /** Command-palette style history window over the rail. */
  historyOpen: boolean;
  /** Home surface is showing the new-session composer instead of the dashboard. */
  composeOpen: boolean;
  /** Bumped to steal focus into the active composer (Ctrl+N / xw event). */
  composerFocusTick: number;
  composerSeed: { threadId: string | null; text: string; nonce: number } | null;
  seedComposer: (text: string) => void;
  clearComposerSeed: (nonce: number) => void;
  syncNote: string | null;
  syncNoteTs: number;

  navigate: (entry: AgentNavEntry) => void;
  goBack: () => void;
  goForward: () => void;
  /** Jump straight to an entry in the nav stack, for the history dropdown. */
  goToIndex: (index: number) => void;
  canGoBack: () => boolean;
  canGoForward: () => boolean;
  setView: (view: AgentView) => void;
  openConversation: (sessionId: string, dirHint?: string | null) => void;
  closeConversation: () => void;
  /** Hide a thread from the rail without deleting it or stopping its run. */
  closeThread: (threadId: string) => void;

  /** Activate split view. `threadId` opens that thread on the right; omitted
   *  keeps the current right pane, null resets it to the picker. */
  openSplit: (threadId?: string | null) => void;
  closeSplit: () => void;
  toggleSplit: () => void;
  setSplitConversation: (threadId: string | null) => void;
  setSplitRatio: (ratio: number) => void;
  focusSplitPane: (pane: SplitPane) => void;
  /** Rail entry point: open the thread on the right (or the left when the
   *  conversation view is not showing yet) and activate split view. */
  openThreadInSplit: (sessionId: string, dirHint?: string | null) => void;

  setSelectedProjectId: (id: string | null) => void;
  setOpenRoomId: (id: string | null) => void;
  setCrewBotId: (id: string | null) => void;
  setSessions: (sessions: HarnessSession[]) => void;
  setSessionsLoading: (loading: boolean) => void;
  addPending: (entry: PendingConversation) => void;
  dropPending: (sessionId: string) => void;
  pendingForDir: (dir: string) => PendingConversation[];

  setDockOpen: (open: boolean) => void;
  setSettingsOpen: (open: boolean) => void;
  setHistoryOpen: (open: boolean) => void;
  setComposeOpen: (open: boolean) => void;
  openWorkspacePanel: (tab?: RightPanelKind) => void;
  closeWorkspacePanel: () => void;
  toggleWorkspacePanel: (tab?: RightPanelKind) => void;
  openWorkspaceTab: (tab: RightPanelKind) => void;
  closeWorkspaceTab: (tab: RightPanelKind) => void;
  setWorkspaceTab: (tab: RightPanelKind) => void;
  setWorkspacePanelWidth: (width: number) => void;
  openBrowserUrl: (url: string, shared?: boolean) => void;
  focusComposer: () => void;
  showSyncNote: (note: string) => void;
}

const DASHBOARD: AgentNavEntry = { view: 'dashboard', conversationId: null };
const HOME: AgentNavEntry = { view: 'home', conversationId: null };
const isRootView = (view: AgentView): boolean => view === 'dashboard' || view === 'home';

/**
 * Longest per-row text kept in the in-memory session list and its localStorage
 * mirror.
 *
 * `HarnessSession` carries the whole first prompt plus the last/continuity
 * summaries. The rail renders a title from the first line, so a pasted 200 KB
 * prompt would otherwise be retained for every one of the ~170 historical
 * sessions - and serialized to localStorage again on every rail refresh. The
 * full prompt stays in the durable session; only this display mirror is capped.
 */
export const SESSION_ROW_TEXT_CAP = 2_000;
/** Closed threads are remembered so they stay hidden; the list must not grow
 *  with every thread ever closed in a long-lived window. */
export const CLOSED_THREAD_CAP = 500;

function capText(value: string | null | undefined): string | null | undefined {
  return typeof value === 'string' && value.length > SESSION_ROW_TEXT_CAP
    ? value.slice(0, SESSION_ROW_TEXT_CAP)
    : value;
}

/** Shrink the long text fields of one list row, preserving every other field. */
export function compactSessionRow(row: HarnessSession): HarnessSession {
  const prompt = capText(row.prompt);
  const currentStage = capText(row.current_stage);
  const error = capText(row.error);
  const lastSummary = capText(row.last_summary);
  const continuity = capText(row.continuity_summary);
  if (
    prompt === row.prompt &&
    currentStage === row.current_stage &&
    error === row.error &&
    lastSummary === row.last_summary &&
    continuity === row.continuity_summary
  ) {
    return row;
  }
  return {
    ...row,
    prompt: prompt ?? '',
    current_stage: currentStage ?? '',
    error,
    last_summary: lastSummary,
    continuity_summary: continuity,
  };
}

/** Read the persisted panel chrome once, at store creation. Exported so the
 *  restore rule (a stored "open" needs tabs) is testable without a reload. */
export function restoreWorkspacePanel(): WorkspacePanelSnapshot {
  const prefs = useAgentPrefs.getState();
  const tabs = prefs.workspacePanelTabs ?? [];
  return {
    // A stored "open" without tabs would render an empty frame.
    workspacePanelOpen: Boolean(prefs.workspacePanelOpen) && tabs.length > 0,
    workspacePanelTabs: tabs,
    workspacePanelActive: normalizeWorkspaceActive(prefs.workspacePanelActive, tabs),
    workspacePanelRecentClosed: prefs.workspacePanelRecentClosed ?? [],
  };
}

function applyEntry(entry: AgentNavEntry): Pick<AgentWindowState, 'view' | 'openConversationId'> {
  if (entry.view === 'conversation') {
    return { view: 'conversation', openConversationId: entry.conversationId ?? null };
  }
  return {
    view: entry.view,
    openConversationId: null,
  };
}

export const useAgentWindowStore = create<AgentWindowState>((set, get) => ({
  view: 'dashboard',
  selectedProjectId: null,
  openConversationId: null,
  openRoomId: null,
  crewBotId: null,
  split: restoreSplitView({
    active: useAgentPrefs.getState().splitActive,
    ratio: useAgentPrefs.getState().splitRatio,
    secondaryConversationId: useAgentPrefs.getState().splitSecondaryConversationId,
  }),

  navStack: [DASHBOARD],
  navIndex: 0,

  sessions: [],
  sessionsLoading: true,
  pending: [],
  closedThreadIds: [],

  dockOpen: false,
  settingsOpen: false,
  ...restoreWorkspacePanel(),
  workspacePanelWidth: (() => {
    const saved = useAgentPrefs.getState().reviewWidth;
    return Number.isFinite(saved) && saved > 0 ? saved : 560;
  })(),
  browserRequest: null,
  historyOpen: false,
  composeOpen: false,
  composerFocusTick: 0,
  composerSeed: null,
  syncNote: null,
  syncNoteTs: 0,

  navigate: (entry) => {
    const before = get();
    const previousThreadId = before.openConversationId;
    set((s) => {
      const stack = s.navStack.slice(0, s.navIndex + 1);
      const top = stack[stack.length - 1];
      // Same-view re-push collapses instead of growing the history.
      if (
        top &&
        top.view === entry.view &&
        top.conversationId === entry.conversationId
      ) {
        return {
          ...applyEntry(entry),
          settingsOpen: false,
          navStack: stack,
          navIndex: stack.length - 1,
        };
      }
      stack.push(entry);
      if (stack.length > 64) stack.splice(0, stack.length - 64);
      return {
        ...applyEntry(entry),
        settingsOpen: false,
        navStack: stack,
        navIndex: stack.length - 1,
      };
    });
    // Dashboard and Home are the explicit "no selected thread" states. Other
    // views (history, tasks, Vanta, SCM) keep the selection so returning to
    // the thread is exact.
    if (isRootView(entry.view) && previousThreadId) {
      clearThreadSelection(before, previousThreadId);
    }
  },

  goBack: () => {
    const before = get();
    const { navIndex } = before;
    if (navIndex <= 0) return;
    const entry = before.navStack[navIndex - 1];
    set({ navIndex: navIndex - 1, ...applyEntry(entry) });
    if (isRootView(entry.view) && before.openConversationId) {
      clearThreadSelection(before, before.openConversationId);
    } else if (entry.view === 'conversation' && entry.conversationId) {
      publishThreadSelection(get(), entry.conversationId);
    }
  },

  goForward: () => {
    const before = get();
    const { navIndex, navStack } = before;
    if (navIndex >= navStack.length - 1) return;
    const entry = navStack[navIndex + 1];
    set({ navIndex: navIndex + 1, ...applyEntry(entry) });
    if (isRootView(entry.view) && before.openConversationId) {
      clearThreadSelection(before, before.openConversationId);
    } else if (entry.view === 'conversation' && entry.conversationId) {
      publishThreadSelection(get(), entry.conversationId);
    }
  },

  goToIndex: (index) => {
    const before = get();
    const { navStack } = before;
    if (index < 0 || index >= navStack.length || index === before.navIndex) return;
    const entry = navStack[index];
    set({ navIndex: index, ...applyEntry(entry) });
    if (isRootView(entry.view) && before.openConversationId) {
      clearThreadSelection(before, before.openConversationId);
    } else if (entry.view === 'conversation' && entry.conversationId) {
      publishThreadSelection(get(), entry.conversationId);
    }
  },

  canGoBack: () => selectCanGoBack(get()),
  canGoForward: () => selectCanGoForward(get()),

  setView: (view) => get().navigate({ view, conversationId: null }),

  openConversation: (sessionId, dirHint) => {
    // Remember the thread, not the session: a follow-up session belongs to the
    // same conversation, and restart should land on the conversation.
    useAgentPrefs.getState().setLastThreadId(sessionId);
    // Reopening from history is the inverse of closing from the rail.
    set((s) => {
      let split = s.split;
      if (split.active) {
        if (split.secondaryConversationId === sessionId) {
          // A thread already on the right is never shown twice: swap the old
          // left thread into the right pane, or drop the split when there is
          // nothing to swap with.
          split =
            s.openConversationId && s.openConversationId !== sessionId
              ? { ...split, secondaryConversationId: s.openConversationId, focusedPane: 'primary' }
              : { ...split, active: false, secondaryConversationId: null, focusedPane: 'primary' };
        } else {
          // A normal rail click always replaces the left pane.
          split = { ...split, focusedPane: 'primary' };
        }
      }
      return {
        closedThreadIds: s.closedThreadIds.filter((id) => id !== sessionId),
        split,
      };
    });
    persistSplit(get().split);
    publishThreadSelection(get(), sessionId, dirHint);
    get().navigate({ view: 'conversation', conversationId: sessionId });
  },

  closeConversation: () => get().navigate(DASHBOARD),

  closeThread: (threadId) => {
    const wasOpen = get().openConversationId === threadId;
    const wasInSplit = get().split.secondaryConversationId === threadId;
    set((s) => ({
      closedThreadIds: s.closedThreadIds.includes(threadId)
        ? s.closedThreadIds
        : [...s.closedThreadIds, threadId].slice(-CLOSED_THREAD_CAP),
    }));
    // Its cached projection is no longer one click away; holding a full
    // transcript for every thread ever closed is exactly the retention the
    // LRU budget exists to prevent.
    clearThreadCacheForThread(threadId);
    if (wasInSplit) get().closeSplit();
    // Closing the visible thread dismisses the view; a background run is not
    // stopped, and the row is still available in history.
    if (wasOpen) get().closeConversation();
  },

  openSplit: (threadId) => {
    set((s) => {
      const requested =
        threadId === undefined ? s.split.secondaryConversationId : threadId;
      const secondary = requested && requested !== s.openConversationId ? requested : null;
      return {
        split: {
          active: true,
          ratio: s.split.ratio,
          secondaryConversationId: secondary,
          // An explicit target (or null for the picker) puts focus on the right.
          focusedPane: threadId !== undefined ? 'secondary' : s.split.focusedPane,
        },
      };
    });
    persistSplit(get().split);
  },

  closeSplit: () => {
    set((s) => ({
      split: {
        active: false,
        ratio: s.split.ratio,
        secondaryConversationId: null,
        focusedPane: 'primary',
      },
    }));
    persistSplit(get().split);
  },

  toggleSplit: () => {
    if (get().split.active) get().closeSplit();
    else get().openSplit();
  },

  setSplitConversation: (threadId) => {
    set((s) => ({
      split: {
        ...s.split,
        active: threadId ? true : s.split.active,
        secondaryConversationId:
          threadId && threadId !== s.openConversationId ? threadId : null,
        focusedPane: threadId ? 'secondary' : 'primary',
      },
    }));
    persistSplit(get().split);
  },

  setSplitRatio: (ratio) => {
    set((s) => ({ split: { ...s.split, ratio: clampSplitRatio(ratio) } }));
    persistSplit(get().split);
  },

  focusSplitPane: (pane) => {
    if (get().split.focusedPane === pane) return;
    set((s) => ({ split: { ...s.split, focusedPane: pane } }));
  },

  openThreadInSplit: (sessionId, dirHint) => {
    const state = get();
    if (state.view !== 'conversation' || !state.openConversationId) {
      // No left pane to keep: the chosen thread opens on the left, then split
      // activates (keeping a restored right pane, or starting on the picker).
      state.openConversation(sessionId, dirHint);
      get().openSplit();
      return;
    }
    if (state.openConversationId === sessionId) {
      // It is already on the left; a split cannot show it twice.
      get().openSplit(null);
      return;
    }
    get().openSplit(sessionId);
  },

  seedComposer: (text) => {
    if (!text.trim()) return;
    const state = get();
    const threadId = state.view === 'conversation' ? state.openConversationId : null;
    if (!threadId && state.view !== 'home') state.navigate(HOME);
    set({
      composerSeed: { text, threadId, nonce: performance.now() },
      settingsOpen: false,
      ...(threadId ? {} : { composeOpen: true }),
    });
  },
  clearComposerSeed: (nonce) => {
    if (get().composerSeed?.nonce === nonce) set({ composerSeed: null });
  },

  setSelectedProjectId: (id) => set({ selectedProjectId: id }),
  setOpenRoomId: (id) => set({ openRoomId: id }),
  setCrewBotId: (id) => set({ crewBotId: id }),

  setSessions: (sessions) => set({ sessions: sessions.map(compactSessionRow) }),
  setSessionsLoading: (loading) => set({ sessionsLoading: loading }),

  addPending: (entry) =>
    set((s) => ({
      pending: [
        {
          ...entry,
          prompt:
            entry.prompt.length > SESSION_ROW_TEXT_CAP
              ? entry.prompt.slice(0, SESSION_ROW_TEXT_CAP)
              : entry.prompt,
        },
        ...s.pending.filter((p) => p.sessionId !== entry.sessionId),
      ],
    })),

  dropPending: (sessionId) =>
    set((s) => ({ pending: s.pending.filter((p) => p.sessionId !== sessionId) })),

  pendingForDir: (dir) => get().pending.filter((p) => p.dir === dir),

  setDockOpen: (open) => set({ dockOpen: open }),
  setSettingsOpen: (open) => set({ settingsOpen: open }),
  setHistoryOpen: (open) => set({ historyOpen: open }),
  setComposeOpen: (open) => set({ composeOpen: open }),

  openWorkspacePanel: (tab) => {
    set((s) => {
      // Reopening keeps the strip: no argument restores the tab that was active
      // before the panel closed instead of always landing on Review.
      const wanted = tab ?? s.workspacePanelActive;
      return {
        workspacePanelOpen: true,
        workspacePanelTabs: withWorkspaceTab(s.workspacePanelTabs, wanted),
        workspacePanelActive: wanted,
        dockOpen: false,
      };
    });
    persistWorkspacePanel(get());
  },

  closeWorkspacePanel: () => {
    // Closing hides the panel; the strip is kept so reopening restores it.
    set({ workspacePanelOpen: false });
    persistWorkspacePanel(get());
  },

  toggleWorkspacePanel: (tab) => {
    if (get().workspacePanelOpen) get().closeWorkspacePanel();
    else get().openWorkspacePanel(tab);
  },

  openWorkspaceTab: (tab) => {
    set((s) => ({
      workspacePanelOpen: true,
      workspacePanelTabs: withWorkspaceTab(s.workspacePanelTabs, tab),
      workspacePanelActive: tab,
      dockOpen: false,
    }));
    persistWorkspacePanel(get());
  },

  closeWorkspaceTab: (tab) => {
    const before = get();
    const tabs = before.workspacePanelTabs.filter((kind) => kind !== tab);
    const recentClosed = [
      tab,
      ...before.workspacePanelRecentClosed.filter((kind) => kind !== tab),
    ].slice(0, 4);
    if (tabs.length === 0) {
      // The last tab closed is a panel close: the strip empties so a later
      // open starts on Review instead of resurrecting the closed tab.
      set({
        workspacePanelOpen: false,
        workspacePanelTabs: [],
        workspacePanelActive: 'review',
        workspacePanelRecentClosed: recentClosed,
      });
    } else {
      set({
        workspacePanelTabs: tabs,
        workspacePanelActive:
          before.workspacePanelActive === tab ? tabs[tabs.length - 1] : before.workspacePanelActive,
        workspacePanelRecentClosed: recentClosed,
      });
    }
    persistWorkspacePanel(get());
  },

  setWorkspaceTab: (tab) => {
    set((s) => ({
      workspacePanelOpen: true,
      workspacePanelTabs: withWorkspaceTab(s.workspacePanelTabs, tab),
      workspacePanelActive: tab,
    }));
    persistWorkspacePanel(get());
  },

  setWorkspacePanelWidth: (width) => {
    const next = Math.max(320, Math.min(1400, Math.round(width)));
    set({ workspacePanelWidth: next });
    // The width is the one panel value the resizable group writes directly to
    // prefs; keep both copies in step when the store is the writer.
    const prefs = useAgentPrefs.getState();
    if (prefs.reviewWidth !== next) prefs.setReviewWidth(next);
  },

  openBrowserUrl: (url, shared) => {
    const trimmed = url.trim();
    if (!/^https?:\/\//i.test(trimmed) && !(shared && !trimmed)) return;
    set({ browserRequest: { url: trimmed, nonce: Date.now(), shared } });
    if (trimmed) get().openWorkspaceTab('browser');
  },

  focusComposer: () => set((s) => ({ composerFocusTick: s.composerFocusTick + 1 })),

  showSyncNote: (note) => set({ syncNote: note, syncNoteTs: Date.now() }),
}));
