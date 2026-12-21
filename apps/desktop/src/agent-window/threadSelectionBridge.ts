import { useHaruStore } from '../store/haruStore';
import { selectedThreadFor, useThreadSelection } from '../lib/agent/thread/threadSelection';
import type { PendingConversation } from './agentStore';
import type { HarnessSession } from '../lib/api/harness';

/**
 * Bridge between the ADE's window-local `openConversationId` and the shared,
 * project-keyed canonical thread selection used by the IDE chat.
 *
 * Both surfaces live in one document now, so a storage event is not enough:
 * the host reads and writes the in-memory Zustand store directly before a
 * surface is revealed. This module is deliberately free of `agentStore` and
 * `useConversations` imports so the ADE store can call it without a cycle.
 */

export interface ConversationSelectionSource {
  sessions: HarnessSession[];
  pending: PendingConversation[];
}

function normalizedPath(value: string | null | undefined): string {
  return (value ?? '').trim().replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

/** The thread's actual checkout dir(s), from durable rows and optimistic sends. */
export function threadDirs(
  source: ConversationSelectionSource,
  threadId: string | null,
): string[] {
  if (!threadId) return [];
  const dirs = new Set<string>();
  for (const session of source.sessions) {
    if ((session.thread_id || session.session_id) === threadId && session.dir) {
      dirs.add(session.dir);
    }
  }
  for (const entry of source.pending) {
    if ((entry.threadId ?? entry.sessionId) === threadId && entry.dir) {
      dirs.add(entry.dir);
    }
  }
  return [...dirs];
}

/** The base/saved project a checkout belongs to, when it is known. */
function baseProjectFor(dir: string): string | null {
  const state = useHaruStore.getState();
  const key = normalizedPath(dir);
  const saved = state.projects.find((project) => normalizedPath(project.path) === key);
  if (saved?.path) return saved.path;
  const current = state.currentProject;
  if (!current) return null;
  if (normalizedPath(current.path) === key) return current.policyRoot ?? current.path;
  if (current.policyRoot && normalizedPath(current.policyRoot) === key) return current.policyRoot;
  return null;
}

/**
 * Publish under both the actual checkout and the base project. The IDE's chat
 * keys by `useStore.currentDir`; a worktree project and its base must resolve
 * to the same intent without writing another project's thread.
 */
export function selectionDirsForThread(
  source: ConversationSelectionSource,
  threadId: string | null,
  dirHint?: string | null,
): string[] {
  if (!threadId) return [];
  const dirs = new Set<string>();
  if (dirHint) dirs.add(dirHint);
  for (const dir of threadDirs(source, threadId)) dirs.add(dir);
  const out = new Set<string>();
  for (const dir of dirs) {
    out.add(dir);
    const base = baseProjectFor(dir);
    if (base) out.add(base);
  }
  return [...out];
}

export function publishThreadSelection(
  source: ConversationSelectionSource,
  threadId: string | null,
  dirHint?: string | null,
): void {
  if (!threadId) return;
  const store = useThreadSelection.getState();
  for (const dir of selectionDirsForThread(source, threadId, dirHint)) {
    store.selectThread(dir, threadId);
  }
}

export function clearThreadSelection(
  source: ConversationSelectionSource,
  threadId: string | null,
  dirHint?: string | null,
): void {
  const dirs = selectionDirsForThread(source, threadId, dirHint);
  if (dirs.length === 0 && dirHint) dirs.push(dirHint);
  const store = useThreadSelection.getState();
  for (const dir of dirs) store.selectThread(dir, null);
}

/** Clear a project's pinned thread when the user explicitly starts a new one. */
export function clearThreadSelectionForProject(dir: string | null | undefined): void {
  if (!dir) return;
  const store = useThreadSelection.getState();
  store.selectThread(dir, null);
  const base = baseProjectFor(dir);
  if (base) store.selectThread(base, null);
}

/**
 * Read the canonical selection for the current IDE project, accepting an exact
 * key or a normalized case/slash variant. Never consults `lastProjectPath`.
 */
export function selectedThreadForProject(
  dirs: Array<string | null | undefined>,
): { threadId: string; key: string } | null {
  const candidates = dirs.filter((dir): dir is string => Boolean(dir));
  for (const dir of candidates) {
    const threadId = selectedThreadFor(dir);
    if (threadId) return { threadId, key: dir };
  }
  const wanted = new Set(candidates.map(normalizedPath));
  for (const [key, threadId] of Object.entries(useThreadSelection.getState().byProject)) {
    if (threadId && wanted.has(normalizedPath(key))) return { threadId, key };
  }
  return null;
}

/** A durable or optimistic row for the thread, inside the expected project scope. */
export function findConversationThread(
  source: ConversationSelectionSource,
  threadId: string,
  dirs: Array<string | null | undefined>,
): { dir: string } | null {
  const wanted = new Set(dirs.filter((dir): dir is string => Boolean(dir)).map(normalizedPath));
  const matches = (dir: string) => wanted.size === 0 || wanted.has(normalizedPath(dir));
  for (const session of source.sessions) {
    if ((session.thread_id || session.session_id) === threadId && matches(session.dir)) {
      return { dir: session.dir };
    }
  }
  for (const entry of source.pending) {
    if ((entry.threadId ?? entry.sessionId) === threadId && matches(entry.dir)) {
      return { dir: entry.dir };
    }
  }
  return null;
}

/**
 * Before revealing the ADE, apply the canonical thread for the IDE's current
 * project if it still exists. A stale/unknown selection is discarded rather
 * than opening a thread from the previous project.
 *
 * The host supplies the live ADE source, a refresh call and the open action so
 * this module stays independent of the agent store / conversations module.
 */
export async function restoreAdeThreadFromCanonical(args: {
  currentProject: { path: string; policyRoot?: string } | null;
  getSource: () => ConversationSelectionSource;
  refresh: () => Promise<void>;
  openThread: (threadId: string, dir: string) => void;
}): Promise<string | null> {
  const { currentProject, getSource, refresh, openThread } = args;
  if (!currentProject?.path) return null;
  const dirs = [currentProject.path, currentProject.policyRoot].filter(
    (dir): dir is string => Boolean(dir),
  );
  const selection = selectedThreadForProject(dirs);
  if (!selection) return null;

  const lookupDirs = [...new Set([...dirs, selection.key])];
  let match = findConversationThread(getSource(), selection.threadId, lookupDirs);
  if (!match) {
    try {
      await refresh();
    } catch {
      /* keep the current ADE state if the refresh fails */
    }
    match = findConversationThread(getSource(), selection.threadId, lookupDirs);
  }
  if (!match) {
    // A stale/unknown id is discarded, not treated as the user's "new thread"
    // intent: delete the entry so a later restore does not see a tombstone.
    useThreadSelection.setState((state) => {
      const byProject = { ...state.byProject };
      delete byProject[selection.key];
      return { byProject };
    });
    return null;
  }
  openThread(selection.threadId, match.dir);
  return selection.threadId;
}
