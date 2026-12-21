import { StateCreator } from 'zustand';
import { invoke } from '../lib/transport';
import { HaruStore, TerminalSlice, CustomCommand, TerminalTab, SlidePaneState, GitStatus, GitRemote, ActiveExecutionPlan, FileNode, TerminalDiagnostic } from './types';
import { saveSessionMeta, deleteSession, loadPersistedSessions, terminalKill } from '../lib/api/sessions';
// Terminal-feature modules. Imported from the store rather than the reverse so
// the feature keeps one-way dependencies: the store slice writes through these
// pure models, and the UI reads the same models back.
import {
  MAX_TERMINAL_PANES,
  PRIMARY_PANE_ID,
  collectPanes,
  leaf as layoutLeaf,
  loadLayout,
  paneCount,
  rebalance as rebalanceLayout,
  evenOutGroup as evenOutGroupLayout,
  saveLayout,
  setSizesAtPath,
  splitPane as splitLayoutPane,
  closePane as closeLayoutPane,
  type SplitDirection,
  type TerminalNode,
} from '../features/terminal/splitLayout';
import {
  MAX_RESTORED_TERMINAL_TABS,
  PTY_KEY,
  SCROLLBACK_KEY,
  clearRestored,
  deserializeTerminalSession,
  markRestored,
  selectRestoredTerminalSessions,
  serializeTerminalSession,
  terminalPtyForTab,
  unregisterTerminalPty,
  type RestoredGeometry,
  type RestoredTerminalSession,
} from '../features/terminal/sessionPersistence';
import {
  deleteTerminalSession,
  loadTerminalSessions,
  saveTerminalSession,
  touchTerminalSessionCwd,
} from '../features/terminal/api';

// Per-session debounced directory update: coalesce rapid setCurrentDir calls
// Uses Map keyed by directory to prevent cross-session timer interference
const _debounceMap = new Map<string, ReturnType<typeof setTimeout>>();
let _lastProcessedDir = '';

function _debouncedDirUpdate(dir: string, get: () => HaruStore) {
  // Cancel any pending update for this directory
  const existing = _debounceMap.get(dir);
  if (existing) clearTimeout(existing);

  const timer = setTimeout(() => {
    _debounceMap.delete(dir);
    if (dir !== _lastProcessedDir) {
      _lastProcessedDir = dir;
      _performDirUpdate(dir, get);
    }
  }, 250);

  _debounceMap.set(dir, timer);
}

// -- Terminal tab creation idempotency ----------------------------------------
// In-flight `createTerminalTab` calls keyed by `cwd\0title\0shell`. The store
// body writes `terminalTabs` synchronously but the function is `async`, so
// without this a StrictMode double-invoked effect (or any two callers in one
// tick) appends two tabs for one logical terminal. Test-only reset below.
const _pendingTerminalTabs = new Map<string, Promise<void>>();

/**
 * Latest editor-open request. Only the newest click may move focus; an older
 * read that resolves late still adds its tab but cannot steal the active tab
 * from the file the user clicked afterwards.
 */
let _slideOpenRequest = 0;

/** Test-only escape hatch: clears the in-flight terminal-create reservations. */
export function _resetPendingTerminalTabs() {
  _pendingTerminalTabs.clear();
}

/**
 * Hard cap on simultaneously open terminal tabs. Every warm tab holds a live
 * PTY (and its child process tree) behind it, so the cap is a resource bound,
 * not a cosmetic one: it stays well under the backend's user-PTY quota once
 * split panes are counted.
 */
export const MAX_TERMINAL_TABS = 8;

/**
 * The tab list allowed into the persisted blob: at most the last active tab.
 * Boot must never resurrect a strip of tabs (and, on click, a fan-out of
 * shells) from storage - the database restore path applies the same cap.
 */
export function pruneTerminalTabsForPersist(
  tabs: readonly TerminalTab[] | null | undefined,
  activeTerminalTabId: string | null | undefined,
): TerminalTab[] {
  if (!tabs || tabs.length === 0) return [];
  const active = tabs.find((t) => t.id === activeTerminalTabId);
  if (active) return [active];
  let newest = tabs[0];
  for (const tab of tabs) {
    if ((tab.last_active || 0) > (newest.last_active || 0)) newest = tab;
  }
  return [newest];
}

/**
 * Forget everything held for a tab that is being closed: pending debounced
 * session writes, staged restore geometry/env, the restored flag, the stored
 * scrollback/PTY keys, and the live PTY itself. The backend `terminal_kill`
 * walks the whole child process tree, so no shell (or grandchild) is left
 * behind; the panel's unmount cleanup releasing the same lease afterwards is
 * a harmless second kill of an already-dead id.
 */
function _forgetTerminalTabState(tabId: string): void {
  clearRestored(tabId);
  _restoredGeometry.delete(tabId);
  _stagedEnv.delete(tabId);
  _lastGeometry.delete(tabId);
  for (const [key, timer] of _sessionWriteTimers) {
    if (key.endsWith(`\u0000${tabId}`)) {
      clearTimeout(timer);
      _sessionWriteTimers.delete(key);
    }
  }
  try {
    localStorage.removeItem(PTY_KEY(tabId));
    localStorage.removeItem(SCROLLBACK_KEY(tabId));
  } catch { /* no storage in this context - nothing to forget */ }
  const ptyId = terminalPtyForTab(tabId);
  if (ptyId) {
    unregisterTerminalPty(ptyId);
    if (typeof terminalKill === 'function') terminalKill(ptyId).catch(() => {});
  }
}

/**
 * The lowest free `Terminal N` title among the LIVE tabs.
 *
 * The previous `terminalTabs.length + 1` drifted badly: after closing a few
 * tabs, two remaining tabs could be called "Terminal 9" and "Terminal 10",
 * which reads like ten shells are running. Custom names are skipped, so a new
 * tab can never duplicate an existing title.
 */
export function nextTerminalTitle(tabs: Array<{ title: string }>): string {
  const used = new Set(tabs.map((t) => t.title.trim()).filter(Boolean));
  let n = 1;
  while (used.has(`Terminal ${n}`)) n += 1;
  return `Terminal ${n}`;
}

// -- Coalesced git refresh ----------------------------------------------------
// Single entry point for ALL git data loads. Trailing-debounced, deduped
// against any in-flight run (StrictMode double-effects, dir-update races,
// panel remounts), and hash-gated: when HEAD+status are unchanged since the
// last good refresh, downstream loads are skipped entirely.

const GIT_REFRESH_DEBOUNCE_MS = 350;

let _gitRefreshTimer: ReturnType<typeof setTimeout> | null = null;
let _gitRefreshInFlight: Promise<void> | null = null;
const _lastGoodGitHash = new Map<string, string>();

/** Deterministic gate signature for a repo snapshot. */
function _gitGateHash(status: GitStatus | null): string {
  if (!status) return 'none';
  const porcelain = Object.entries(status)
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([k, v]) => `${k}=${String(v)}`)
    .join(';');
  return `${status.head ?? ''}|${porcelain}`;
}

/** Test-only escape hatch: clears debounce timer, in-flight marker and gates. */
export function _resetGitRefreshState() {
  if (_gitRefreshTimer) { clearTimeout(_gitRefreshTimer); _gitRefreshTimer = null; }
  _gitRefreshInFlight = null;
  _lastGoodGitHash.clear();
}

async function _runGitRefresh(dir: string, get: () => HaruStore, bypassGate: boolean) {
  // Never let a stale-dir run poison another directory's gate.
  if (get().currentDir !== dir) return;
  // In-flight dedupe: StrictMode / races join the active run instead of
  // stacking duplicate invoke storms.
  if (_gitRefreshInFlight) return _gitRefreshInFlight;

  const run = (async () => {
    const st = get();
    // Probe first - this also writes gitRepoPresent/gitStatus through.
    await st.loadGitStatus();
    if (get().currentDir !== dir) return;

    const status = get().gitStatus;
    if (!get().gitRepoPresent || !status) {
      _lastGoodGitHash.set(dir, _gitGateHash(status));
      return; // not a repo - downstream loads are pointless
    }

    const hash = _gitGateHash(status);
    if (!bypassGate && _lastGoodGitHash.get(dir) === hash) {
      return; // unchanged since last good refresh - status already written through
    }

    await Promise.all([
      st.loadGitFileList(),
      st.loadGitBranches(),
      st.loadGitLogRich(),
      st.loadGitStash(),
      st.loadGitRemotes(),
    ]);
    _lastGoodGitHash.set(dir, _gitGateHash(get().gitStatus));
  })().catch((e) => {
    console.debug('refreshGit pipeline failed:', e);
  });

  _gitRefreshInFlight = run.finally(() => { _gitRefreshInFlight = null; });
  return _gitRefreshInFlight;
}

function _scheduleGitRefresh(dir: string, get: () => HaruStore) {
  if (_gitRefreshTimer) clearTimeout(_gitRefreshTimer);
  _gitRefreshTimer = setTimeout(() => {
    _gitRefreshTimer = null;
    void _runGitRefresh(dir, get, false);
  }, GIT_REFRESH_DEBOUNCE_MS);
}


// -- Multi-pane editor model helpers ---------------------------------------

/** Hard cap on simultaneously visible editor panes. */
export const MAX_EDITOR_PANES = 4;

/**
 * Enforce the pane-model invariants against the authoritative tab list:
 * - at least one pane (empty `main` when no tabs exist)
 * - every tab path lives in EXACTLY one pane (first occurrence wins; stray
 *   tabs are appended to the focused pane so out-of-band additions - e.g.
 *   AppShell writing `slidePanelTabs` directly - still render)
 * - stale ids removed, pane actives validated
 */
export function reconcilePanes(
    panes: SlidePaneState[] | undefined | null,
    tabPaths: string[],
    preferPaneId?: string
): SlidePaneState[] {
    const base: SlidePaneState[] = Array.isArray(panes) && panes.length > 0
        ? panes.filter(p => p && typeof p.id === 'string' && Array.isArray(p.tabs))
        : [{ id: 'main', tabs: [], active: null }];
    const known = new Set(tabPaths);
    const seen = new Set<string>();
    // Drop stale ids (no longer real tabs) and duplicates (first occurrence wins).
    const cleaned = base.map(p => {
        const tabs: string[] = [];
        for (const t of p.tabs) {
            if (!known.has(t) || seen.has(t)) continue;
            seen.add(t);
            tabs.push(t);
        }
        return { ...p, tabs, active: p.active !== null && tabs.includes(p.active) ? p.active : null };
    });
    // Any tab without a home goes to the preferred (focused) pane when it
    // survives cleaning, else the last pane.
    let homeIdx = cleaned.findIndex(p => p.id === preferPaneId);
    if (homeIdx === -1) homeIdx = cleaned.length - 1;
    for (const t of tabPaths) {
        if (!seen.has(t)) cleaned[homeIdx].tabs.push(t);
    }
    return cleaned;
}

/** Lazily bound store api so exported helpers avoid a circular import. */
let _slideApi: { getState: () => HaruStore; setState: (partial: Partial<HaruStore>) => void } | null = null;

function _notify(msg: string) {
    try { _slideApi?.getState().addNotification(msg, 'info'); } catch { /* standalone stores */ }
}

/**
 * Create a new pane to the right of the focused pane, seeded with `path`
 * (default: the focused pane's active tab). Seeding MOVES the tab into the
 * new pane to preserve single-membership. Returns the new pane id or null.
 */
export function splitEditorRight(path?: string): string | null {
    const api = _slideApi;
    if (!api) return null;
    const st = api.getState();
    const panes: SlidePaneState[] = st.slidePanes?.length ? st.slidePanes : [{ id: 'main', tabs: [], active: null }];
    const srcIdx = Math.max(0, panes.findIndex(p => p.id === st.focusedPaneId));
    const src = panes[srcIdx] ?? panes[0];
    if (!src) return null;
    if (panes.length >= MAX_EDITOR_PANES) {
        _notify(`Split limit reached - max ${MAX_EDITOR_PANES} editor panes`);
        return null;
    }
    const known = new Set(st.slidePanelTabs.map(t => t.path));
    const seed = (path && known.has(path)) ? path : src.active ?? st.slidePanelTabs[st.slidePanelTabs.length - 1]?.path ?? null;
    if (!seed) {
        _notify('Open a file before splitting');
        return null;
    }
    const id = `pane-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
    const next = panes.map((p, i) => (i === srcIdx ? { ...p, tabs: p.tabs.filter(t => t !== seed), active: p.active === seed ? (p.tabs.filter(t => t !== seed).slice(-1)[0] ?? null) : p.active } : p));
    next.splice(srcIdx + 1, 0, { id, tabs: [seed], active: seed });
    api.setState({ slidePanes: next, focusedPaneId: id, slidePanelActiveTab: seed, slidePanelOpen: true });
    return id;
}

/** Move a tab into another pane (or reorder within it). Returns success. */
export function moveTabToPane(path: string, paneId: string, index?: number): boolean {
    const api = _slideApi;
    if (!api) return false;
    const st = api.getState();
    if (!st.slidePanes.some(p => p.id === paneId)) return false;
    if (!st.slidePanes.some(p => p.tabs.includes(path))) return false;
    st.moveTabBetweenPanes(path, paneId, index);
    st.setFocusedPane(paneId);
    return true;
}

/**
 * Close a pane and merge its tabs into the nearest surviving pane (left
 * neighbor preferred). Never closes below one pane.
 */
export function closePane(paneId: string): void {
    const api = _slideApi;
    if (!api) return;
    const st = api.getState();
    const panes = st.slidePanes ?? [];
    if (panes.length <= 1) return;
    const i = panes.findIndex(p => p.id === paneId);
    if (i === -1) return;
    const victim = panes[i];
    const targetIdx = i > 0 ? i - 1 : 1;
    const target = panes[targetIdx];
    const mergedTabs = [...target.tabs, ...victim.tabs];
    const merged = {
        ...target,
        tabs: mergedTabs,
        active: target.active ?? mergedTabs[mergedTabs.length - 1] ?? null,
    };
    const next = panes.filter(p => p.id !== paneId).map(p => (p.id === target.id ? merged : p));
    api.setState({
        slidePanes: next,
        focusedPaneId: merged.id,
        slidePanelActiveTab: merged.active,
        slidePanelOpen: st.slidePanelTabs.length > 0,
    });
}

/** Focus a specific pane (no-op when unknown). */
export function focusPane(paneId: string): void {
    _slideApi?.getState().setFocusedPane(paneId);
}

/**
 * Place `path` into pane `ownerId` enforcing single membership: removed from
 * every other pane first; panes emptied by the move are closed (min 1 pane).
 */
function placeTabInPanes(panes: SlidePaneState[], path: string, ownerId: string): SlidePaneState[] {
    let next = panes.map(p => {
        if (p.id === ownerId) {
            return { ...p, tabs: p.tabs.includes(path) ? p.tabs : [...p.tabs, path], active: path };
        }
        return p.tabs.includes(path) ? { ...p, tabs: p.tabs.filter(t => t !== path), active: p.active === path ? null : p.active } : p;
    });
    const kept = next.filter(p => p.id === ownerId || p.tabs.length > 0);
    next = kept.length > 0 ? kept : [{ id: 'main', tabs: [], active: null }];
    return next;
}

// -- Terminal split LAYOUT TREE ----------------------------------------------
// The persisted slice (`store/index.ts`, not this file's to change) only carries
// the legacy column COUNT (`terminalSplitPref`), so the tree - directions,
// nesting and sizes - lives in this module beside the slice that owns pane
// records. `terminalSplitPanes` stays the authoritative list of secondary pane
// records (id + shell); the tree's leaves are kept in lockstep with it by the
// split actions below, which is why they mutate the tree and the records
// together and never one without the other.
//
// Module-level for the same reason the editor-pane helpers above are: it lets
// the split actions live on the store slice (and be unit-tested with a bare
// store) while the tree stays out of the `TerminalSlice` type contract.

let _splitLayout: TerminalNode = layoutLeaf(PRIMARY_PANE_ID);
let _focusedSplitPane: string = PRIMARY_PANE_ID;
let _resizeTimer: ReturnType<typeof setTimeout> | null = null;
const _splitSubscribers = new Set<() => void>();

function _setSplitLayout(next: TerminalNode, options: { persist?: boolean } = {}): void {
    if (next === _splitLayout) return;
    _splitLayout = next;
    if (options.persist !== false) saveLayout(next);
    _notifySplitSubscribers();
}

function _notifySplitSubscribers(): void {
    for (const fn of _splitSubscribers) {
        try { fn(); } catch { /* one bad subscriber must not break the split */ }
    }
}

/** The current split tree. Read by TerminalSplitView on every render. */
export function getTerminalSplitLayout(): TerminalNode {
    return _splitLayout;
}

/** Subscribe to split-tree changes (pane added, closed, resized, rebalanced). */
export function subscribeTerminalSplitLayout(fn: () => void): () => void {
    _splitSubscribers.add(fn);
    return () => { _splitSubscribers.delete(fn); };
}

/** The pane keyboard actions and "focus" target. */
export function getTerminalFocusPane(): string {
    return _focusedSplitPane;
}

export function setTerminalFocusPane(paneId: string): void {
    if (!collectPanes(_splitLayout).includes(paneId)) return;
    if (_focusedSplitPane === paneId) return;
    _focusedSplitPane = paneId;
    // The tree did not change, only the cursor; subscribers that mirror the
    // tree would bail on an identical value, so they also bump a nonce. Without
    // this the focus ring and the toolbar's "close focused pane" stayed on the
    // previously focused pane after a click.
    _notifySplitSubscribers();
}

function _newSplitPaneId(): string {
    return `tsplit-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
}

/** Append a leaf to the right of the tree's last pane. */
function _appendRight(tree: TerminalNode, paneId: string): TerminalNode {
    const leaves = collectPanes(tree);
    const last = leaves[leaves.length - 1] ?? PRIMARY_PANE_ID;
    return splitLayoutPane(tree, last, 'row', paneId);
}

/**
 * Append a pane record and return its id. The id is minted here (never by the
 * caller) so the record list and the tree can never disagree about it, and the
 * record is written straight through `setState` rather than back through
 * `addTerminalSplitColumn` — that action is this feature's public entry point
 * and calling it from here would recurse.
 */
function _appendPaneRecord(shell?: string): string {
    const store = _storeApi;
    const id = _newSplitPaneId();
    store?.setState((s: HaruStore) => ({
        terminalSplitPanes: [...s.terminalSplitPanes, { id, shell }],
        terminalSplitPref: s.terminalSplitPanes.length + 2,
    }));
    return id;
}

function _removePaneRecord(paneId: string): void {
    _storeApi?.setState((s: HaruStore) => ({
        terminalSplitPanes: s.terminalSplitPanes.filter((p) => p.id !== paneId),
        terminalSplitPref: Math.max(1, s.terminalSplitPanes.length),
    }));
}

/**
 * Split a pane along `direction`: `'row'` puts the new pane to the RIGHT,
 * `'col'` stacks it BELOW. Returns the new pane's id, or null when the cap is
 * reached or the target no longer exists.
 */
export function splitTerminalPane(targetPaneId: string, direction: SplitDirection, shell?: string): string | null {
    if (paneCount(_splitLayout) >= MAX_TERMINAL_PANES) {
        _storeApi?.getState().addNotification(
            `Split limit reached - max ${MAX_TERMINAL_PANES} terminal panes`, 'info');
        return null;
    }
    // Mint the id first so a rejected split leaves no record behind.
    const id = _appendPaneRecord(shell);
    const next = splitLayoutPane(_splitLayout, targetPaneId, direction, id);
    if (next === _splitLayout) {
        _removePaneRecord(id);
        return null;
    }
    _focusedSplitPane = id;
    _setSplitLayout(next);
    return id;
}

/** Equal shares everywhere - the escape hatch after dragging panes around. */
export function rebalanceTerminalSplitLayout(): void {
    _setSplitLayout(rebalanceLayout(_splitLayout));
}

/**
 * "Even out the panes": equalise the group the FOCUSED pane belongs to, leaving
 * every other group in the tree alone. This is what the context menu item and
 * the pane-header button do; `rebalanceTerminalSplitLayout` is the whole-tree
 * version and is reachable from the dock command palette.
 *
 * Focusing the pane is what disambiguates it, so this also focuses
 * `paneId` when one is given - the context menu passes the pane that was
 * right-clicked, and the header passes its own.
 */
export function evenOutTerminalSplitGroup(paneId?: string): void {
    const target = paneId && collectPanes(_splitLayout).includes(paneId)
        ? paneId
        : _focusedSplitPane;
    if (target !== _focusedSplitPane) _focusedSplitPane = target;
    const next = evenOutGroupLayout(_splitLayout, target);
    if (next === _splitLayout) return;
    _setSplitLayout(next);
}

/**
 * Record the sizes react-resizable-panels reported for the group at
 * `groupPath` (child indices from the root).
 *
 * Called from `onLayoutChanged`, which the library fires once the pointer is
 * released - not on every move. That matters: the library already moves the DOM
 * during a drag, so re-rendering the whole tree per pointer event would
 * re-render every live xterm for nothing. Persistence is debounced here anyway,
 * because a keyboard resize fires the same callback per keypress.
 */
export function resizeTerminalSplitLayout(groupPath: number[], sizes: number[]): void {
    const next = setSizesAtPath(_splitLayout, groupPath, sizes);
    if (next === _splitLayout) return;
    if (!_resizeTimer) {
        _resizeTimer = setTimeout(() => {
            _resizeTimer = null;
            saveLayout(_splitLayout);
        }, 250);
    }
    _setSplitLayout(next, { persist: false });
}

/**
 * Move the focus ring on to the next pane in visual order and return the pane
 * that ended up focused.
 *
 * Focus is the only thing this changes - it does NOT raise the pane or switch
 * the tab, because the primary pane's content belongs to `TerminalPanel` and
 * stealing it from here would fight the tab strip. The visible consequence is
 * the focus ring, which is what the action promises.
 */
export function focusNextTerminalSplitPane(): string {
    const panes = collectPanes(_splitLayout);
    if (panes.length < 2) return _focusedSplitPane;
    const at = panes.indexOf(_focusedSplitPane);
    _focusedSplitPane = panes[(at + 1) % panes.length] ?? PRIMARY_PANE_ID;
    // Focus is not persisted (it is a per-launch cursor, not a layout), but the
    // ring is drawn from the tree, so the view has to re-render.
    _notifySplitSubscribers();
    return _focusedSplitPane;
}

/** Close a pane by id. Returns the id that ended up focused. */
export function closeTerminalSplitPaneById(paneId: string): void {
    if (paneId === PRIMARY_PANE_ID) return;
    const next = closeLayoutPane(_splitLayout, paneId);
    if (next === _splitLayout) return;
    _removePaneRecord(paneId);
    if (!collectPanes(next).includes(_focusedSplitPane)) _focusedSplitPane = PRIMARY_PANE_ID;
    _setSplitLayout(next);
}

/** Drop every secondary pane and return to a single terminal. */
export function collapseAllTerminalSplitPanes(): void {
    if (paneCount(_splitLayout) <= 1 && !_storeApi?.getState().terminalSplitPanes.length) return;
    _storeApi?.setState({ terminalSplitPanes: [], terminalSplitPref: 1 });
    _focusedSplitPane = PRIMARY_PANE_ID;
    _setSplitLayout(layoutLeaf(PRIMARY_PANE_ID));
}

/**
 * Close every other terminal, keeping `keepTabId`. Each close goes through
 * `closeTerminalTab`, so every PTY is killed (whole process tree), its
 * session writes are cancelled, and its persisted record is deleted.
 * Split panes belong to the kept tab's primary pane and are left alone.
 */
export async function closeOtherTerminalTabs(keepTabId: string): Promise<void> {
    const api = _storeApi;
    if (!api || !keepTabId) return;
    const ids = api.getState().terminalTabs.filter((t) => t.id !== keepTabId).map((t) => t.id);
    for (const id of ids) {
        await api.getState().closeTerminalTab(id);
    }
}

/**
 * Close ALL terminals: every tab (killing each PTY tree and deleting each
 * persisted record) plus every split pane, leaving no shell behind.
 */
export async function closeAllTerminalTabs(): Promise<void> {
    const api = _storeApi;
    if (!api) return;
    const ids = api.getState().terminalTabs.map((t) => t.id);
    collapseAllTerminalSplitPanes();
    for (const id of ids) {
        await api.getState().closeTerminalTab(id);
    }
    api.setState({ terminalTabs: [], activeTerminalTabId: null, activeTerminalPtyId: null, terminalVisible: false });
}

/**
 * Rehydrate the tree when the dock mounts.
 *
 * Three sources have to agree before the first PTY is spawned:
 *   1. the persisted tree (directions, nesting, sizes) - this module's own key
 *   2. `terminalSplitPref`, the count that DOES round-trip through the
 *      persisted store slice
 *   3. `terminalSplitPanes`, the pane records (not persisted - fresh shells are
 *      always created, because a PTY cannot survive a restart)
 *
 * The tree wins on shape; the count wins on how many panes there are; the pane
 * records are recreated for whatever the tree ends up containing.
 */
export function hydrateTerminalSplitLayout(): void {
    const store = _storeApi;
    if (!store) return;
    const known = new Set(store.getState().terminalSplitPanes.map((p) => p.id));
    const desired = Math.max(1, Math.min(MAX_TERMINAL_PANES, store.getState().terminalSplitPref || 1));

    let tree = loadLayout(known);
    let count = paneCount(tree);

    if (count < desired) {
        while (count < desired && count < MAX_TERMINAL_PANES) {
            const id = _appendPaneRecord();
            const next = _appendRight(tree, id);
            if (next === tree) break;
            tree = next;
            count += 1;
        }
    } else if (count > desired) {
        for (const id of collectPanes(tree).filter((p) => p !== PRIMARY_PANE_ID)) {
            if (count <= desired) break;
            const next = closeLayoutPane(tree, id);
            if (next === tree) continue;
            tree = next;
            count -= 1;
            _removePaneRecord(id);
        }
    }

    if (!collectPanes(tree).includes(_focusedSplitPane)) {
        _focusedSplitPane = PRIMARY_PANE_ID;
    }
    _setSplitLayout(tree);
}

// Late-bound to the persisted store instance so these helpers can run without
// importing `store/index` (which would be an import cycle) and can be exercised
// from tests against a bare store.
type TerminalStoreApi = {
    getState: () => HaruStore;
    setState: (partial: Partial<HaruStore> | ((s: HaruStore) => Partial<HaruStore>)) => void;
};

let _storeApi: TerminalStoreApi | null = null;

/** Wire the module-level split state to the persisted store instance. */
export function bindTerminalSplitStore(api: TerminalStoreApi): void {
    _storeApi = api;
}

/** Test seam. */
export function _resetTerminalSplitState(): void {
    _splitLayout = layoutLeaf(PRIMARY_PANE_ID);
    _focusedSplitPane = PRIMARY_PANE_ID;
    _splitSubscribers.clear();
    if (_resizeTimer) { clearTimeout(_resizeTimer); _resizeTimer = null; }
}

/** Grow or shrink the tree to `count` panes, keeping records in step. */
function _setSplitPaneCount(count: number): void {
    const clamped = Math.max(1, Math.min(MAX_TERMINAL_PANES, Math.round(count) || 1));
    let tree = _splitLayout;
    let current = paneCount(tree);
    while (current < clamped) {
        const id = _appendPaneRecord();
        const next = _appendRight(tree, id);
        if (next === tree) break;
        tree = next;
        current += 1;
    }
    while (current > clamped) {
        const extras = collectPanes(tree).filter((p) => p !== PRIMARY_PANE_ID);
        const victim = extras[extras.length - 1];
        if (victim === undefined) break;
        const next = closeLayoutPane(tree, victim);
        if (next === tree) break;
        tree = next;
        current -= 1;
        _removePaneRecord(victim);
    }
    if (!collectPanes(tree).includes(_focusedSplitPane)) {
        _focusedSplitPane = PRIMARY_PANE_ID;
    }
    _setSplitLayout(tree);
}

/**
 * No SSH backend command exists in this build, so every SSH/SFTP entry point
 * rejects with this instead of invoking a command that can only fail.
 */
export const SSH_UNAVAILABLE =
    'SSH and SFTP are not available in this build (no backend command is registered).';

function _performDirUpdate(dir: string, get: () => HaruStore) {
  // Fast / essential:
  get().loadDirectoryTree();

  // All git loads flow through the coalescing pipeline (probe + hash gate).
  get().refreshGit(dir);

  // Heavy repo context scan: run on idle callback or after a short delay
  get().setRepoContextStatus('scanning');
  get().setRepoContextError(null);
  const runContextScan = () => {
    const REPO_CONTEXT_TIMEOUT = 15_000;
    const ctxPromise = invoke('generate_repo_context', { dir });
    const timeoutPromise = new Promise<never>((_, reject) =>
      setTimeout(() => reject(new Error('Scan timed out after 15s')), REPO_CONTEXT_TIMEOUT)
    );
    Promise.race([ctxPromise, timeoutPromise]).then(() => {
      get().setRepoContextStatus('ready');
    }).catch(err => {
      if (String(err).includes('timed out')) {
        console.warn('Background repo context generation failed:', err);
        get().setRepoContextError('Workspace scan timed out — the project may be too large or a filesystem issue.');
      } else {
        console.debug('Background repo context generation failed:', err);
        get().setRepoContextStatus('idle');
      }
    });
  };

  if (typeof requestIdleCallback !== 'undefined') {
    requestIdleCallback(runContextScan, { timeout: 2000 });
  } else {
    setTimeout(runContextScan, 200);
  }
}

export const createTerminalSlice: StateCreator<
    HaruStore,
    [['zustand/persist', unknown]],
    [],
    TerminalSlice
> = (set, get) => {
    // Bind module-level split helpers (splitEditorRight/closePane/...) to this
    // store instance without importing the persisted store (cycle-free).
    _slideApi = { getState: get, setState: (partial) => set(partial) };
    // Same seam for the terminal split tree and the live session-record writes,
    // which live at module level so the split actions can be unit-tested
    // against a bare store.
    bindTerminalSplitStore({ getState: get, setState: set });
    return {
    activeTab: 'terminal',
    previousActiveTab: 'terminal',
    currentDir: '',
    gitActiveFile: null,
    gitDiffLines: [],
    activeFile: null,
    viewerFile: null,
    slidePanelOpen: false,
    slidePanelTabs: [],
    slidePanelActiveTab: null,
    slidePanes: [{ id: 'main', tabs: [], active: null }],
    focusedPaneId: 'main',
    dirtyFiles: [],
    openSlidePanel: async (path: string) => {
        // Bookmark and command jumps pass normalized `/` paths while the tree
        // opens native `\` paths. Reuse the tab that already exists for the same
        // file instead of creating a second tab for one path.
        const norm = (p: string) => p.replace(/\\/g, '/').toLowerCase();
        const canonical = get().slidePanelTabs.find((t) => norm(t.path) === norm(path))?.path;
        if (canonical) path = canonical;
        const name = path.split(/[/\\]/).pop() || path;

        // Indexer telemetry is not needed to make the click feel instant.
        invoke('set_active_file', { filePath: path }).catch((err) =>
            console.error('Indexer active file error:', err)
        );

        const existing = get().slidePanelTabs.find((t) => t.path === path);
        if (existing) {
            // Already open: focus the live buffer synchronously. The previous
            // path awaited `viewer_kind` and `read_file` before switching tabs,
            // which made clicking a tab you could already see feel slower than
            // opening a new file. A clean buffer still gets a background refresh
            // so an external edit appears; a dirty buffer is never touched.
            const panes = get().slidePanes.length > 0
                ? get().slidePanes
                : [{ id: 'main', tabs: [] as string[], active: null as string | null }];
            const ownerId = panes.some(p => p.id === get().focusedPaneId) ? get().focusedPaneId : panes[0].id;
            const nextPanes = placeTabInPanes(panes, path, ownerId);
            set({
                slidePanelOpen: true,
                slidePanes: nextPanes,
                focusedPaneId: nextPanes.some(p => p.id === ownerId) ? ownerId : nextPanes[nextPanes.length - 1].id,
                slidePanelActiveTab: path,
            });

            if (existing.kind === 'text' && !get().dirtyFiles.includes(path)) {
                void (async () => {
                    try {
                        const { sandboxRoot } = await import('../lib/api/files');
                        const kind = await invoke<{ kind: string }>('viewer_kind', { path, sandboxRoot: sandboxRoot() });
                        if (kind.kind !== 'text') return;
                        const fresh = await invoke<string>('read_file', { path });
                        set(s => {
                            const tab = s.slidePanelTabs.find(t => t.path === path);
                            // The user may have started typing while this read was
                            // in flight; that buffer is the live one.
                            if (!tab || tab.kind !== 'text' || s.dirtyFiles.includes(path) || tab.content === fresh) return {};
                            return {
                                slidePanelTabs: s.slidePanelTabs.map(t => t.path === path ? { ...t, content: fresh } : t),
                            };
                        });
                    } catch {
                        /* keep the buffer we already have */
                    }
                })();
            }
            return;
        }

        const request = ++_slideOpenRequest;
        try {
            // Imported lazily: files.ts pulls in store/index.ts, so a static
            // import would cycle and leave `createTerminalSlice` uninitialised
            // for importers that enter through this module.
            const { sandboxRoot } = await import('../lib/api/files');
            const kind = await invoke<{ kind: string }>('viewer_kind', { path, sandboxRoot: sandboxRoot() });
            const tabKind = kind.kind as 'directory' | 'text' | 'image' | 'pdf' | 'binary' | 'too_large';
            
            if (tabKind === 'directory') {
                const expanded = get().foldertreeExpanded;
                if (!expanded.includes(path)) {
                    set({ foldertreeExpanded: [...expanded, path] });
                    get().loadDirectoryTree();
                }
                window.dispatchEvent(new CustomEvent('haru:open-file-tree'));
                return;
            }

            let content: string | undefined;
            if (tabKind === 'text') {
                content = await invoke<string>('read_file', { path });
            }
            set(s => {
                const existingIdx = s.slidePanelTabs.findIndex(t => t.path === path);
                const existingTab = existingIdx === -1 ? undefined : s.slidePanelTabs[existingIdx];
                // A clicked tab can be reopened again while its first read is
                // still in flight. Keep the freshest content unless the user
                // made the buffer dirty in the meantime.
                const keepContent = existingTab?.kind === 'text' && s.dirtyFiles.includes(path);
                const nextContent = keepContent ? existingTab.content : content;
                let newTabs: typeof s.slidePanelTabs;
                if (existingIdx === -1) {
                    newTabs = [...s.slidePanelTabs, { path, name, kind: tabKind, content: nextContent }];
                } else {
                    newTabs = s.slidePanelTabs.map((t, i) =>
                        i === existingIdx
                            ? { ...t, kind: (t.kind === tabKind ? t.kind : tabKind), content: nextContent }
                            : t
                    );
                }
                // Open into the focused pane (or the first pane defensively),
                // enforcing single membership across panes.
                const panes = s.slidePanes.length > 0 ? s.slidePanes : [{ id: 'main', tabs: [] as string[], active: null as string | null }];
                const ownerId = panes.some(p => p.id === s.focusedPaneId) ? s.focusedPaneId : panes[0].id;
                const nextPanes = placeTabInPanes(panes, path, ownerId);
                // A slower, older click still contributes its tab, but only the
                // newest request may take focus. Otherwise the file that took
                // longest to read wins regardless of what the user clicked last.
                const isLatest = request === _slideOpenRequest;
                const focusedPanes = isLatest
                    ? nextPanes
                    : nextPanes.map(p => p.id === ownerId && s.slidePanelActiveTab && p.tabs.includes(s.slidePanelActiveTab)
                        ? { ...p, active: s.slidePanelActiveTab }
                        : p);
                return {
                    slidePanelOpen: true,
                    slidePanelTabs: newTabs,
                    slidePanes: focusedPanes,
                    focusedPaneId: isLatest && focusedPanes.some(p => p.id === ownerId) ? ownerId : s.focusedPaneId,
                    slidePanelActiveTab: isLatest ? path : s.slidePanelActiveTab,
                };
            });
        } catch (e: unknown) {
            get().addNotification(`Failed to open file: ${String(e)}`, 'error');
        }
    },
    closeSlidePanel: () => set({ slidePanelOpen: false }),
    openViewTab: (id: string, name: string) => {
        const path = `view:${id}`;
        set(s => {
            const existingIdx = s.slidePanelTabs.findIndex(t => t.path === path);
            let newTabs: typeof s.slidePanelTabs;
            if (existingIdx === -1) {
                newTabs = [...s.slidePanelTabs, { path, name, kind: 'view' as const }];
            } else {
                newTabs = s.slidePanelTabs;
            }
            const panes = s.slidePanes.length > 0 ? s.slidePanes : [{ id: 'main', tabs: [] as string[], active: null as string | null }];
            const ownerId = panes.some(p => p.id === s.focusedPaneId) ? s.focusedPaneId : panes[0].id;
            const nextPanes = placeTabInPanes(panes, path, ownerId);
            return {
                slidePanelOpen: true,
                slidePanelTabs: newTabs,
                slidePanes: nextPanes,
                focusedPaneId: nextPanes.some(p => p.id === ownerId) ? ownerId : nextPanes[nextPanes.length - 1].id,
                slidePanelActiveTab: path,
            };
        });
    },
    closeSlidePanelTab: (path: string) => set(s => {
        const newTabs = s.slidePanelTabs.filter(t => t.path !== path);
        let panes: SlidePaneState[] = s.slidePanes.map(p => {
            const idx = p.tabs.indexOf(path);
            if (idx === -1 && p.active !== path) return p;
            const tabs = p.tabs.filter(t => t !== path);
            const active = p.active === path
                ? (tabs[Math.min(idx, tabs.length - 1)] ?? null)
                : p.active;
            return { ...p, tabs, active };
        });
        // Auto-close panes that ran out of tabs - never below one pane.
        const kept = panes.filter(p => p.tabs.length > 0);
        panes = kept.length > 0 ? kept : [{ id: 'main', tabs: [], active: null }];
        let focusedPaneId = s.focusedPaneId;
        if (!panes.some(p => p.id === focusedPaneId)) {
            focusedPaneId = panes[panes.length - 1].id;
        }
        return {
            slidePanelTabs: newTabs,
            slidePanes: panes,
            focusedPaneId,
            slidePanelActiveTab: panes.find(p => p.id === focusedPaneId)?.active ?? null,
            slidePanelOpen: newTabs.length > 0,
        };
    }),
    setSlidePanelActiveTab: (path: string) => set(s => {
        const owner = s.slidePanes.find(p => p.tabs.includes(path));
        if (!owner) return {};
        return {
            slidePanes: s.slidePanes.map(p => p.id === owner.id ? { ...p, active: path } : p),
            focusedPaneId: owner.id,
            slidePanelActiveTab: path,
        };
    }),
    setSlidePanes: (panes: SlidePaneState[]) => set(s => {
        const tabPaths = s.slidePanelTabs.map(t => t.path);
        const next = reconcilePanes(panes, tabPaths, s.focusedPaneId);
        let focusedPaneId = s.focusedPaneId;
        if (!next.some(p => p.id === focusedPaneId)) focusedPaneId = next[next.length - 1]?.id ?? 'main';
        return {
            slidePanes: next,
            focusedPaneId,
            slidePanelActiveTab: next.find(p => p.id === focusedPaneId)?.active ?? null,
        };
    }),
    setActiveInPane: (paneId: string, path: string) => set(s => {
        if (!s.slidePanes.some(p => p.id === paneId && p.tabs.includes(path))) return {};
        return {
            slidePanes: s.slidePanes.map(p => p.id === paneId ? { ...p, active: path } : p),
            slidePanelActiveTab: paneId === s.focusedPaneId ? path : s.slidePanelActiveTab,
        };
    }),
    moveTabBetweenPanes: (path: string, toPaneId: string, index?: number) => set(s => {
        const src = s.slidePanes.find(p => p.tabs.includes(path));
        const dst = s.slidePanes.find(p => p.id === toPaneId);
        if (!src || !dst) return {};
        let panes: SlidePaneState[];
        if (src.id === dst.id) {
            // Reorder within the same pane.
            const arr = [...src.tabs];
            const fromIdx = arr.indexOf(path);
            arr.splice(fromIdx, 1);
            let idx = index ?? arr.length;
            if (index !== undefined && index > fromIdx) idx -= 1;
            idx = Math.max(0, Math.min(idx, arr.length));
            arr.splice(idx, 0, path);
            panes = s.slidePanes.map(p => p.id === src.id ? { ...p, tabs: arr, active: path } : p);
        } else {
            const srcTabs = src.tabs.filter(t => t !== path);
            const dstTabs = [...dst.tabs];
            const idx = Math.max(0, Math.min(index ?? dstTabs.length, dstTabs.length));
            dstTabs.splice(idx, 0, path);
            panes = s.slidePanes.map(p => {
                if (p.id === src.id) {
                    return { ...p, tabs: srcTabs, active: p.active === path ? (srcTabs[srcTabs.length - 1] ?? null) : p.active };
                }
                if (p.id === dst.id) return { ...p, tabs: dstTabs, active: path };
                return p;
            });
            // A pane that gave away its last tab closes (never below one pane).
            if (srcTabs.length === 0 && panes.length > 1) {
                panes = panes.filter(p => p.id !== src.id);
            }
        }
        let focusedPaneId = s.focusedPaneId;
        if (!panes.some(p => p.id === focusedPaneId)) focusedPaneId = panes[panes.length - 1].id;
        return {
            slidePanes: panes,
            focusedPaneId,
            slidePanelActiveTab: panes.find(p => p.id === focusedPaneId)?.active ?? null,
        };
    }),
    setFocusedPane: (paneId: string) => set(s => {
        const pane = s.slidePanes.find(p => p.id === paneId);
        if (!pane) return {};
        return { focusedPaneId: paneId, slidePanelActiveTab: pane.active ?? null };
    }),
    setSlidePanelTabContent: (path: string, content: string) => set(s => ({
        slidePanelTabs: s.slidePanelTabs.map(t => t.path === path ? { ...t, content } : t),
    })),
    setFileDirty: (path: string, dirty: boolean) => set(s => ({
        dirtyFiles: dirty
            ? (s.dirtyFiles.includes(path) ? s.dirtyFiles : [...s.dirtyFiles, path])
            : s.dirtyFiles.filter(p => p !== path),
    })),
    openFile: async (path: string) => {
        await get().openSlidePanel(path);
    },
    closeFile: () => {
        set({ activeFile: null, activeTab: 'terminal' });
    },
    closeViewer: () => {
        set({ viewerFile: null, activeTab: 'terminal' });
    },
    foldertreeNodes: [],
    foldertreeExpanded: [],
    foldertreeEpoch: 0,
    setActiveTab: (tab: string) => {
        const current = get().activeTab;
        const isModal = tab === 'settings' || tab === 'agentview';
        // Only remember user-facing tabs (terminal, docker, ssh, git, editor, viewer)
        const rememberable = current !== 'settings' && current !== 'agentview';
        set({
            previousActiveTab: isModal && rememberable ? current : get().previousActiveTab,
            activeTab: tab,
        });
        if (tab === 'docker') {
            get().loadDockerContainers();
        }
    },
    setCurrentDir: (dir: string) => {
        const prev = get().currentDir;
        if (dir === prev) return;
        set({ currentDir: dir, gitActiveFile: null, gitDiffLines: [] });
        _debouncedDirUpdate(dir, get);
    },
    loadGitDiff: async (path: string) => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            const diff = await invoke<string[]>('git_diff', { dir, path });
            set({ gitDiffLines: diff, gitActiveFile: path });
        } catch (e: unknown) {
            get().addNotification(`Failed to get diff: ${String(e)}`, 'error');
        }
    },
    stageFile: async (path: string) => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            await invoke('git_stage_file', { dir, path });
            get().addNotification(`Staged ${path}`, 'success');
            get().loadGitStatus();
            get().loadGitFileList();
            if (get().gitActiveFile === path) {
                get().loadGitDiff(path);
            }
        } catch (e: unknown) {
            get().addNotification(`Stage failed: ${String(e)}`, 'error');
        }
    },
    unstageFile: async (path: string) => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            await invoke('git_unstage_file', { dir, path });
            get().addNotification(`Unstaged ${path}`, 'success');
            get().loadGitStatus();
            get().loadGitFileList();
            if (get().gitActiveFile === path) {
                get().loadGitDiff(path);
            }
        } catch (e: unknown) {
            get().addNotification(`Unstage failed: ${String(e)}`, 'error');
        }
    },
    discardFile: async (path: string) => {
        const dir = get().currentDir;
        if (!dir) return;
        if (!confirm(`Are you sure you want to discard local changes in ${path}?`)) return;
        try {
            await invoke('git_discard_file', { dir, path });
            get().addNotification(`Discarded changes in ${path}`, 'success');
            get().loadGitStatus();
            get().loadGitFileList();
            if (get().gitActiveFile === path) {
                set({ gitActiveFile: null, gitDiffLines: [] });
            }
        } catch (e: unknown) {
            get().addNotification(`Discard failed: ${String(e)}`, 'error');
        }
    },
    commitChanges: async (message: string) => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            await invoke('git_commit', { dir, message });
            get().addNotification('Committed changes successfully', 'success');
            get().forceRefreshGit();
            set({ gitActiveFile: null, gitDiffLines: [] });
        } catch (e: unknown) {
            get().addNotification(`Commit failed: ${String(e)}`, 'error');
        }
    },
    checkoutBranch: async (branch: string) => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            const cleanBranch = branch.replace('*', '').trim().split(' ')[0];
            await invoke('git_checkout_branch', { dir, branch: cleanBranch });
            get().addNotification(`Checked out branch ${cleanBranch}`, 'success');
            get().forceRefreshGit();
            get().loadDirectoryTree();
        } catch (e: unknown) {
            const msg = (e == null ? '' : String(e)) || 'Unknown error';
            get().addNotification(`Checkout failed: ${msg}`, 'error');
            console.error('Branch checkout failed:', e);
        }
    },
    createNewBranch: async (branch: string) => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            await invoke('git_create_branch', { dir, branch });
            get().addNotification(`Created and checked out branch ${branch}`, 'success');
            get().forceRefreshGit();
        } catch (e: unknown) {
            get().addNotification(`Failed to create branch: ${String(e)}`, 'error');
        }
    },
    loadDirectoryTree: async () => {
        const dir = get().currentDir;
        if (!dir) return;
        const nextEpoch = get().foldertreeEpoch + 1;
        set({ foldertreeEpoch: nextEpoch });
        try {
            const result = await invoke<{ epoch: number; nodes: FileNode[] }>('list_directory', {
                path: dir,
                expanded: get().foldertreeExpanded,
                epoch: nextEpoch,
            });
            if (result.epoch === nextEpoch && get().foldertreeEpoch === nextEpoch) {
                set({ foldertreeNodes: result.nodes });
            }
        } catch (e) {
            console.error('Failed to load directory tree', e);
        }
    },
    toggleFolder: async (path: string) => {
        const expanded = get().foldertreeExpanded;
        let newExpanded: string[];
        if (expanded.includes(path)) {
            newExpanded = expanded.filter(p => p !== path);
        } else {
            newExpanded = [...expanded, path];
        }
        set({ foldertreeExpanded: newExpanded });
        get().loadDirectoryTree();
    },
    gitRemotes: [],
    refreshGit: (dir?: string) => {
        const target = dir || get().currentDir;
        if (!target) return;
        _scheduleGitRefresh(target, get);
    },
    forceRefreshGit: (dir?: string) => {
        const target = dir || get().currentDir;
        if (!target) return;
        if (_gitRefreshTimer) { clearTimeout(_gitRefreshTimer); _gitRefreshTimer = null; }
        void _runGitRefresh(target, get, true);
    },
    loadGitRemotes: async () => {
        const dir = get().currentDir;
        if (!dir || dir.trim() === '' || dir === '.' || dir === '\\') return;
        try {
            const remotes = await invoke<GitRemote[]>('git_remotes', { dir });
            set({ gitRemotes: remotes });
        } catch (e) {
            console.debug('Failed to fetch git remotes', e);
        }
    },
    gitPush: async (remote?: string, branch?: string) => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            const result = await invoke<string>('git_push', { dir, remote: remote || null, branch: branch || null });
            get().addNotification(`Push successful: ${result || 'up to date'}`, 'success');
            get().forceRefreshGit();
        } catch (e: unknown) {
            get().addNotification(`Push failed: ${String(e)}`, 'error');
        }
    },
    gitPull: async (remote?: string, branch?: string) => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            const result = await invoke<string>('git_pull', { dir, remote: remote || null, branch: branch || null });
            get().addNotification(`Pull successful: ${result || 'already up to date'}`, 'success');
            get().forceRefreshGit();
        } catch (e: unknown) {
            get().addNotification(`Pull failed: ${String(e)}`, 'error');
        }
    },
    gitFetch: async (remote?: string) => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            await invoke<string>('git_fetch', { dir, remote: remote || null });
            get().addNotification('Fetch complete', 'success');
            get().forceRefreshGit();
        } catch (e: unknown) {
            get().addNotification(`Fetch failed: ${String(e)}`, 'error');
        }
    },
    inputLocked: false,
    setInputLocked: (flag: boolean) => set({ inputLocked: flag }),
    rightPanelOpen: false,
    setRightPanelOpen: (open) => set({ rightPanelOpen: open }),
    leftSidebarCollapsed: false,
    setLeftSidebarCollapsed: (collapsed) => set({ leftSidebarCollapsed: collapsed }),
    terminalVisible: false,
    setTerminalVisible: (visible) => set({ terminalVisible: visible }),
    terminalFullscreen: false,
    setTerminalFullscreen: (fullscreen) => set({ terminalFullscreen: fullscreen }),
    bottomDockTab: 'terminal',
    setBottomDockTab: (tab) => set({ bottomDockTab: tab }),
    showCommandDeck: true,
    setShowCommandDeck: (flag: boolean) => set({ showCommandDeck: flag }),
    commandDeckSections: {
        git: true,
        docker: true,
        ssh: true,
        project: true,
        recent: true,
    },
    setCommandDeckSection: (section: keyof TerminalSlice['commandDeckSections'], enabled: boolean) => set((state) => ({
        commandDeckSections: {
            ...state.commandDeckSections,
            [section]: enabled,
        },
    })),
    commandDeckTab: 'git',
    setCommandDeckTab: (tab: 'git' | 'docker' | 'ssh') => set({ commandDeckTab: tab }),
    haruSuggestionsEnabled: true,
    setHaruSuggestionsEnabled: (flag: boolean) => set({ haruSuggestionsEnabled: flag }),
    commandBlocksEnabled: true,
    setCommandBlocksEnabled: (flag: boolean) => set({ commandBlocksEnabled: flag }),
    terminalAgentEnabled: false,
    setTerminalAgentEnabled: (flag: boolean) => set({ terminalAgentEnabled: flag }),
    customCommands: [],
    loadCustomCommands: async () => {
        // Local only - no cloud sync needed for HARU
    },
    addCustomCommand: async (cmd: CustomCommand) => {
        set(s => ({ customCommands: [...s.customCommands, cmd] }));
    },
    updateCustomCommand: async (id: string, partial: Partial<CustomCommand>) => {
        set(s => ({
            customCommands: s.customCommands.map(c => c.id === id ? { ...c, ...partial } : c),
        }));
    },
    removeCustomCommand: async (id: string) => {
        set(s => ({ customCommands: s.customCommands.filter(c => c.id !== id) }));
    },
    activeTask: null,
    setActiveTask: (task: TerminalSlice['activeTask']) => set({ activeTask: task }),
    activeExecutionPlan: null,
    setActiveExecutionPlan: (plan: ActiveExecutionPlan | null) => set({ activeExecutionPlan: plan }),
    activeExecutionContext: null,
    setActiveExecutionContext: (context: Record<string, unknown> | null) => set({ activeExecutionContext: context }),
    diagnosticsList: [],
    setDiagnosticsList: (diagnostics: TerminalDiagnostic[]) => set({ diagnosticsList: diagnostics }),
    isAgentAborted: false,
    setAgentAborted: (flag: boolean) => set({ isAgentAborted: flag }),
    activeAgentCommandId: null,
    setActiveAgentCommandId: (id: number | null) => set({ activeAgentCommandId: id }),
    speedMode: 'standard',
    setSpeedMode: (mode: 'standard' | 'fast') => set({ speedMode: mode }),
    activeSshHostId: null,
    sshConnectionStatus: 'disconnected',
    remoteCwd: '/',
    // -- SSH pool / SFTP: NOT WIRED UP ------------------------------------
    // Audit finding, re-verified: `ssh_pool_connect`, `ssh_pool_disconnect`,
    // `sftp_list_directory`, `sftp_read_file`, `sftp_write_file` and
    // `ssh_pool_run_command` are invoked here but no such Tauri command is
    // registered in `backend/src/lib.rs` (and the capability file grants no
    // shell/SSH permission either), so every call could only ever reject with
    // "command not found".
    //
    // The backend half cannot be added from here: there is no SSH client crate
    // in `backend/Cargo.toml`, and that file is not this feature's to change.
    // What is done instead is removing the phantom invokes - the six entry
    // points now fail immediately, deterministically, and with a message that
    // says the feature is absent, so no code path reaches a Tauri command that
    // does not exist, and none of them can leave the store claiming a
    // connection it never made.
    //
    // The signatures stay because `TerminalSlice` (store/types.ts) declares
    // them, and two store test fixtures construct a slice with them. Deleting
    // the slice members, the six type declarations and the two fixtures is a
    // one-line follow-up in files this feature does not own.
    sshPoolConnect: async (_hostId: string, host: string) => {
        get().addNotification(`SSH is not available in this build — ${host} was not contacted`, 'error');
        throw new Error(SSH_UNAVAILABLE);
    },
    sshPoolDisconnect: async (_hostId: string) => {
        // Nothing can be connected, so a disconnect is a no-op that keeps the
        // state truthful rather than a call to a command that does not exist.
        set({ activeSshHostId: null, sshConnectionStatus: 'disconnected', remoteCwd: '/' });
    },
    sftpListDirectory: async (_path: string): Promise<never[]> => {
        get().addNotification('SFTP is not available in this build', 'error');
        throw new Error(SSH_UNAVAILABLE);
    },
    sftpReadFile: async (_path: string): Promise<string> => {
        get().addNotification('SFTP is not available in this build', 'error');
        throw new Error(SSH_UNAVAILABLE);
    },
    sftpWriteFile: async (_path: string, _content: string): Promise<void> => {
        get().addNotification('SFTP is not available in this build', 'error');
        throw new Error(SSH_UNAVAILABLE);
    },
    sshPoolRunCommand: async (_command: string): Promise<{ stdout: string; stderr: string; exit_code: number }> => {
        get().addNotification('SSH is not available in this build', 'error');
        throw new Error(SSH_UNAVAILABLE);
    },

    // ── Terminal tab management ────────────────────────────────────────────
    terminalTabs: [],
    activeTerminalTabId: null,
    activeTerminalPtyId: null,

    createTerminalTab: async (cwd?: string, title?: string, shell?: string) => {
        const dir = cwd || get().currentDir || '.';

        // A logical terminal is identified by the CALL's arguments, not by the
        // derived tab name (which depends on `terminalTabs.length` and therefore
        // changes between two calls in the same tick). Two calls with the same
        // triple asked for the SAME terminal, so the second joins the first
        // instead of appending a duplicate tab. Every extra tab mounts a
        // TerminalInstance and burns a user-PTY quota slot, which is what made
        // the duplicated PTYs eventually fail to start at all. The key is
        // dropped as soon as the call settles, so two deliberate actions from
        // the user (a later task, a second click) still get their own tab.
        const key = `${dir}\u0000${title ?? ''}\u0000${shell ?? ''}`;
        const inFlight = _pendingTerminalTabs.get(key);
        if (inFlight) return inFlight;

        const created = (async () => {
            const existing = get().terminalTabs;
            if (existing.length >= MAX_TERMINAL_TABS) {
                try {
                    get().addNotification(
                        `Terminal limit reached - max ${MAX_TERMINAL_TABS} terminals. Close one to open another.`,
                        'info',
                    );
                } catch { /* standalone stores without notifications */ }
                return;
            }
            // Computed from the CURRENT list inside the synchronous part of the
            // create, so two different tabs created in the same tick still get
            // distinct minimal numbers instead of both seeing the old length.
            const name = title || nextTerminalTitle(existing);
            const id = `term-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
            const now = Date.now();

            const tab: TerminalTab = {
                id,
                title: name,
                cwd: dir,
                shell,
                created_at: now,
                last_active: now,
            };

            // The store write happens SYNCHRONOUSLY, before the first `await`:
            // the function is async, so anything after an await would land a
            // render later than the panel needs, and two `createTerminalTab`
            // calls in the same tick would both see an empty list. The
            // reservation below already collapses same-tick duplicates; the
            // `existing` guard covers the window after the reservation is
            // released but before the tab is gone, so a tab can never be
            // appended twice.
            if (!existing.some((t) => t.id === id)) {
                set((s) => ({
                    terminalTabs: [...s.terminalTabs, tab],
                    activeTerminalTabId: id,
                    terminalVisible: true,
                }));
            }

            // The project root owns the record (it is the database key AND the
            // scope the restore reads), the tab's own directory is the data
            // stored inside it - see `features/terminal/sessionPersistence.ts`.
            const projectDir = get().currentDir || dir;

            try {
                await saveTerminalSession(serializeTerminalSession(tab, projectDir));
            } catch (e) {
                console.error('Failed to persist terminal record:', e);
            }
            // Legacy row, kept in step so a tab created by an older build (and
            // the pre-existing restore path) is not orphaned. The record above
            // is the authoritative one - it is cwd-aware, this one is not.
            try {
                await saveSessionMeta(dir, {
                    id,
                    cwd: dir,
                    title: name,
                    shell,
                    tab_type: 'terminal',
                    cols: 80,
                    rows: 24,
                    created_at: now,
                    last_active: now,
                });
            } catch (e) {
                console.error('Failed to persist terminal tab:', e);
            }
        })();

        _pendingTerminalTabs.set(key, created);
        try {
            await created;
        } finally {
            if (_pendingTerminalTabs.get(key) === created) _pendingTerminalTabs.delete(key);
        }
    },

    closeTerminalTab: async (id: string) => {
        const { terminalTabs, activeTerminalTabId, currentDir } = get();
        const idx = terminalTabs.findIndex(t => t.id === id);
        if (idx === -1) return;

        const newTabs = terminalTabs.filter(t => t.id !== id);
        let newActiveId = activeTerminalTabId;

        if (activeTerminalTabId === id) {
            if (newTabs.length > 0) {
                const nextIdx = Math.min(idx, newTabs.length - 1);
                newActiveId = newTabs[nextIdx].id;
            } else {
                newActiveId = null;
            }
        }

        set({ terminalTabs: newTabs, activeTerminalTabId: newActiveId });
        // Kill the live PTY (whole process tree via the backend), cancel its
        // pending session writes and drop every per-tab record, so nothing
        // for this tab can fire, replay or resurrect after the close.
        _forgetTerminalTabState(id);

        if (newTabs.length === 0) {
            set({ terminalVisible: false });
        }

        // Both stores: the cwd-aware record and the legacy row. A record left
        // behind here would come back as a phantom tab on the next launch.
        try {
            if (currentDir) await deleteTerminalSession(currentDir, id);
        } catch (e) {
            console.error('Failed to delete persisted terminal record:', e);
        }
        try {
            if (currentDir) await deleteSession(currentDir, id);
        } catch (e) {
            console.error('Failed to delete persisted terminal tab:', e);
        }
    },

    setActiveTerminalTab: (id: string) => {
        const tabs = get().terminalTabs;
        const tab = tabs.find(t => t.id === id);
        if (!tab) return;

        set({
            activeTerminalTabId: id,
            terminalTabs: tabs.map(t =>
                t.id === id ? { ...t, last_active: Date.now() } : t
            ),
        });
        persistTerminalTab(id);
    },

    renameTerminalTab: async (id: string, title: string) => {
        const { terminalTabs, currentDir } = get();
        const tabs = terminalTabs.map(t => t.id === id ? { ...t, title } : t);
        set({ terminalTabs: tabs });

        const tab = tabs.find(t => t.id === id);
        if (!tab) return;
        // Both rows again. The previous implementation dropped `shell` here, so
        // a renamed terminal came back on the next launch with the default
        // shell instead of the profile it was actually running.
        try {
            if (currentDir) {
                await saveTerminalSession(serializeTerminalSession(tab, currentDir));
            }
        } catch (e) {
            console.error('Failed to persist terminal record rename:', e);
        }
        if (currentDir) {
            try {
                await saveSessionMeta(currentDir, {
                    id: tab.id,
                    cwd: tab.cwd,
                    title,
                    shell: tab.shell,
                    tab_type: 'terminal',
                    cols: 80,
                    rows: 24,
                    created_at: tab.created_at,
                    last_active: tab.last_active,
                });
            } catch (e) {
                console.error('Failed to persist terminal tab rename:', e);
            }
        }
    },

    /**
     * Bring back at most one terminal of a project - the last active one.
     * Every other persisted record is pruned (dead cwd, stale, or over the
     * cap) and deleted, so boot never resurrects a fan-out of shells.
     *
     * What comes back: tab identity, title, shell profile, working directory,
     * geometry, and the scrollback snapshot written on unload.
     * What does not: the process. Every restored tab gets a FRESH PTY started in
     * the recorded directory, and the tab is marked as restored so the pane can
     * say so out loud instead of implying the old shell is still there.
     *
     * Records written by a build that predates the cwd-aware record are read
     * through the legacy path so upgrading does not lose open terminals.
     */
    restoreTerminalTabs: async (projectPath: string) => {
        const restored: RestoredTerminalSession[] = [];
        try {
            const records = await loadTerminalSessions(projectPath);
            for (const record of records ?? []) {
                const session = deserializeTerminalSession(record, projectPath);
                if (session) restored.push(session);
            }
        } catch (e) {
            console.debug('No terminal records for restore:', e);
        }

        if (restored.length === 0) {
            // Compatibility read: a project whose terminals were only ever
            // written by the old (cwd-keyed) store.
            try {
                const metas = await loadPersistedSessions(projectPath);
                for (const m of (metas ?? []).filter(m => m.tab_type === 'terminal')) {
                    const session = deserializeTerminalSession(
                        { ...m, project_dir: projectPath, cwd_exists: true },
                        projectPath,
                    );
                    if (session) restored.push(session);
                }
            } catch (e) {
                console.error('Failed to restore terminal tabs:', e);
                return;
            }
        }

        if (restored.length === 0) return;

        const currentTabs = get().terminalTabs;
        const existingIds = new Set(currentTabs.map(t => t.id));
        const fresh = restored.filter(r => !existingIds.has(r.tab.id));

        // Boot restore is capped at ONE tab (the last active). Tabs already
        // open in this project count toward that cap; every other persisted
        // record - over-cap, dead (cwd gone) or stale - is pruned from
        // storage so it cannot resurrect on a later launch either.
        const normDir = (p: string) => p.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
        const root = normDir(projectPath);
        const existingInProject = currentTabs.filter((t) => {
            const cwd = normDir(t.cwd || '');
            return cwd === root || cwd.startsWith(`${root}/`);
        }).length;
        const limit = Math.max(0, MAX_RESTORED_TERMINAL_TABS - existingInProject);
        const { keep, prune } = selectRestoredTerminalSessions(fresh, {
            preferredActiveId: get().activeTerminalTabId,
            limit,
        });

        const keepIds = new Set(keep.map(r => r.tab.id));
        const pruneIds = [...new Set(prune.map(r => r.tab.id))]
            .filter(id => !keepIds.has(id) && !existingIds.has(id));
        if (pruneIds.length > 0) {
            await Promise.all(pruneIds.map(async (id) => {
                _forgetTerminalTabState(id);
                try { await deleteTerminalSession(projectPath, id); } catch { /* already gone */ }
                try { await deleteSession(projectPath, id); } catch { /* already gone */ }
            }));
        }

        if (keep.length === 0) return;

        // Remember the recorded geometry before the tabs exist: TerminalInstance
        // reads it on mount to size the new PTY like the old one.
        for (const session of keep) rememberRestoredGeometry(session.tab.id, session.geometry);
        // Marked BEFORE the store write, because that write is what re-renders
        // the panel which reads the flag.
        markRestored(keep.map(r => r.tab.id));

        const activeId = get().activeTerminalTabId;
        set({
            terminalTabs: [...currentTabs, ...keep.map(r => r.tab)],
            activeTerminalTabId:
                activeId && currentTabs.some(t => t.id === activeId) ? activeId : keep[0].tab.id,
        });
    },

    clearAllTerminalTabs: async () => {
        // Kills every PTY tree, cancels pending writes, deletes persisted
        // records and collapses split panes - unlike a bare state reset,
        // which would strand live shells with no tab owning them.
        await closeAllTerminalTabs();
    },

    // ── Terminal settings & search ─────────────────────────────────────────
    terminalSettings: {
        font_size: 14,
        font_family: "'JetBrains Mono', 'Cascadia Code', monospace",
        cursor_style: 'bar',
        scrollback_lines: 5000,
        shell: null,
        copy_on_select: false,
    },
    setTerminalSettings: (partial) => set((s) => ({
        terminalSettings: { ...s.terminalSettings, ...partial },
    })),
    terminalSearch: {
        query: '',
        results: [],
        currentMatch: -1,
        visible: false,
    },
    setTerminalSearch: (partial) => set((s) => ({
        terminalSearch: { ...s.terminalSearch, ...partial },
    })),
    terminalSessionIds: [],
    setTerminalSessionIds: (ids) => set({ terminalSessionIds: ids }),

    // -- Terminal split panes & shell profiles -----------------------------
    // The LAYOUT (which panes, which direction, what size) is the tree in
    // `features/terminal/splitLayout.ts`, owned by the module-level helpers
    // above; this slice owns the pane RECORDS (`terminalSplitPanes`) and the
    // persisted pane COUNT (`terminalSplitPref`). Every action below updates
    // both, because a record without a leaf renders nothing and a leaf without
    // a record cannot show its shell.
    //
    // `terminalSplitPref` stays the name the persist config in store/index.ts
    // already stores (a plain count), so there is nothing to migrate.
    terminalSplitPanes: [],
    terminalSplitPref: 1,
    lastShellsByProject: {},
    addTerminalSplitColumn: (shell?: string) => {
        if (paneCount(_splitLayout) >= MAX_TERMINAL_PANES) {
            get().addNotification(`Split limit reached - max ${MAX_TERMINAL_PANES} terminal panes`, 'info');
            return;
        }
        const id = _appendPaneRecord(shell);
        _setSplitLayout(_appendRight(_splitLayout, id));
    },
    closeTerminalSplitPane: (id: string) => {
        if (id === PRIMARY_PANE_ID) return;
        const next = closeLayoutPane(_splitLayout, id);
        if (next === _splitLayout) return;
        _removePaneRecord(id);
        if (!collectPanes(next).includes(_focusedSplitPane)) {
            _focusedSplitPane = PRIMARY_PANE_ID;
        }
        _setSplitLayout(next);
    },
    closeAllTerminalSplitPanes: () => {
        set({ terminalSplitPanes: [], terminalSplitPref: 1 });
        _focusedSplitPane = PRIMARY_PANE_ID;
        _setSplitLayout(layoutLeaf(PRIMARY_PANE_ID));
    },
    setTerminalSplitPref: (count: number) => {
        const clamped = Math.max(1, Math.min(MAX_TERMINAL_PANES, Math.round(count) || 1));
        set({ terminalSplitPref: clamped });
        _setSplitPaneCount(clamped);
    },
    setLastShellForProject: (projectPath: string, shell: string) => {
        if (!projectPath || !shell) return;
        set((s) => ({ lastShellsByProject: { ...s.lastShellsByProject, [projectPath]: shell } }));
    },
        };
};

// -- Restored-terminal geometry -----------------------------------------------
// The recorded rows/cols belong to the restored PTY, and `TerminalTab` has no
// field for them (store/types.ts is not this feature's to change), so they are
// parked here for TerminalInstance to pick up on mount. Cleared once read so a
// later re-split of the same tab does not inherit a stale size.

const _restoredGeometry = new Map<string, RestoredGeometry>();

function rememberRestoredGeometry(tabId: string, geometry: RestoredGeometry): void {
    _restoredGeometry.set(tabId, geometry);
}

/** Consume the recorded geometry for a restored tab (one-shot). */
export function takeRestoredGeometry(tabId: string): RestoredGeometry | null {
    const geometry = _restoredGeometry.get(tabId);
    if (!geometry) return null;
    _restoredGeometry.delete(tabId);
    return geometry;
}

/** Test seam. */
export function _resetRestoredGeometry(): void {
    _restoredGeometry.clear();
}

// -- Staged terminal environment ---------------------------------------------
//
// A task can carry its own environment (`features/terminal/envProfiles.ts`),
// and `TerminalTab` has no field for it either, so it is parked the same way
// the restored geometry is: staged under the tab id, read ONCE by
// TerminalInstance when it spawns the shell, then dropped. One-shot matters -
// a retry re-creates the PTY, and the shell it starts must come up with the
// same environment as the first attempt, not without it.

const _stagedEnv = new Map<string, string[]>();

/** Stage `KEY=VALUE` overrides for the shell a tab is about to spawn. */
export function stageTerminalEnv(tabId: string, env: string[]): void {
    const clean = env.filter((entry) => typeof entry === 'string' && entry.includes('='));
    if (!tabId || clean.length === 0) return;
    _stagedEnv.set(tabId, clean);
}

/** Consume the staged environment for a tab (one-shot). */
export function takeTerminalEnv(tabId: string): string[] | undefined {
    const env = _stagedEnv.get(tabId);
    if (!env) return undefined;
    _stagedEnv.delete(tabId);
    return env;
}

/** Test seam. */
export function _resetStagedEnv(): void {
    _stagedEnv.clear();
}

// -- Live session persistence (OSC 7 cwd, geometry) --------------------------

/** Debounced per tab so a `cd` storm is one database write. */
const _sessionWriteTimers = new Map<string, ReturnType<typeof setTimeout>>();
const SESSION_WRITE_DEBOUNCE_MS = 400;

function _flushSessionWrite(projectDir: string, id: string): void {
    if (!projectDir || !id) return;
    const tab = _storeApi?.getState().terminalTabs.find(t => t.id === id);
    if (!tab) return;
    const geometry = _lastGeometry.get(id);
    saveTerminalSession(serializeTerminalSession(tab, projectDir, geometry)).catch((e) => {
        console.debug('terminal record write failed:', e);
    });
}

function _scheduleSessionWrite(projectDir: string, id: string): void {
    const key = `${projectDir}\u0000${id}`;
    const existing = _sessionWriteTimers.get(key);
    if (existing) clearTimeout(existing);
    _sessionWriteTimers.set(key, setTimeout(() => {
        _sessionWriteTimers.delete(key);
        _flushSessionWrite(projectDir, id);
    }, SESSION_WRITE_DEBOUNCE_MS));
}

/**
 * The project root that owns every terminal record in this store.
 *
 * Deliberately NOT a tab's own directory: the record table is keyed by
 * `project_dir` and the database that holds it is the project's, so a terminal
 * that has `cd`-ed into a subdirectory must still be written under the project
 * root or the restore would not find it.
 */
function _projectDirFor(): string {
    return _storeApi?.getState().currentDir || '';
}

/**
 * Record the shell's live working directory (OSC 7) on the terminal's record.
 *
 * This is what makes "restore where I left it" true: without it a terminal that
 * `cd`s into a subdirectory comes back at the project root. The in-memory tab
 * moves too, so the tab strip's directory badge agrees with the shell.
 */
export function persistTerminalTabCwd(id: string, cwd: string): void {
    const store = _storeApi?.getState();
    if (!store || !cwd) return;
    const tab = store.terminalTabs.find(t => t.id === id);
    if (!tab || tab.cwd === cwd) return;
    // Written through the store seam rather than the slice's own `set`: this
    // function is module-level (it is called from TerminalInstance's OSC 7
    // listener, outside any action), so it has no closure over `set`.
    _storeApi?.setState((s: HaruStore) => ({
        terminalTabs: s.terminalTabs.map(t => (t.id === id ? { ...t, cwd } : t)),
    }));
    const projectDir = store.currentDir;
    if (!projectDir) return;
    // Cheap targeted write, then the debounced full record for geometry too.
    touchTerminalSessionCwd(projectDir, id, cwd).catch((e) => {
        console.debug('terminal cwd write failed:', e);
        _scheduleSessionWrite(projectDir, id);
    });
    _scheduleSessionWrite(projectDir, id);
}

const _lastGeometry = new Map<string, RestoredGeometry>();

/** Record a pane's size so the restored shell is the right shape immediately. */
export function persistTerminalTabGeometry(id: string, rows: number, cols: number): void {
    if (!rows || !cols) return;
    const previous = _lastGeometry.get(id);
    if (previous && previous.rows === rows && previous.cols === cols) return;
    _lastGeometry.set(id, { rows, cols });
    _scheduleSessionWrite(_projectDirFor(), id);
}

/** Rewrite a tab's whole record (used on tab activation / rename). */
export function persistTerminalTab(id: string): void {
    const projectDir = _projectDirFor();
    if (projectDir) _flushSessionWrite(projectDir, id);
}

/** Hard cap on simultaneously visible terminal split panes (incl. primary). */
export const MAX_TERMINAL_SPLIT_COLUMNS = MAX_TERMINAL_PANES;
