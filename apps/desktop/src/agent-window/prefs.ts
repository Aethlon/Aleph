import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import type { ReviewComment } from './review/types';
import type { RightPanelKind } from './right/types';

/** Upper bound for pinned models; the list never grows past this. */
export const MAX_FAVOURITE_MODELS = 20;

const RIGHT_PANEL_KINDS: readonly RightPanelKind[] = [
  'review',
  'browser',
  'terminal',
  'files',
  'graph',
  'git',
  'supervisor',
  'sftp',
  'canvas',
];

/** The strip stops adding tabs at six; the persisted copy holds no more. */
export const MAX_WORKSPACE_TABS = 6;
/** How many closed tabs can be reopened, matching the runtime store. */
export const MAX_RECENT_CLOSED_TABS = 4;

function isRightPanelKind(value: unknown): value is RightPanelKind {
  return typeof value === 'string' && (RIGHT_PANEL_KINDS as readonly string[]).includes(value);
}

/**
 * Read-side validation for the persisted workspace tabs: known surfaces only,
 * de-duplicated, bounded. A corrupted or hand-edited blob degrades to a
 * shorter strip instead of failing to render the panel.
 */
export function normalizeWorkspaceTabs(value: unknown, limit = MAX_WORKSPACE_TABS): RightPanelKind[] {
  if (!Array.isArray(value)) return [];
  const seen = new Set<RightPanelKind>();
  const out: RightPanelKind[] = [];
  for (const entry of value) {
    if (!isRightPanelKind(entry) || seen.has(entry)) continue;
    seen.add(entry);
    out.push(entry);
    if (out.length >= limit) break;
  }
  return out;
}

/** The active tab is always one of the open tabs; otherwise the last one. */
export function normalizeWorkspaceActive(value: unknown, tabs: RightPanelKind[]): RightPanelKind {
  if (isRightPanelKind(value) && tabs.includes(value)) return value;
  return tabs[tabs.length - 1] ?? 'review';
}

/**
 * Read-side validation for the persisted favourites: strings only, trimmed,
 * de-duplicated, bounded. A hand-edited or corrupted storage blob degrades to
 * a shorter list instead of breaking the picker.
 */
export function normalizeFavouriteModels(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  for (const entry of value) {
    if (typeof entry !== 'string') continue;
    const key = entry.trim();
    if (!key || key.length > 200 || seen.has(key)) continue;
    seen.add(key);
    out.push(key);
    if (out.length >= MAX_FAVOURITE_MODELS) break;
  }
  return out;
}

/**
 * Agent-window-only persisted prefs. Deliberately a SEPARATE storage key
 * (`haru-agent-storage`) from the main window's `haru-storage` so this
 * window never writes UI-slice fields the IDE bootstrap reads.
 */
interface AgentPrefs {
  lastProjectPath: string | null;
  lastThreadId: string | null;
  railCollapsed: boolean;
  /** Review pane width in px; persisted so the split survives reloads. */
  reviewWidth: number;
  /**
   * The workspace panel is thread-independent: its open state, tab strip,
   * active tab and recently closed tabs survive a thread switch, a panel close
   * and a restart. Content state is cached separately (see `right/panelMemory`)
   * because it is scoped to a checkout, not to the window.
   */
  workspacePanelOpen: boolean;
  workspacePanelTabs: RightPanelKind[];
  workspacePanelActive: RightPanelKind;
  workspacePanelRecentClosed: RightPanelKind[];
  lastModelEcho: string | null;
  /** Default on: a new task gets its own checkout so parallel threads cannot
   *  overwrite each other. When git cannot create one the session stops and
   *  asks; it never silently runs in the project checkout. */
  worktreeEnabled: boolean;
  /** Agent execution mode: read-only planning (`plan`) or direct execution (`work`). */
  executionMode: 'plan' | 'work';
  /** Skip the plan gate once per run: a newly pending plan is approved
   *  automatically. Destructive/security-sensitive plans still ask. */
  autoApprovePlans: boolean;
  /** How Mel works: decide per task, stay solo, or dispatch specialists. */
  melStrategy: 'auto' | 'solo' | 'team';
  /** Maximum parallel specialist workers Mel may use. */
  melMaxWorkers: number;
  /** How a follow-up sent while a run is live is delivered (Settings → General). */
  followUpDelivery: 'steer' | 'queue';
  /** Unsent composer text, keyed by `home:<project>` or thread id. */
  drafts: Record<string, string>;
  /** Inline review notes, keyed by thread id. */
  reviewComments: Record<string, ReviewComment[]>;
  /** Last agent-window position/size in logical pixels. */
  windowBounds: { x: number; y: number; width: number; height: number } | null;
  /** Split conversation layout: active flag, right-pane thread and ratio.
   *  Restored with the window; a missing right-pane session falls back to the
   *  single conversation view. */
  splitActive: boolean;
  splitRatio: number;
  splitSecondaryConversationId: string | null;
  /** Pinned models for the model picker, as `provider:model-id`. Bounded. */
  favouriteModels: string[];

  setLastProjectPath: (path: string | null) => void;
  setLastThreadId: (id: string | null) => void;
  setRailCollapsed: (collapsed: boolean) => void;
  setReviewWidth: (width: number) => void;
  setWorkspacePanel: (panel: {
    open: boolean;
    tabs: RightPanelKind[];
    active: RightPanelKind;
    recentClosed: RightPanelKind[];
  }) => void;
  setLastModelEcho: (modelId: string | null) => void;
  setWorktreeEnabled: (enabled: boolean) => void;
  setExecutionMode: (mode: 'plan' | 'work') => void;
  setAutoApprovePlans: (enabled: boolean) => void;
  setMelStrategy: (strategy: 'auto' | 'solo' | 'team') => void;
  setMelMaxWorkers: (count: number) => void;
  setFollowUpDelivery: (mode: 'steer' | 'queue') => void;
  setDraft: (key: string, text: string) => void;
  addReviewComment: (threadId: string, comment: ReviewComment) => void;
  removeReviewComment: (threadId: string, id: string) => void;
  clearReviewComments: (threadId: string) => void;
  markReviewCommentPublished: (threadId: string, id: string, url: string | null) => void;
  setWindowBounds: (bounds: { x: number; y: number; width: number; height: number }) => void;
  setSplitView: (split: {
    active: boolean;
    ratio: number;
    secondaryConversationId: string | null;
  }) => void;
  /** Pin or unpin one model. Adding past the bound drops the oldest pin. */
  toggleFavouriteModel: (key: string) => void;
}

export const useAgentPrefs = create<AgentPrefs>()(
  persist(
    (set) => ({
      lastProjectPath: null,
      lastThreadId: null,
      railCollapsed: false,
      reviewWidth: 720,
      workspacePanelOpen: false,
      workspacePanelTabs: [],
      workspacePanelActive: 'review',
      workspacePanelRecentClosed: [],
      lastModelEcho: null,
      worktreeEnabled: true,
      executionMode: 'work',
      autoApprovePlans: false,
      melStrategy: 'auto',
      melMaxWorkers: 2,
      followUpDelivery: 'steer',
      drafts: {},
      reviewComments: {},
      windowBounds: null,
      splitActive: false,
      splitRatio: 0.5,
      splitSecondaryConversationId: null,
      favouriteModels: [],

      setLastProjectPath: (path) => set({ lastProjectPath: path }),
      setLastThreadId: (id) => set({ lastThreadId: id }),
      setRailCollapsed: (collapsed) => set({ railCollapsed: collapsed }),
      setReviewWidth: (width) => set({ reviewWidth: width }),
      setWorkspacePanel: (panel) =>
        set(() => {
          const tabs = normalizeWorkspaceTabs(panel.tabs);
          return {
            // An open panel with no tabs would render an empty frame; close it
            // instead and let the next action reopen with a surface.
            workspacePanelOpen: panel.open && tabs.length > 0,
            workspacePanelTabs: tabs,
            workspacePanelActive: normalizeWorkspaceActive(panel.active, tabs),
            workspacePanelRecentClosed: normalizeWorkspaceTabs(
              panel.recentClosed,
              MAX_RECENT_CLOSED_TABS,
            ),
          };
        }),
      setLastModelEcho: (modelId) => set({ lastModelEcho: modelId }),
      setWorktreeEnabled: (enabled) => set({ worktreeEnabled: enabled }),
      setExecutionMode: (mode) => set({ executionMode: mode }),
      setAutoApprovePlans: (autoApprovePlans) => set({ autoApprovePlans }),
      setMelStrategy: (melStrategy) => set({ melStrategy }),
      setMelMaxWorkers: (melMaxWorkers) =>
        set({ melMaxWorkers: Math.max(1, Math.min(4, Math.round(melMaxWorkers))) }),
      setFollowUpDelivery: (followUpDelivery) => set({ followUpDelivery }),
      setWindowBounds: (bounds) => set({ windowBounds: bounds }),
      setSplitView: (split) =>
        set({
          splitActive: split.active,
          splitRatio: split.ratio,
          splitSecondaryConversationId: split.secondaryConversationId,
        }),
      toggleFavouriteModel: (key) =>
        set((s) => {
          const current = normalizeFavouriteModels(s.favouriteModels);
          const normalized = key.trim();
          if (!normalized) return {};
          if (current.includes(normalized)) {
            return { favouriteModels: current.filter((entry) => entry !== normalized) };
          }
          // Bounded: newest pin wins, the oldest falls off.
          return {
            favouriteModels: [...current, normalized].slice(-MAX_FAVOURITE_MODELS),
          };
        }),
      setDraft: (key, text) =>
        set((s) => {
          const drafts = { ...s.drafts };
          if (text) drafts[key] = text;
          else delete drafts[key];
          return { drafts };
        }),
      addReviewComment: (threadId, comment) =>
        set((s) => {
          const reviewComments = s.reviewComments ?? {};
          return {
            reviewComments: {
              ...reviewComments,
              [threadId]: [...(reviewComments[threadId] ?? []), comment],
            },
          };
        }),
      removeReviewComment: (threadId, id) =>
        set((s) => {
          const reviewComments = s.reviewComments ?? {};
          return {
            reviewComments: {
              ...reviewComments,
              [threadId]: (reviewComments[threadId] ?? []).filter((c) => c.id !== id),
            },
          };
        }),
      clearReviewComments: (threadId) =>
        set((s) => {
          const reviewComments = { ...(s.reviewComments ?? {}) };
          delete reviewComments[threadId];
          return { reviewComments };
        }),
      markReviewCommentPublished: (threadId, id, url) =>
        set((s) => {
          const reviewComments = s.reviewComments ?? {};
          return {
            reviewComments: {
              ...reviewComments,
              [threadId]: (reviewComments[threadId] ?? []).map((c) =>
                c.id === id
                  ? {
                      ...c,
                      publishedAt: Date.now(),
                      publishedUrl: url ?? undefined,
                    }
                  : c,
              ),
            },
          };
        }),
    }),
    {
      name: 'haru-agent-storage',
      version: 5,
      migrate: (persistedState, version) => {
        const state = persistedState as unknown as AgentPrefs;
        // v1/v2 could persist a force-collapsed strip from an accidental click
        // at a narrow breakpoint; reset it once so the project rail is visible.
        if (version < 3) return { ...state, railCollapsed: false };
        // v5: the sidebar toggle moved into the top bar; a hidden rail from
        // an older session must not survive the update.
        if (version < 5) return { ...state, railCollapsed: false };
        // v4 added the workspace panel mirror. Older blobs simply have no
        // panel state, which the merge below normalizes to a closed panel.
        return state;
      },
      partialize: (s) => ({
        lastProjectPath: s.lastProjectPath,
        lastThreadId: s.lastThreadId,
        railCollapsed: s.railCollapsed,
        reviewWidth: s.reviewWidth,
        workspacePanelOpen: s.workspacePanelOpen,
        workspacePanelTabs: s.workspacePanelTabs,
        workspacePanelActive: s.workspacePanelActive,
        workspacePanelRecentClosed: s.workspacePanelRecentClosed,
        lastModelEcho: s.lastModelEcho,
        worktreeEnabled: s.worktreeEnabled,
        melStrategy: s.melStrategy,
        melMaxWorkers: s.melMaxWorkers,
        followUpDelivery: s.followUpDelivery,
        autoApprovePlans: s.autoApprovePlans,
        drafts: s.drafts,
        reviewComments: s.reviewComments,
        windowBounds: s.windowBounds,
        splitActive: s.splitActive,
        splitRatio: s.splitRatio,
        splitSecondaryConversationId: s.splitSecondaryConversationId,
        favouriteModels: normalizeFavouriteModels(s.favouriteModels),
      }),
      // Validate the one free-form persisted list on rehydrate; everything
      // else keeps zustand's default shallow merge.
      merge: (persisted, current) => {
        const next = { ...current, ...(persisted as Partial<AgentPrefs>) };
        const tabs = normalizeWorkspaceTabs(next.workspacePanelTabs);
        return {
          ...next,
          favouriteModels: normalizeFavouriteModels(next.favouriteModels),
          workspacePanelTabs: tabs,
          workspacePanelActive: normalizeWorkspaceActive(next.workspacePanelActive, tabs),
          workspacePanelRecentClosed: normalizeWorkspaceTabs(
            next.workspacePanelRecentClosed,
            MAX_RECENT_CLOSED_TABS,
          ),
          // Restoring "open" without tabs would leave an empty frame.
          workspacePanelOpen: Boolean(next.workspacePanelOpen) && tabs.length > 0,
        };
      },
    },
  ),
);

// The setting can be changed from the IDE's Settings window while the agent
// window is already open. Both windows share the app's origin storage, so
// rehydrate when the other window writes instead of running on a stale value.
if (typeof window !== 'undefined') {
  window.addEventListener('storage', (event) => {
    if (event.key === 'haru-agent-storage') void useAgentPrefs.persist.rehydrate();
  });
}
