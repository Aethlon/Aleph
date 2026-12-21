import { create } from 'zustand';
import { persist } from 'zustand/middleware';

/**
 * Shared IDE/ADE thread selection, keyed by the canonical project root.
 *
 * This store is the single cross-surface *intent*:
 * - `byProject[dir]` is the thread the user pinned for that project.
 * - Deleting the key (selectThread(dir, null)) means "new thread" and is
 *   authoritative: a surface must not resurrect the previous thread from a
 *   legacy cache after it was cleared.
 *
 * View state is separate: the ADE's `openConversationId` only says what that
 * window is showing, and `agentPrefs.lastThreadId` is a legacy cache that is
 * migrated into this store once (`legacyMigrated`), never followed again.
 */
interface ThreadSelectionState {
  /**
   * A string pins a thread; an explicit `null` is a tombstone meaning "new
   * thread". Keeping the key is what makes a clear authoritative across
   * surfaces and restarts, instead of looking like "never selected".
   */
  byProject: Record<string, string | null>;
  /** Projects whose legacy `lastThreadId` cache was already considered. */
  legacyMigrated: Record<string, true>;
  selectThread: (projectDir: string, threadId: string | null) => void;
  markLegacyMigrated: (projectDir: string) => void;
}

export const useThreadSelection = create<ThreadSelectionState>()(
  persist(
    (set) => ({
      byProject: {},
      legacyMigrated: {},
      selectThread: (projectDir, threadId) =>
        set((state) => {
          if (!projectDir) return state;
          const byProject = { ...state.byProject };
          // `null` is a tombstone, not a delete: a later legacy migration must
          // be able to tell "cleared" from "never set".
          byProject[projectDir] = threadId;
          return { byProject };
        }),
      markLegacyMigrated: (projectDir) =>
        set((state) =>
          !projectDir || state.legacyMigrated[projectDir]
            ? state
            : { legacyMigrated: { ...state.legacyMigrated, [projectDir]: true } },
        ),
    }),
    { name: 'haru-thread-selection' },
  ),
);

// zustand's persist middleware does not listen for another window's write.
// Rehydrate when this window sees the storage event; the selector then updates
// and both surfaces land on the same thread without polling.
if (typeof window !== 'undefined') {
  window.addEventListener('storage', (event) => {
    if (event.key !== 'haru-thread-selection') return;
    void useThreadSelection.persist.rehydrate();
  });
}

export function selectedThreadFor(projectDir: string | null | undefined): string | null {
  if (!projectDir) return null;
  const value = useThreadSelection.getState().byProject[projectDir];
  return typeof value === 'string' ? value : null;
}

/** True when the project has an authoritative intent, including a cleared one. */
export function hasThreadIntent(projectDir: string | null | undefined): boolean {
  if (!projectDir) return false;
  return Object.prototype.hasOwnProperty.call(
    useThreadSelection.getState().byProject,
    projectDir,
  );
}

/**
 * One-time migration of the legacy `lastThreadId` cache.
 *
 * The cache predates the shared intent store. It is adopted only when the
 * project has no intent at all (not even an explicit clear) and the thread is
 * still in that project's known list. After the decision the project is marked
 * migrated, so a later clear or restart can never bring the old thread back.
 * Returns true when it selected a thread.
 */
export function migrateLegacyThreadSelection(
  projectDir: string | null | undefined,
  legacyThreadId: string | null | undefined,
  knownThreadIds: readonly string[],
): boolean {
  if (!projectDir) return false;
  const state = useThreadSelection.getState();
  if (state.legacyMigrated[projectDir]) return false;
  // With no known threads there is nothing to validate against; wait for the
  // list instead of burning the migration on an empty read.
  if (knownThreadIds.length === 0) return false;
  if (hasThreadIntent(projectDir)) {
    state.markLegacyMigrated(projectDir);
    return false;
  }
  state.markLegacyMigrated(projectDir);
  if (!legacyThreadId || !knownThreadIds.includes(legacyThreadId)) return false;
  state.selectThread(projectDir, legacyThreadId);
  return true;
}
