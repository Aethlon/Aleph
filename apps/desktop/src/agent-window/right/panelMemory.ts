/**
 * Per-checkout memory for the workspace panel's tab content.
 *
 * The panel chrome (open, tabs, active tab) lives in the agent prefs, but the
 * content each tab holds is local to the component: which file Review last
 * opened, which Canvas mode and component were selected. `RightPanel` is
 * mounted inside the conversation view, and the canvas remounts that view when
 * the thread changes, so without this cache a thread switch (or a split-pane
 * remount) would drop the selection even though the tab stayed open.
 *
 * Scope is the checkout root, not the thread: two threads in the same project
 * would otherwise share a stale path. It is deliberately in-memory only - a
 * path from a worktree that no longer exists must not come back after a
 * restart - and bounded, because switching projects for hours should not grow
 * it without limit.
 */

export interface PanelMemory {
  /** File Review asked the Files tab to open. */
  fileTarget: string | null;
  /** Bumped per request so reopening the same path still re-reads it. */
  fileNonce: number;
  canvasMode: 'plan' | 'components';
  componentTarget: { id: string; nonce: number } | null;
}

const EMPTY: PanelMemory = {
  fileTarget: null,
  fileNonce: 0,
  canvasMode: 'components',
  componentTarget: null,
};

/** Enough for a long session's projects without keeping every one alive. */
export const PANEL_MEMORY_CAP = 8;

const memory = new Map<string, PanelMemory>();

export function readPanelMemory(root: string): PanelMemory {
  const found = memory.get(root);
  if (!found) return EMPTY;
  // Refresh recency: Map keeps insertion order, so re-insert to move to the end.
  memory.delete(root);
  memory.set(root, found);
  return found;
}

export function writePanelMemory(root: string, patch: Partial<PanelMemory>): void {
  const next = { ...readPanelMemory(root), ...patch };
  memory.delete(root);
  memory.set(root, next);
  while (memory.size > PANEL_MEMORY_CAP) {
    const oldest = memory.keys().next().value;
    if (oldest === undefined) break;
    memory.delete(oldest);
  }
}

/** Test and sign-out hook: forget every checkout. */
export function clearPanelMemory(): void {
  memory.clear();
}
