// Call / type hierarchy, as a tree.
//
// A hierarchy is not a document symbol tree: its nodes are discovered by asking
// the server one level at a time, and the answer to "who calls this" is a set of
// items that each need their own question before they have children. So the
// model is a node LIST with an explicit state per node, keyed by node identity -
// which is also what makes a level request addressable and a stale answer
// droppable.
//
// The reason this is a module and not a hook is the interesting part: the hang.
// `incomingCalls` on a recursive function answers with the function itself, and
// every level below that is one more request. A naive expander therefore asks
// forever, or asks until the server gives up. Two guards, both here:
//
//   1. A PATH-SCOPED KEY SET. `childNodes` is handed the whole chain of keys from
//      the root to the node being expanded, and a child whose key is already on
//      that chain comes back `recursive` - drawn, jumpable, and deliberately
//      without an expander. Mutual recursion (A calls B calls A) closes the same
//      way, because the guard is scoped to the path rather than to a global seen
//      set: a symbol that legitimately appears in two unrelated branches is
//      still expandable in each of them.
//   2. A DEPTH CAP. Breadth is unbounded in real code, so the cap is on how far
//      down one chain may go; past it a node still renders and still jumps, it
//      just stops offering an expander. Marked `truncated`, which is a different
//      thing from `recursive` and needs different words in the panel.
//
// The key is the item's URI plus its selection range - the position the server
// itself says the symbol's name is at. That is what makes the guards hit: the
// same symbol reached from two levels of one chain produces one key, so the
// cycle is recognised as the cycle it is.
import type { CallHierarchyIncomingCall, HierarchyAnswer, HierarchySymbol } from './lspClient';

/** Which direction the tree is being asked in. */
export type HierarchyDirection = 'incoming' | 'outgoing' | 'supertypes' | 'subtypes';

/** Which family of hierarchy this is. */
export type HierarchyKind = 'call' | 'type';

/** The direction each family opens on: callers for calls, base types for types. */
export function defaultDirection(kind: HierarchyKind): HierarchyDirection {
  return kind === 'call' ? 'incoming' : 'supertypes';
}

/** The directions a family can be asked in. */
export function directionsFor(kind: HierarchyKind): readonly HierarchyDirection[] {
  return kind === 'call' ? ['incoming', 'outgoing'] : ['supertypes', 'subtypes'];
}

/** Plain-language name of a direction, for the panel's labels. */
export function directionLabel(direction: HierarchyDirection): string {
  switch (direction) {
    case 'incoming':
      return 'Callers';
    case 'outgoing':
      return 'Callees';
    case 'supertypes':
      return 'Supertypes';
    default:
      return 'Subtypes';
  }
}

/**
 * How far down one chain may go before a node stops offering to expand. Deep
 * enough for any real "who calls the entry point" question, shallow enough that
 * a wide codebase cannot be walked into a hang.
 */
export const HIERARCHY_MAX_DEPTH = 12;

/**
 * One node's expansion state.
 *
 * `none` / `loading` / `done` rather than a boolean, because "asked and the
 * server said there are none" and "not asked yet" are different things to render,
 * and conflating them is how a panel ends up claiming a function has no callers
 * when the answer simply never arrived.
 */
export type NodeState = 'none' | 'loading' | 'done';

/** The call sites a node was reached at, when its direction carries them. */
export type FromRanges = CallHierarchyIncomingCall['fromRanges'];

/** One node of the hierarchy. */
export interface HierarchyNode {
  /**
   * The server's own item, kept verbatim - the follow-up requests need the whole
   * of it, including `data`, or a server with any internal state answers about a
   * symbol it no longer recognises.
   */
  item: HierarchySymbol;
  /** Stable identity: `uri@line:character`, from the item's selection range. */
  key: string;
  /** Distance from the symbol the user picked. 0 at the root. */
  depth: number;
  state: NodeState;
  /**
   * True when this node is already on its own root path - the self-reference a
   * recursive function produces. Drawn, jumpable, and with no expander.
   */
  recursive: boolean;
  /**
   * True when the depth cap stopped this node from having children. Distinct from
   * `recursive` because the panel says different things about the two: one is
   * the code's shape, the other is this panel's limit.
   */
  truncated: boolean;
  /** The call sites this node was reached at, for the two call directions. */
  fromRanges?: FromRanges;
  /** Children, once `state` is `done`. Empty when the server said there are none. */
  children: HierarchyNode[];
}

/** A node's identity within this hierarchy. */
export function hierarchyKey(item: HierarchySymbol): string {
  const start = item.selectionRange?.start;
  const line = typeof start?.line === 'number' ? start.line : 0;
  const character = typeof start?.character === 'number' ? start.character : 0;
  return `${item.uri}@${line}:${character}`;
}

/**
 * The state a whole hierarchy is in.
 *
 * `unsupported` is separate from `error` because they are different sentences:
 * "this server does not do call hierarchies" is a fact about the server that
 * retrying cannot change, while "the request failed" is transient. Rendering one
 * as the other is either a permanent dead end or a permanent lie that the
 * feature is coming back.
 */
export interface HierarchyTree {
  kind: HierarchyKind;
  direction: HierarchyDirection;
  /** Every node, the root first. Empty until a symbol has been prepared. */
  nodes: HierarchyNode[];
  /** Why the root question failed, when it failed transiently. */
  error: string | null;
  /** The server cannot answer this family at all. */
  unsupported: boolean;
}

export function emptyTree(kind: HierarchyKind, direction: HierarchyDirection): HierarchyTree {
  return { kind, direction, nodes: [], error: null, unsupported: false };
}

/** The root node for a symbol the user picked, ready to expand. */
export function rootNode(item: HierarchySymbol): HierarchyNode {
  return {
    item,
    key: hierarchyKey(item),
    depth: 0,
    state: 'none',
    recursive: false,
    truncated: false,
    children: [],
  };
}

/**
 * Turn one level of an answer into child nodes.
 *
 * `path` is the chain of keys from the root down to the node being expanded,
 * INCLUSIVE of it, which is what decides `recursive`: a child whose key is
 * already on that chain points back into the chain rather than extending it.
 *
 * Depth is taken from `path.length` rather than from the parent, so a node cannot
 * disagree with where it actually sits - the cap is only as good as the depth it
 * is given.
 */
export function childNodes(
  items: readonly HierarchySymbol[],
  parent: HierarchyNode,
  path: readonly string[],
): HierarchyNode[] {
  const onPath = new Set(path);
  const depth = Math.max(path.length, parent.depth + 1);
  return items.map((item) => {
    const key = hierarchyKey(item);
    const recursive = onPath.has(key);
    // Past the cap the node is a leaf by construction: `done` means it is never
    // asked again, which is what keeps a deep tree from queueing requests nobody
    // would see the answer to.
    const truncated = depth >= HIERARCHY_MAX_DEPTH;
    return {
      item,
      key,
      depth,
      state: recursive || truncated ? 'done' : 'none',
      recursive,
      truncated,
      children: [],
    };
  });
}

/** The node at `path` (a chain of keys from the root), or null. */
export function nodeAt(nodes: readonly HierarchyNode[], path: readonly string[]): HierarchyNode | null {
  const [key, ...rest] = path;
  if (key === undefined) return null;
  const found = nodes.find((node) => node.key === key);
  if (!found) return null;
  return rest.length === 0 ? found : nodeAt(found.children, rest);
}

/** Mark the node at `path` as being expanded, so its row can show progress. */
export function markLoading(nodes: readonly HierarchyNode[], path: readonly string[]): HierarchyNode[] {
  return mapAt(nodes, path, (node) => ({ ...node, state: 'loading' as const }));
}

/** Record answered children under the node at `path`. */
export function withChildren(
  nodes: readonly HierarchyNode[],
  path: readonly string[],
  children: readonly HierarchyNode[],
): HierarchyNode[] {
  return mapAt(nodes, path, (node) => ({ ...node, state: 'done' as const, children: [...children] }));
}

/** Mark the node at `path` as answered with nothing under it. */
export function markEmpty(nodes: readonly HierarchyNode[], path: readonly string[]): HierarchyNode[] {
  return mapAt(nodes, path, (node) => ({ ...node, state: 'done' as const, children: [] }));
}

function mapAt(
  nodes: readonly HierarchyNode[],
  path: readonly string[],
  update: (node: HierarchyNode) => HierarchyNode,
): HierarchyNode[] {
  const [key, ...rest] = path;
  if (key === undefined) return [...nodes];
  return nodes.map((node) => {
    if (node.key !== key) return node;
    if (rest.length === 0) return update(node);
    return { ...node, children: mapAt(node.children, rest, update) };
  });
}

/** The root node, or null before one has been prepared. */
export function rootOf(tree: HierarchyTree): HierarchyNode | null {
  return tree.nodes[0] ?? null;
}

/** Every node, root first, depth-first. */
export function flatten(tree: HierarchyTree): HierarchyNode[] {
  const out: HierarchyNode[] = [];
  const walk = (nodes: readonly HierarchyNode[]): void => {
    for (const node of nodes) {
      out.push(node);
      walk(node.children);
    }
  };
  walk(tree.nodes);
  return out;
}

/** Whether a row should offer an expander at all. */
export function isExpandable(node: HierarchyNode): boolean {
  return !node.recursive && !node.truncated;
}

/**
 * The child items in one answer, whichever field carries them.
 *
 * The two call directions wrap the item under different fields - `from` for a
 * caller, `to` for a callee - and mixing them up reads as "this function calls
 * nothing", so the field is named by the direction rather than guessed.
 */
export function itemsOf(answer: HierarchyAnswer<unknown>, direction: HierarchyDirection): HierarchySymbol[] {
  if (!answer.ok) return [];
  const out: HierarchySymbol[] = [];
  for (const entry of answer.items) {
    const item = edgeItem(entry, direction);
    if (item) out.push(item);
  }
  return out;
}

/**
 * The symbol one call-hierarchy entry is about.
 *
 * The two directions wrap it under different fields, and reading the wrong one is
 * invisible in a type error and very visible in the panel: an incoming-call row
 * rendered from `to` would list a function's CALLEES among its callers. Narrowed
 * with an `in` check rather than a cast, because the union is exactly what the
 * model has to tell apart.
 */
function edgeItem(entry: unknown, direction: HierarchyDirection): HierarchySymbol | null {
  if (direction !== 'incoming' && direction !== 'outgoing') {
    return isSymbol(entry) ? entry : null;
  }
  const field = direction === 'incoming' ? 'from' : 'to';
  if (!entry || typeof entry !== 'object') return null;
  const record = entry as Record<string, unknown>;
  if (!(field in record)) return null;
  const symbol = record[field];
  return isSymbol(symbol) ? symbol : null;
}

function isSymbol(value: unknown): value is HierarchySymbol {
  return !!value && typeof value === 'object';
}

/**
 * The call sites from one answer, keyed by the child they belong to.
 *
 * Keyed with the same identity the cycle guard uses, so a recursive row keeps
 * its site too and the panel can still say where the self-call is.
 */
export function fromRangesByKey(
  answer: HierarchyAnswer<unknown>,
  direction: HierarchyDirection,
): Map<string, FromRanges> {
  const out = new Map<string, FromRanges>();
  if (!answer.ok || direction === 'supertypes' || direction === 'subtypes') return out;
  for (const entry of answer.items) {
    const item = edgeItem(entry, direction);
    if (!item) continue;
    const ranges = entry && typeof entry === 'object' ? (entry as CallHierarchyIncomingCall).fromRanges : undefined;
    out.set(hierarchyKey(item), Array.isArray(ranges) ? ranges : []);
  }
  return out;
}

/** Attach the call sites from one answer onto the children it produced. */
export function attachFromRanges(
  nodes: HierarchyNode[],
  ranges: ReadonlyMap<string, FromRanges>,
): HierarchyNode[] {
  if (ranges.size === 0) return nodes;
  return nodes.map((node) => {
    const found = ranges.get(node.key);
    return found ? { ...node, fromRanges: found } : node;
  });
}

/** The 1-based line a node's call site is on, for a row's `file:line` label. */
export function callSiteLine(node: HierarchyNode): number | null {
  const line = node.fromRanges?.[0]?.start?.line;
  return typeof line === 'number' ? line + 1 : null;
}

/**
 * Apply one answered level to a tree: the children under `path`, already marked
 * recursive or truncated by `childNodes`.
 *
 * A failed level records nothing and returns the tree with the node unexpanded,
 * so a retry is one click away - which is what a timeout needs and what a
 * missing feature does not.
 */
export function applyLevel(
  tree: HierarchyTree,
  path: readonly string[],
  answer: HierarchyAnswer<unknown>,
): HierarchyTree {
  const parent = nodeAt(tree.nodes, path);
  if (!parent) return tree;
  // A recursive or depth-capped node is a leaf by construction and refuses to be
  // expanded, here as well as in the hook's `toggle`. That second check is what
  // actually terminates a descent: `toggle` is the only door a click comes
  // through, but a level request issued before the guard was known - or replayed
  // from a queued answer - arrives here with a path this rejects, and a guard
  // that lives only at the door is a guard a late answer walks past.
  if (!isExpandable(parent)) return tree;
  if (!answer.ok) return { ...tree, nodes: markEmpty(tree.nodes, path) };
  const children = attachFromRanges(
    childNodes(itemsOf(answer, tree.direction), parent, path),
    fromRangesByKey(answer, tree.direction),
  );
  return { ...tree, nodes: withChildren(tree.nodes, path, children) };
}

/** Empty the node at `path`: the second click on an answered row. */
export function collapseNode(tree: HierarchyTree, path: readonly string[]): HierarchyTree {
  return { ...tree, nodes: markEmpty(tree.nodes, path) };
}