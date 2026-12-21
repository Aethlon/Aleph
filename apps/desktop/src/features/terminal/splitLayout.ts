// Terminal split-pane LAYOUT TREE - the pure model behind TerminalSplitView.
//
// A split is a binary tree, not a list of columns:
//
//   leaf  ? one pane (the primary pane, or a secondary split shell)
//   split ? a group of children laid out along `direction`
//            'row' = side by side  (split RIGHT - a column of panes)
//            'col' = stacked       (split DOWN - a row of panes)
//
// Every function here is pure: `(tree, args) => tree`. No React, no store, no
// Tauri. TerminalSplitView owns the drag interaction and hands the tree to
// react-resizable-panels (`defaultLayout` + `onLayoutChanged`); this module owns
// the shape, the invariants and the serialisation.
//
// Invariants (enforced by every mutator, so a malformed tree cannot be built):
//   * the root is never `null`; a tree always has = 1 leaf
//   * a `split` node has = 2 children and a `sizes` entry per child
//   * `sizes` are percentages that sum to 100 (within 1e-6)
//   * every pane id appears at most once
//   * the primary pane cannot be closed
//
// The tree is serialised to localStorage so a split layout survives a reload.
// `store/index.ts`'s persist partialize only persists the legacy column COUNT
// (`terminalSplitPref`), so the tree - directions, nesting and sizes - is
// mirrored here instead; terminalStore reconciles the two on mount.

/** Pane id of the primary pane (the one that owns the tab strip). */
export const PRIMARY_PANE_ID = 'primary';

/** Hard cap on simultaneously visible terminal panes (incl. the primary). */
export const MAX_TERMINAL_PANES = 4;

/** Smallest pane share, in percent, that a resize may leave a child with. */
const MIN_PANE_PERCENT = 8;

export type SplitDirection = 'row' | 'col';

export interface TerminalLeaf {
  kind: 'leaf';
  paneId: string;
}

export interface TerminalSplit {
  kind: 'split';
  direction: SplitDirection;
  /** Percent per child. Same length as `children`, sums to 100. */
  sizes: number[];
  children: TerminalNode[];
}

export type TerminalNode = TerminalLeaf | TerminalSplit;

// -- constructors ------------------------------------------------------------

export function leaf(paneId: string): TerminalLeaf {
  return { kind: 'leaf', paneId };
}

export function splitOf(
  direction: SplitDirection,
  children: TerminalNode[],
  sizes?: number[],
): TerminalSplit {
  const normalized = normalizeSizes(sizes ?? equalSizes(children.length), children.length);
  return { kind: 'split', direction, sizes: normalized, children };
}

function equalSizes(count: number): number[] {
  if (count <= 0) return [];
  return Array.from({ length: count }, () => 100 / count);
}

/**
 * Clamp, repair and re-normalise a `sizes` array to `count` positive entries
 * summing to 100. A bad array (wrong length, NaN, negatives) degrades to equal
 * shares rather than poisoning the group with an unsatisfiable layout.
 */
export function normalizeSizes(sizes: number[], count: number): number[] {
  if (count <= 0) return [];
  const usable =
    sizes.length === count && sizes.every((s) => Number.isFinite(s) && s > 0)
      ? sizes
      : equalSizes(count);
  const clamped = usable.map((s) => Math.max(MIN_PANE_PERCENT, s));
  const total = clamped.reduce((a, b) => a + b, 0);
  if (total <= 0) return equalSizes(count);
  const scaled = clamped.map((s) => (s / total) * 100);
  // Absorb the rounding residue into the largest child so the sum is exact.
  const drift = 100 - scaled.reduce((a, b) => a + b, 0);
  let largest = 0;
  for (let i = 1; i < scaled.length; i++) if (scaled[i] > scaled[largest]) largest = i;
  scaled[largest] += drift;
  return scaled;
}

// -- queries -----------------------------------------------------------------

/** Number of leaves (visible panes) in the tree. */
export function paneCount(node: TerminalNode): number {
  if (node.kind === 'leaf') return 1;
  return node.children.reduce((sum, child) => sum + paneCount(child), 0);
}

/** Pane ids in visual order (left-to-right, then top-to-bottom). */
export function collectPanes(node: TerminalNode): string[] {
  if (node.kind === 'leaf') return [node.paneId];
  return node.children.flatMap(collectPanes);
}

/** Every `split` group in the tree with its child-index path from the root. */
export function collectSplits(node: TerminalNode, path: number[] = []): Array<{ path: number[]; node: TerminalSplit }> {
  if (node.kind === 'leaf') return [];
  return [{ path, node }, ...node.children.flatMap((c, i) => collectSplits(c, [...path, i]))];
}

/** Index path to the leaf holding `paneId`, or null when it is not present. */
export function findPanePath(node: TerminalNode, paneId: string, path: number[] = []): number[] | null {
  if (node.kind === 'leaf') return node.paneId === paneId ? path : null;
  for (let i = 0; i < node.children.length; i++) {
    const found = findPanePath(node.children[i], paneId, [...path, i]);
    if (found) return found;
  }
  return null;
}

export function hasPane(node: TerminalNode, paneId: string): boolean {
  return findPanePath(node, paneId) !== null;
}

/** The leaf for `paneId`, or null. */
export function getPane(node: TerminalNode, paneId: string): TerminalLeaf | null {
  if (node.kind === 'leaf') return node.paneId === paneId ? node : null;
  for (const child of node.children) {
    const found = getPane(child, paneId);
    if (found) return found;
  }
  return null;
}

/** The group that directly contains `paneId`, or null for the root leaf. */
export function findParentSplit(
  node: TerminalNode,
  paneId: string,
): { parent: TerminalSplit; index: number } | null {
  if (node.kind === 'leaf') return null;
  for (let i = 0; i < node.children.length; i++) {
    const child = node.children[i];
    if (child.kind === 'leaf' && child.paneId === paneId) return { parent: node, index: i };
    const deeper = findParentSplit(child, paneId);
    if (deeper) return deeper;
  }
  return null;
}

// -- mutations ---------------------------------------------------------------

/**
 * Insert a new pane immediately after `targetPaneId` along `direction`.
 *
 * When an ancestor group already runs along `direction` the new pane joins that
 * group (so repeated "split right" builds one row instead of a nest of 1-deep
 * groups); otherwise a new group is created around the target leaf. This is
 * the same rule VS Code / Zed use, and it keeps the tree shallow.
 *
 * No-ops (returning the input tree by identity) when the target is unknown, the
 * new pane id is already present, or the pane cap would be exceeded.
 */
export function splitPane(
  node: TerminalNode,
  targetPaneId: string,
  direction: SplitDirection,
  newPaneId: string,
): TerminalNode {
  if (!targetPaneId || !newPaneId) return node;
  if (targetPaneId === newPaneId) return node;
  if (hasPane(node, newPaneId)) return node;
  if (findPanePath(node, targetPaneId) === null) return node;
  if (paneCount(node) >= MAX_TERMINAL_PANES) return node;

  const host = findAncestorSplitWithDirection(node, targetPaneId, direction);
  if (host) {
    return mapAtPath(node, host.path, (current) => {
      const group = current as TerminalSplit;
      const at = host.index + 1;
      const children = [...group.children];
      children.splice(at, 0, leaf(newPaneId));
      // Split the host's existing share in half between the target and the
      // newcomer so the rest of the layout does not jump.
      const sizes = [...group.sizes];
      const half = sizes[host.index] / 2;
      sizes.splice(at, 0, half);
      sizes[host.index] = half;
      return { ...group, children, sizes: normalizeSizes(sizes, children.length) };
    });
  }

  return mapAtPath(node, findPanePath(node, targetPaneId)!, (target) => ({
    kind: 'split' as const,
    direction,
    sizes: [50, 50],
    children: [target, leaf(newPaneId)],
  }));
}

function findAncestorSplitWithDirection(
  node: TerminalNode,
  paneId: string,
  direction: SplitDirection,
  path: number[] = [],
): { path: number[]; index: number } | null {
  if (node.kind === 'leaf') return null;
  for (let i = 0; i < node.children.length; i++) {
    const child = node.children[i];
    if (child.kind === 'leaf' && child.paneId === paneId) {
      return node.direction === direction ? { path, index: i } : null;
    }
    const deeper = findAncestorSplitWithDirection(child, paneId, direction, [...path, i]);
    if (deeper) return deeper;
  }
  return null;
}

/**
 * Remove a pane. A group left with one child collapses into that child, and the
 * survivors are rebalanced so they still fill the group.
 *
 * The primary pane is not closable - a terminal dock always keeps one pane.
 */
export function closePane(node: TerminalNode, paneId: string): TerminalNode {
  if (paneId === PRIMARY_PANE_ID) return node;
  const path = findPanePath(node, paneId);
  if (path === null) return node;
  if (paneCount(node) <= 1) return node;

  return collapseAtPath(mapAtPath(node, path, () => null as unknown as TerminalNode)) ?? node;
}

/** Replace the node at `path`, recursing through the tree. */
function mapAtPath(
  node: TerminalNode,
  path: number[],
  fn: (current: TerminalNode) => TerminalNode,
): TerminalNode {
  if (path.length === 0) return fn(node);
  const [head, ...rest] = path;
  if (node.kind === 'leaf' || head >= node.children.length) return node;
  const children = [...node.children];
  children[head] = mapAtPath(children[head], rest, fn);
  return { ...node, children };
}

/** Drop groups that fell below two children (null placeholders included). */
function collapseAtPath(node: TerminalNode | null): TerminalNode | null {
  if (node === null) return null;
  if (node.kind === 'leaf') return node;
  const children: TerminalNode[] = [];
  const sizes: number[] = [];
  node.children.forEach((child, i) => {
    const collapsed = collapseAtPath(child);
    if (collapsed === null) return;
    children.push(collapsed);
    sizes.push(node.sizes[i] ?? 100 / node.children.length);
  });
  if (children.length === 0) return { kind: 'leaf', paneId: PRIMARY_PANE_ID };
  if (children.length === 1) return children[0];
  return { ...node, sizes: normalizeSizes(sizes, children.length), children };
}

/**
 * Store the sizes a resize produced on the group at `path` — the group's OWN
 * path from the root, which is exactly what `TerminalSplitView` passes from
 * `onLayoutChanged`. An empty path therefore addresses the root group.
 *
 * Only the addressed group changes. Ancestors keep their shares, because a drag
 * on a seam inside a nested group must not also resize the group above it, and
 * no-ops for an unknown path, a leaf, or a `sizes` array that does not match the
 * addressed group's child count (react-resizable-panels reports a record keyed
 * by pane id — see `sizesToLayout` in TerminalSplitView for the conversion).
 *
 * A no-op returns the input tree BY IDENTITY, not an equal copy: the store
 * short-circuits on `next === _splitLayout`, so a rebuilt-but-identical tree
 * would still re-render every live xterm and re-persist the layout.
 */
export function setSizesAtPath(node: TerminalNode, path: number[], sizes: number[]): TerminalNode {
  if (node.kind === 'leaf') return node;

  if (path.length === 0) {
    if (sizes.length !== node.children.length) return node;
    if (!sizes.every((s) => Number.isFinite(s) && s > 0)) return node;
    const normalized = normalizeSizes(sizes, node.children.length);
    if (sameSizes(normalized, node.sizes)) return node;
    return { ...node, sizes: normalized };
  }

  const [head, ...rest] = path;
  if (head < 0 || head >= node.children.length) return node;
  const child = setSizesAtPath(node.children[head], rest, sizes);
  if (child === node.children[head]) return node;
  const children = [...node.children];
  children[head] = child;
  return { ...node, children };
}

function sameSizes(a: number[], b: number[]): boolean {
  if (a.length !== b.length) return false;
  return a.every((s, i) => s === b[i]);
}

/** Equal shares for every group in the tree. */
export function rebalance(node: TerminalNode): TerminalNode {
  if (node.kind === 'leaf') return node;
  return {
    ...node,
    sizes: equalSizes(node.children.length),
    children: node.children.map(rebalance),
  };
}

/**
 * The path of the `split` group that DIRECTLY contains `paneId`, or null when
 * the pane is the root leaf (so it belongs to no group at all).
 *
 * This is what "even out the panes" acts on: the group the user is looking at,
 * not the whole tree. Equalising the root group of a nested layout would resize
 * panes the user never touched and leave the group they were actually staring
 * at lopsided.
 */
export function groupPathForPane(node: TerminalNode, paneId: string, path: number[] = []): number[] | null {
  if (node.kind === 'leaf') return null;
  for (let i = 0; i < node.children.length; i++) {
    const child = node.children[i];
    if (child.kind === 'leaf') {
      if (child.paneId === paneId) return path;
      continue;
    }
    const deeper = groupPathForPane(child, paneId, [...path, i]);
    if (deeper) return deeper;
  }
  return null;
}

/**
 * Give every child of the group containing `paneId` an equal share - the
 * "Even out the panes" action.
 *
 * Only that one group changes: a nested layout keeps its outer proportions, so
 * the panes the user arranged stay where they put them. Falls back to a whole
 * tree rebalance when the pane is the root leaf (there is no group to act on,
 * and a single-pane dock has nothing to even out).
 */
export function evenOutGroup(node: TerminalNode, paneId: string): TerminalNode {
  const path = groupPathForPane(node, paneId);
  if (path === null) {
    // The root leaf: every other group still gets equalised, so the action is
    // never a silent no-op on a layout the user can see.
    return rebalance(node);
  }
  return setSizesAtPath(node, path, equalSizes(childCountAt(node, path)));
}

/** Number of children of the group at `path`, or 0 when the path is not a group. */
function childCountAt(node: TerminalNode, path: number[]): number {
  let current: TerminalNode = node;
  for (const index of path) {
    if (current.kind === 'leaf' || index < 0 || index >= current.children.length) return 0;
    current = current.children[index];
  }
  return current.kind === 'split' ? current.children.length : 0;
}

/**
 * Reconcile the tree with the set of secondary panes that actually exist,
 * dropping leaves the store no longer knows about and collapsing the holes they
 * leave. The primary pane always survives.
 */
export function normalizeLayout(node: TerminalNode, allowedSecondaryIds: Iterable<string>): TerminalNode {
  const allowed = new Set(allowedSecondaryIds);
  const prune = (current: TerminalNode): TerminalNode | null => {
    if (current.kind === 'leaf') {
      if (current.paneId === PRIMARY_PANE_ID) return current;
      return allowed.has(current.paneId) ? current : null;
    }
    const children: TerminalNode[] = [];
    const sizes: number[] = [];
    current.children.forEach((child, i) => {
      const pruned = prune(child);
      if (pruned === null) return;
      children.push(pruned);
      sizes.push(current.sizes[i] ?? 100 / current.children.length);
    });
    if (children.length === 0) return null;
    if (children.length === 1) return children[0];
    return { ...current, sizes: normalizeSizes(sizes, children.length), children };
  };
  const next = prune(node);
  return next ?? leaf(PRIMARY_PANE_ID);
}

/** Validate an arbitrary parsed value into a tree, or null when unusable. */
export function coerceNode(value: unknown): TerminalNode | null {
  if (!value || typeof value !== 'object') return null;
  const raw = value as Partial<TerminalSplit> & Partial<TerminalLeaf>;
  if (raw.kind === 'leaf') {
    return typeof raw.paneId === 'string' && raw.paneId ? { kind: 'leaf', paneId: raw.paneId } : null;
  }
  if (raw.kind !== 'split' || !Array.isArray(raw.children)) return null;
  const children: TerminalNode[] = [];
  for (const child of raw.children) {
    const coerced = coerceNode(child);
    if (!coerced) return null;
    children.push(coerced);
  }
  if (children.length < 2) return null;
  const direction: SplitDirection = raw.direction === 'col' ? 'col' : 'row';
  const sizes = Array.isArray(raw.sizes) ? raw.sizes.filter((s) => typeof s === 'number') : [];
  const tree: TerminalSplit = { kind: 'split', direction, sizes: normalizeSizes(sizes, children.length), children };
  // A duplicated pane id would break focus and close, so reject the whole tree.
  const ids = collectPanes(tree);
  return new Set(ids).size === ids.length ? tree : null;
}

// -- persistence -------------------------------------------------------------

const LAYOUT_KEY = 'haru:terminal-split-layout';
const LAYOUT_VERSION = 1;

interface StoredLayout {
  version: number;
  tree: TerminalNode;
}

/**
 * Mirror the tree to localStorage. The dock's own `haru:*` keys are the
 * terminal feature's persistence channel (the terminal already stores scrollback
 * and PTY ids this way), so the split layout uses it too rather than adding a
 * new global.
 */
export function saveLayout(tree: TerminalNode): void {
  try {
    const payload: StoredLayout = { version: LAYOUT_VERSION, tree };
    localStorage.setItem(LAYOUT_KEY, JSON.stringify(payload));
  } catch {
    // Quota or private-mode failure: the layout is still correct in memory.
  }
}

/**
 * Read the persisted tree back, dropping any leaf the store no longer has.
 * Returns a bare primary leaf when nothing usable was stored.
 */
export function loadLayout(allowedSecondaryIds: Iterable<string>): TerminalNode {
  const fallback = leaf(PRIMARY_PANE_ID);
  let raw: string | null = null;
  try {
    raw = localStorage.getItem(LAYOUT_KEY);
  } catch {
    return fallback;
  }
  if (!raw) return fallback;
  try {
    const parsed = JSON.parse(raw) as Partial<StoredLayout>;
    if (parsed?.version !== LAYOUT_VERSION) return fallback;
    const tree = coerceNode(parsed.tree);
    if (!tree) return fallback;
    return normalizeLayout(tree, allowedSecondaryIds);
  } catch {
    return fallback;
  }
}

/** Forget the persisted layout (used when the dock returns to a single pane). */
export function clearStoredLayout(): void {
  try {
    localStorage.removeItem(LAYOUT_KEY);
  } catch {
    // ignore
  }
}
