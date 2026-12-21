/**
 * The graph drill-down: one pure reducer plus a thin controller that owns the
 * async side.
 *
 * The shape of the problem this solves: 30,406 nodes / 39,010 edges / 1,980
 * communities in SQLite, of which ~2,165 are file nodes with no edges between
 * them. The old view asked for all of it at once and rendered a hairball. Here
 * the client holds the root elements and nothing else until the user asks, and
 * a drill-down *adds* a bounded neighbourhood while a collapse *removes* exactly
 * what that drill-down added - never what a sibling also contributed.
 *
 * Stale replies are the other half of the problem. Expanding and collapsing is
 * rapid, every call is async, and a slow `graph_expand` for a node the user has
 * already collapsed must not re-add what was just freed. Every request carries
 * a monotonic id, stored in the state next to the thing it will change; an
 * action whose id is not the live one is dropped by the reducer itself, which
 * is the same contract the workspace-search reducer uses
 * (`lib/api/workspaceSearch.ts`).
 */
import type { GraphEdge, GraphJson, GraphNode } from '../../../lib/api/memory';
import { clusterKeyOfId, isClusterId, projectGraph, type ClusterMode, type ClusterView } from './graphCluster';
import { addedKeys, degreesOf, edgeKey, hubLabelIds, toElements, topKByDegree, type GraphElement } from './graphModel';
import { idleSlice, initialGraphState, type GraphState, type Viewport } from './graphTypes';

/** Elements a search contributed are owned by this pseudo-node id. */
export const SEARCH_OWNER = '@search';
/** Elements the root load contributed. */
export const ROOT_OWNER = '@root';
/** Initial batch of raw nodes rendered before progressive expansion when large (> 80). */
export const LAZY_NODE_BATCH = 48;
export const LAZY_NODE_THRESHOLD = 80;

/**
 * Past this many drawn edges the canvas is a grey scribble rather than a
 * picture, and the host drops the per-edge arrow and opacity to compensate.
 */
export const DENSE_EDGE_COUNT = 240;

/**
 * How long a root read may stay silent before the panel says so.
 *
 * The read is a bounded query, but a cold start on a repository whose graph has
 * not been derived yet runs Louvain and Tarjan over every symbol first. That is
 * seconds, not milliseconds, and a canvas that never resolves its "loading"
 * state is indistinguishable from a broken graph. The read is *not* cancelled:
 * if it lands after this, its answer still replaces the timeout message.
 */
export const GRAPH_LOAD_TIMEOUT_MS = 45_000;

export type GraphAction =
  | { type: 'dir'; dir: string }
  | { type: 'overview/start'; requestId: number }
  | { type: 'overview/ok'; requestId: number; graph: GraphJson }
  | { type: 'overview/error'; requestId: number; error: string }
  | { type: 'expand/start'; requestId: number; nodeId: string }
  | { type: 'expand/ok'; requestId: number; nodeId: string; graph: GraphJson; viewport: Viewport }
  | { type: 'expand/error'; requestId: number; nodeId: string; error: string }
  | { type: 'collapse'; nodeId: string; requestId: number }
  | { type: 'focus'; nodeId: string | null }
  | { type: 'search/start'; requestId: number; query: string }
  | { type: 'search/ok'; requestId: number; graph: GraphJson; matches: string[] }
  | { type: 'search/error'; requestId: number; error: string }
  | { type: 'search/clear'; requestId: number }
  | { type: 'view/cluster'; mode: ClusterMode }
  | { type: 'view/drill'; key: string | null }
  | { type: 'back' };

// -- helpers ------------------------------------------------------------------

/** Keys whose *only* owner is `owner` - what collapsing that node may remove. */
const ownedExclusivelyBy = (owners: Record<string, string[]>, owner: string): string[] =>
  Object.keys(owners).filter((key) => {
    const list = owners[key];
    return list.length > 0 && list.every((o) => o === owner);
  });

const dropOwnedBy = (owners: Record<string, string[]>, owner: string): Record<string, string[]> => {
  const next: Record<string, string[]> = {};
  for (const [key, list] of Object.entries(owners)) {
    const kept = list.filter((o) => o !== owner);
    if (kept.length) next[key] = kept;
  }
  return next;
};

const uniqueNodes = (nodes: GraphNode[]): GraphNode[] => {
  const seen = new Set<string>();
  const out: GraphNode[] = [];
  for (const n of nodes) {
    if (seen.has(n.id)) continue;
    seen.add(n.id);
    out.push(n);
  }
  return out;
};

const uniqueEdges = (edges: GraphEdge[]): GraphEdge[] => {
  const seen = new Set<string>();
  const out: GraphEdge[] = [];
  for (const e of edges) {
    const key = edgeKey(e);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(e);
  }
  return out;
};

const removable = (before: GraphState, after: GraphState) => {
  const keptNodes = new Set(after.nodes.map((n) => n.id));
  const keptEdges = new Set(after.edges.map(edgeKey));
  return {
    nodes: before.nodes.filter((n) => !keptNodes.has(n.id)).map((n) => n.id),
    edges: before.edges.filter((e) => !keptEdges.has(edgeKey(e))).map(edgeKey),
  };
};

// -- reducer ------------------------------------------------------------------

export function graphReducer(state: GraphState, action: GraphAction): GraphState {
  switch (action.type) {
    case 'dir':
      return action.dir === state.dir ? state : initialGraphState(action.dir);

    case 'overview/start': {
      if (action.requestId < state.overview.requestId) return state;
      return { ...state, overview: { requestId: action.requestId, status: 'loading', error: null } };
    }

    case 'overview/ok': {
      if (action.requestId !== state.overview.requestId) return state;
      const nodes = uniqueNodes(action.graph.nodes ?? []);
      const edges = uniqueEdges(action.graph.edges ?? []);
      const nodeOwners: Record<string, string[]> = {};
      const edgeOwners: Record<string, string[]> = {};
      for (const n of nodes) nodeOwners[n.id] = [ROOT_OWNER];
      for (const e of edges) edgeOwners[edgeKey(e)] = [ROOT_OWNER];
      return {
        ...state,
        nodes,
        edges,
        nodeOwners,
        edgeOwners,
        trail: [],
        focus: null,
        // A fresh root retires every per-node drill slice: their request ids
        // belonged to the old element set, and keeping them would both hold
        // dead ids forever and let a stale reply match a new request.
        expands: {},
        // A bucket the user had drilled into belongs to the old index; the new
        // root may not have it at all, and the paint falls back when it does not.
        view: { ...state.view, drilled: null },
        // A fresh root load retires the previous search - its result belonged
        // to elements that no longer exist.
        search: { ...idleSlice(action.requestId), query: '', matches: [] },
        overview: { requestId: action.requestId, status: 'ready', error: null },
      };
    }

    case 'overview/error': {
      if (action.requestId !== state.overview.requestId) return state;
      return { ...state, overview: { requestId: action.requestId, status: 'error', error: action.error } };
    }

    case 'expand/start': {
      const prev = state.expands[action.nodeId] ?? idleSlice();
      if (action.requestId < prev.requestId) return state;
      return {
        ...state,
        expands: { ...state.expands, [action.nodeId]: { requestId: action.requestId, status: 'loading', error: null } },
      };
    }

    case 'expand/ok': {
      const live = state.expands[action.nodeId];
      if (!live || live.requestId !== action.requestId) return state;

      const added = addedKeys(state, action.graph);
      const nodes = uniqueNodes([...state.nodes, ...(action.graph.nodes ?? [])]);
      const present = new Set(nodes.map((n) => n.id));
      // Cytoscape rejects an edge whose endpoint is missing and takes the whole
      // add with it, so a half-loaded neighbourhood is filtered here rather
      // than silently dropped at render time.
      const edges = uniqueEdges([...state.edges, ...(action.graph.edges ?? [])]).filter(
        (e) => present.has(e.source) && present.has(e.target),
      );

      let nodeOwners = state.nodeOwners;
      let edgeOwners = state.edgeOwners;
      // Ownership is merged for every element the response mentions, not only
      // the new ones: a file two communities both reach must survive the
      // collapse of either. The drilled node is excluded because owning
      // itself would make it removable by its own collapse.
      //
      // The records are copied once and then written in place. Spreading a
      // growing object per element was O(n^2) allocations for a big
      // neighbourhood - the single most expensive thing a drill-down did.
      const nextNodeOwners = { ...nodeOwners };
      for (const n of action.graph.nodes ?? []) {
        if (n.id === action.nodeId || !present.has(n.id)) continue;
        const prev = nextNodeOwners[n.id];
        if (!prev) nextNodeOwners[n.id] = [action.nodeId];
        else if (!prev.includes(action.nodeId)) nextNodeOwners[n.id] = [...prev, action.nodeId];
      }
      nodeOwners = nextNodeOwners;
      const nextEdgeOwners = { ...edgeOwners };
      for (const e of action.graph.edges ?? []) {
        const key = edgeKey(e);
        if (!present.has(e.source) || !present.has(e.target)) continue;
        const prev = nextEdgeOwners[key];
        if (!prev) nextEdgeOwners[key] = [action.nodeId];
        else if (!prev.includes(action.nodeId)) nextEdgeOwners[key] = [...prev, action.nodeId];
      }
      edgeOwners = nextEdgeOwners;

      return {
        ...state,
        nodes,
        edges,
        nodeOwners,
        edgeOwners,
        focus: action.nodeId,
        trail: [
          ...state.trail,
          {
            nodeId: action.nodeId,
            label: action.graph.nodes?.find((n) => n.id === action.nodeId)?.label ?? action.nodeId,
            viewport: action.viewport,
            addedNodes: added.nodes,
            addedEdges: added.edges,
          },
        ],
        expands: {
          ...state.expands,
          [action.nodeId]: { requestId: action.requestId, status: 'ready', error: null },
        },
      };
    }

    case 'expand/error': {
      const live = state.expands[action.nodeId];
      if (!live || live.requestId !== action.requestId) return state;
      return {
        ...state,
        expands: {
          ...state.expands,
          [action.nodeId]: { requestId: action.requestId, status: 'error', error: action.error },
        },
      };
    }

    case 'collapse': {
      const live = state.expands[action.nodeId];
      const doomedNodes = new Set(ownedExclusivelyBy(state.nodeOwners, action.nodeId));
      const doomedEdges = new Set(ownedExclusivelyBy(state.edgeOwners, action.nodeId));
      const nothingToDo = doomedNodes.size === 0 && doomedEdges.size === 0 && live === undefined;
      if (nothingToDo) return state;
      // The slice is dropped rather than reset: an in-flight expansion's reply
      // checks for a live slice and is discarded when there is none, and a new
      // expansion mints a higher request id anyway. Keeping an idle entry per
      // node ever touched was an unbounded map.
      const expands = { ...state.expands };
      delete expands[action.nodeId];
      return {
        ...state,
        nodes: state.nodes.filter((n) => !doomedNodes.has(n.id)),
        edges: state.edges.filter((e) => !doomedEdges.has(edgeKey(e))),
        nodeOwners: dropOwnedBy(state.nodeOwners, action.nodeId),
        edgeOwners: dropOwnedBy(state.edgeOwners, action.nodeId),
        focus: state.focus === action.nodeId ? null : state.focus,
        expands,
      };
    }

    case 'focus':
      return state.focus === action.nodeId ? state : { ...state, focus: action.nodeId };

    case 'search/start': {
      if (action.requestId < state.search.requestId) return state;
      return {
        ...state,
        search: { requestId: action.requestId, status: 'loading', error: null, query: action.query, matches: [] },
      };
    }

    case 'search/ok': {
      if (action.requestId !== state.search.requestId) return state;
      // The previous search's subgraph goes first: a new query replaces the
      // result set rather than accumulating on top of it.
      const base: GraphState = {
        ...state,
        nodes: state.nodes.filter((n) => !state.nodeOwners[n.id]?.includes(SEARCH_OWNER)),
        edges: state.edges.filter((e) => !state.edgeOwners[edgeKey(e)]?.includes(SEARCH_OWNER)),
        nodeOwners: dropOwnedBy(state.nodeOwners, SEARCH_OWNER),
        edgeOwners: dropOwnedBy(state.edgeOwners, SEARCH_OWNER),
      };

      const added = addedKeys(base, action.graph);
      const nodes = uniqueNodes([...base.nodes, ...(action.graph.nodes ?? [])]);
      const present = new Set(nodes.map((n) => n.id));
      const edges = uniqueEdges([...base.edges, ...(action.graph.edges ?? [])]).filter(
        (e) => present.has(e.source) && present.has(e.target),
      );

      // Same copy-once-then-write pattern as `expand/ok`: a search result can
      // name thousands of elements, and spreading a growing object per element
      // was quadratic.
      const nodeOwners = { ...base.nodeOwners };
      for (const id of added.nodes) {
        const prev = nodeOwners[id];
        if (!prev) nodeOwners[id] = [SEARCH_OWNER];
        else if (!prev.includes(SEARCH_OWNER)) nodeOwners[id] = [...prev, SEARCH_OWNER];
      }
      const edgeOwners = { ...base.edgeOwners };
      for (const key of added.edges) {
        const prev = edgeOwners[key];
        if (!prev) edgeOwners[key] = [SEARCH_OWNER];
        else if (!prev.includes(SEARCH_OWNER)) edgeOwners[key] = [...prev, SEARCH_OWNER];
      }

      return {
        ...state,
        nodes,
        edges,
        nodeOwners,
        edgeOwners,
        search: { requestId: action.requestId, status: 'ready', error: null, query: state.search.query, matches: action.matches },
      };
    }

    case 'search/error': {
      if (action.requestId !== state.search.requestId) return state;
      return {
        ...state,
        search: { ...state.search, requestId: action.requestId, status: 'error', error: action.error },
      };
    }

    case 'search/clear': {
      if (state.search.query === '' && state.search.matches.length === 0 && !Object.keys(state.nodeOwners).some((k) => state.nodeOwners[k].includes(SEARCH_OWNER))) {
        return state;
      }
      return {
        ...state,
        nodes: state.nodes.filter((n) => !state.nodeOwners[n.id]?.includes(SEARCH_OWNER)),
        edges: state.edges.filter((e) => !state.edgeOwners[edgeKey(e)]?.includes(SEARCH_OWNER)),
        nodeOwners: dropOwnedBy(state.nodeOwners, SEARCH_OWNER),
        edgeOwners: dropOwnedBy(state.edgeOwners, SEARCH_OWNER),
        search: { ...idleSlice(action.requestId), query: '', matches: [] },
      };
    }

    case 'view/cluster':
      if (state.view.cluster === action.mode) return state;
      // The bucket being drilled into is meaningless under a different
      // grouping, so it is retired with the mode rather than left dangling.
      return { ...state, view: { cluster: action.mode, drilled: null } };

    case 'view/drill':
      if (state.view.drilled === action.key) return state;
      return { ...state, view: { ...state.view, drilled: action.key } };

    case 'back': {
      const frame = state.trail[state.trail.length - 1];
      if (!frame) return state;
      const doomedNodes = new Set(ownedExclusivelyBy(state.nodeOwners, frame.nodeId));
      const doomedEdges = new Set(ownedExclusivelyBy(state.edgeOwners, frame.nodeId));
      const parent = state.trail[state.trail.length - 2];
      // Same reason as `collapse`: no live slice means a reply in flight for
      // this frame is dropped, and the map does not keep an idle tombstone.
      const expands = { ...state.expands };
      delete expands[frame.nodeId];
      return {
        ...state,
        nodes: state.nodes.filter((n) => !doomedNodes.has(n.id)),
        edges: state.edges.filter((e) => !doomedEdges.has(edgeKey(e))),
        nodeOwners: dropOwnedBy(state.nodeOwners, frame.nodeId),
        edgeOwners: dropOwnedBy(state.edgeOwners, frame.nodeId),
        trail: state.trail.slice(0, -1),
        focus: parent ? parent.nodeId : null,
        expands,
      };
    }

    default:
      return state;
  }
}

// -- empty states -------------------------------------------------------------

export type GraphEmptyState =
  | { kind: 'content' }
  | { kind: 'loading' }
  | { kind: 'error'; error: string }
  | { kind: 'indexing' }
  | { kind: 'not-indexed' }
  | { kind: 'no-connections'; nodeCount: number }
  | { kind: 'search-missed'; query: string };

/**
 * "Nothing here" has three genuinely different causes and conflating them is
 * how the last failure stayed invisible: a project that was never indexed, a
 * project whose nodes have no relationships, and a search that matched
 * nothing. Each gets its own sentence and its own action.
 */
export function deriveEmptyState(state: GraphState, opts: { indexing: boolean }): GraphEmptyState {
  if (state.overview.status === 'error') {
    return { kind: 'error', error: state.overview.error ?? 'the graph query failed' };
  }
  const searchActive = state.search.query.trim() !== '' && state.search.status !== 'idle';
  if (searchActive && state.search.status === 'error') {
    return { kind: 'error', error: state.search.error ?? 'the search failed' };
  }
  if (searchActive && state.search.status === 'ready' && state.search.matches.length === 0) {
    return { kind: 'search-missed', query: state.search.query.trim() };
  }
  if (state.nodes.length === 0) {
    if (state.overview.status === 'loading') return { kind: 'loading' };
    if (opts.indexing) return { kind: 'indexing' };
    return { kind: 'not-indexed' };
  }
  if (state.edges.length === 0) return { kind: 'no-connections', nodeCount: state.nodes.length };
  return { kind: 'content' };
}

// -- host contract ------------------------------------------------------------

/**
 * A legend entry the user isolated: everything that is not it is dimmed.
 * `null` is "show everything", which is the default and the only state the
 * view starts in.
 */
export type GraphIsolate = { kind: 'language'; language: string } | { kind: 'cycle' } | null;

/**
 * The view-only classes, applied as a set rather than one call per element.
 *
 * The label set is the single most important thing in here: it is the whole of
 * the "only label what matters" policy, and passing it as one array lets the
 * host diff it and touch only the nodes whose label actually changed - 150
 * `removeClass` calls per drill-down is exactly the per-element recalc this
 * architecture exists to avoid.
 */
export interface GraphViewClasses {
  /** Node ids whose label is drawn. Everything else renders silently. */
  labeled: string[];
  /** Paint edges in the dense treatment. */
  dense: boolean;
  /** Dim everything that is not this. */
  isolate: GraphIsolate;
  /** The cycle filter, which dims rather than removes like everything else. */
  cyclesOnly: boolean;
}

/**
 * Everything the controller needs from cytoscape, and nothing else. Keeping it
 * this narrow is what lets the state machine be tested without a canvas.
 */
export interface GraphHost {
  addElements(elements: GraphElement[]): void;
  removeElements(nodeIds: string[], edgeKeys: string[]): void;
  /**
   * Swap the whole element set in one batch. Used only when the *shape* of the
   * drawing changes - the grouping mode, a drill-in, an orphan state - where an
   * element-by-element diff would be both slower and wrong.
   */
  replaceElements(elements: GraphElement[]): void;
  /** Apply the label / density / dim classes for the current view. */
  applyViewClasses(view: GraphViewClasses): void;
  addClass(ids: string[], cls: string): void;
  removeClass(ids: string[], classes: string[]): void;
  centreNode(nodeId: string): void;
  viewport(): Viewport;
  setViewport(v: Viewport): void;
  fit(): void;
  relayout(): void;
}

export interface GraphFetch {
  overview(dir: string): Promise<GraphJson>;
  expand(dir: string, nodeId: string): Promise<GraphJson>;
  search(dir: string, query: string): Promise<GraphJson>;
}

export type GraphListener = (state: GraphState) => void;

// -- controller ---------------------------------------------------------------

export class GraphController {
  private state: GraphState;
  private listeners = new Set<GraphListener>();
  private seq = 0;
  private disposed = false;
  private host: GraphHost;
  /**
   * The signature of the transform currently on the canvas, or `null` when
   * nothing has been painted yet. The incremental add/remove path is only
   * correct while this matches `family()`, so every flow checks it before
   * diffing rather than assuming the drawing is still shaped the same way.
   */
  private painted: string | null = null;
  /** Legend isolation and the cycle filter are view state the host mirrors. */
  private isolate: GraphIsolate = null;
  private cyclesOnly = false;
  private drawLimit = LAZY_NODE_BATCH;

  constructor(
    private fetch: GraphFetch,
    host: GraphHost,
    dir = '',
  ) {
    this.state = initialGraphState(dir);
    this.host = host;
  }

  getState(): GraphState {
    return this.state;
  }

  private notify(): void {
    for (const fn of this.listeners) fn(this.state);
  }

  drawnSummary(): { shown: number; total: number; hasMore: boolean } {
    const view = this.projected();
    const total = view ? view.nodes.length : this.state.nodes.length;
    const isCapped = !view && this.state.search.query.trim() === '' && total > Math.max(this.drawLimit, LAZY_NODE_THRESHOLD);
    const shown = isCapped ? this.drawLimit : total;
    return { shown, total, hasMore: shown < total };
  }

  loadMore(step = LAZY_NODE_BATCH): void {
    if (this.disposed) return;
    this.drawLimit += step;
    this.paint({ fit: true });
    this.notify();
  }

  showAll(): void {
    if (this.disposed) return;
    this.drawLimit = Number.MAX_SAFE_INTEGER;
    this.paint({ fit: true });
    this.notify();
  }

  focusAndReveal(nodeId: string): void {
    if (this.disposed) return;
    const { hasMore } = this.drawnSummary();
    this.dispatch({ type: 'focus', nodeId });
    if (hasMore) {
      // Rebuild with focused node included if it fell outside initial lazy batch.
      this.paint({ fit: false });
    }
    this.host.addClass([nodeId], 'haru-focus');
  }

  subscribe(fn: GraphListener): () => void {
    this.listeners.add(fn);
    fn(this.state);
    return () => {
      this.listeners.delete(fn);
    };
  }

  private dispatch(action: GraphAction): GraphState {
    const next = graphReducer(this.state, action);
    if (next === this.state) return next;
    this.state = next;
    for (const fn of this.listeners) fn(next);
    return next;
  }

  private nextRequestId(): number {
    return ++this.seq;
  }

  private alive(dir: string): boolean {
    return !this.disposed && this.state.dir === dir;
  }

  /** Root load. Replaces the graph outright; there is no merge path for it. */
  async load(dir: string): Promise<void> {
    if (this.disposed) return;
    if (dir !== this.state.dir) {
      // The draw limit is a per-drawing budget: a "show all" in one project
      // must not make the next project's first paint render every node.
      this.drawLimit = LAZY_NODE_BATCH;
      this.dispatch({ type: 'dir', dir });
    }
    const requestId = this.nextRequestId();
    const before = this.state;
    this.dispatch({ type: 'overview/start', requestId });
    // Surface a silently hung read as an error the user can act on. The
    // timeout is a status change, not a cancellation: a late answer still
    // lands through the same request id and replaces the message with the
    // graph, because a slow first derivation is not a failure.
    const timeout = setTimeout(() => {
      if (
        !this.disposed
        && this.state.dir === dir
        && this.state.overview.requestId === requestId
        && this.state.overview.status === 'loading'
      ) {
        this.dispatch({
          type: 'overview/error',
          requestId,
          error: `the graph read has not answered after ${Math.round(GRAPH_LOAD_TIMEOUT_MS / 1000)}s. The first index pass can take a minute — retry, or rebuild the index if it never appears.`,
        });
      }
    }, GRAPH_LOAD_TIMEOUT_MS);
    let graph: GraphJson;
    try {
      graph = await this.fetch.overview(dir);
    } catch (e) {
      clearTimeout(timeout);
      this.dispatch({ type: 'overview/error', requestId, error: String(e) });
      return;
    }
    clearTimeout(timeout);
    if (!this.alive(dir) || this.state.overview.requestId !== requestId) return;
    this.dispatch({ type: 'overview/ok', requestId, graph });
    this.commit(before, this.state, { fit: true });
  }

  /**
   * Re-run the root load. No state reset first: `overview/ok` already replaces
   * the graph wholesale, and `load` diffs against what is currently loaded, so
   * a re-index that renumbers a community removes the old one instead of
   * leaving it on the canvas behind the new one.
   */
  async refresh(): Promise<void> {
    await this.load(this.state.dir);
  }

  /**
   * Drill into one node. Two guards matter: the request id captured before the
   * await must still be the live one, and a collapse issued while the call was
   * in flight has bumped that id - so the reply is dropped instead of re-adding
   * what was just freed.
   */
  async expand(nodeId: string): Promise<void> {
    if (this.disposed || !nodeId) return;
    const dir = this.state.dir;
    const viewport = this.host.viewport();
    const requestId = this.nextRequestId();
    this.dispatch({ type: 'expand/start', requestId, nodeId });
    this.host.addClass([nodeId], 'haru-pending');
    let graph: GraphJson;
    try {
      graph = await this.fetch.expand(dir, nodeId);
    } catch (e) {
      this.dispatch({ type: 'expand/error', requestId, nodeId, error: String(e) });
      this.host.removeClass([nodeId], ['haru-pending']);
      return;
    }
    if (!this.alive(dir)) return;
    const live = this.state.expands[nodeId];
    if (!live || live.requestId !== requestId) return;

    const before = this.state;
    this.dispatch({ type: 'expand/ok', requestId, nodeId, graph, viewport });
    const after = this.state;
    if (before === after) return;

    this.host.removeClass([nodeId], ['haru-pending']);
    this.host.addClass([nodeId], 'haru-expanded');
    const added = addedKeys(before, after);
    if (added.nodes.length === 0 && added.edges.length === 0) {
      // A dead end is worth saying out loud - otherwise "nothing came back"
      // reads as a broken graph.
      this.host.addClass([nodeId], 'haru-leaf');
      return;
    }
    this.host.removeClass([nodeId], ['haru-leaf']);
    // Crossing the grouping threshold (or leaving the orphan state) changes
    // what is drawn, not just what was added, and `commit` rebuilds for it. The
    // node just expanded is centred afterwards either way, which is also where
    // it should be after a rebuild moved it.
    this.commit(before, after);
    this.host.centreNode(nodeId);
  }

  collapse(nodeId: string): void {
    if (!nodeId) return;
    const before = this.state;
    this.dispatch({ type: 'collapse', nodeId, requestId: this.nextRequestId() });
    if (before === this.state) return;
    // After the commit: a rebuild re-stamps what the state says, and a collapse
    // has just taken this node out of that state.
    this.commit(before, this.state);
    this.host.removeClass([nodeId], ['haru-expanded', 'haru-leaf', 'haru-pending']);
  }

  /** Pop one drill-down level and put the viewport back where it was. */
  back(): void {
    const frame = this.state.trail[this.state.trail.length - 1];
    if (!frame) return;
    const before = this.state;
    this.dispatch({ type: 'back' });
    if (before === this.state) return;
    // The saved viewport is applied by `commit` *before* any rebuild, so the
    // layout runs underneath it instead of a fit dragging the user away. Going
    // back never re-lays-out: the level being left was laid out by the drill.
    this.commit(before, this.state, { restore: frame.viewport, relayout: false });
    this.host.removeClass([frame.nodeId], ['haru-expanded', 'haru-leaf', 'haru-pending']);
    if (this.state.focus) this.host.centreNode(this.state.focus);
  }

  focus(nodeId: string | null): void {
    const prev = this.state.focus;
    this.dispatch({ type: 'focus', nodeId });
    if (prev) this.host.removeClass([prev], ['haru-focus']);
    if (nodeId) this.host.addClass([nodeId], 'haru-focus');
  }

  /**
   * `graph_search` is the only way to find something among 30k nodes. The
   * result replaces the previous result set rather than piling onto it.
   */
  async search(query: string): Promise<void> {
    const trimmed = query.trim();
    const dir = this.state.dir;
    if (!trimmed) {
      this.clearSearch();
      return;
    }
    const requestId = this.nextRequestId();
    // Captured before `search/start`, which clears `matches` - the previous
    // result set has to be diffable to be removable.
    const before = this.state;
    this.dispatch({ type: 'search/start', requestId, query: trimmed });
    let graph: GraphJson;
    try {
      graph = await this.fetch.search(dir, trimmed);
    } catch (e) {
      this.dispatch({ type: 'search/error', requestId, error: String(e) });
      return;
    }
    if (!this.alive(dir) || this.state.search.requestId !== requestId) return;

    this.dispatch({ type: 'search/ok', requestId, graph, matches: (graph.nodes ?? []).map((n) => n.id) });
    const after = this.state;
    if (before === after) return;

    this.commit(before, after);
    if (after.search.matches.length) this.host.centreNode(after.search.matches[0]);
  }

  clearSearch(): void {
    const before = this.state;
    this.dispatch({ type: 'search/clear', requestId: this.nextRequestId() });
    if (before === this.state) return;
    this.commit(before, this.state);
  }

  // -- the view transform ----------------------------------------------------
  // Everything below decides what is *drawn*, as opposed to what is known. The
  // state keeps the truth; the canvas gets a projection of it, and that
  // projection has four shapes: empty, orphans, raw, and grouped/dranked.

  /** How the canvas is currently shaped, in enough detail to key a repaint. */
  private signature(): string {
    const { nodes, edges, view } = this.state;
    if (nodes.length === 0) return 'empty';
    // Nodes with no relationships have no shape worth drawing: cytoscape stacks
    // them all at the origin, so the orphan card names them instead.
    if (edges.length === 0) return 'orphans';
    // `projected() === null` covers both "the mode says every node" and "the
    // grouping would have produced fewer than three groups".
    if (!this.projected()) return 'raw';
    return view.drilled ? `cluster:${view.cluster}:${view.drilled}` : `cluster:${view.cluster}`;
  }

  /**
   * The signature with the distinction that does not matter removed.
   *
   * "Nothing loaded" and "loaded but unconnected" are one family - both draw
   * nothing - and they are the family a diff cannot leave and a rebuild does
   * not need to escape.
   */
  private family(): string {
    const signature = this.signature();
    if (signature === 'empty' || signature === 'orphans') return 'none';
    if (signature === 'raw') return 'elements';
    return signature;
  }

  /**
   * Has the drawing changed in a way an element diff cannot express?
   *
   * - Nothing drawn → something drawn: every loaded element has to be sent, and
   *   a diff cannot say that, because from the diff's point of view nothing is
   *   new - the nodes were in the state before the drawing existed.
   * - Something drawn → nothing drawn: the diff is exactly "remove them all",
   *   which is cheaper than a rebuild and keeps the removals attributable.
   * - Anything → a different grouping: the same state now produces different
   *   elements, so the set is rebuilt wholesale.
   */
  private transformChanged(): boolean {
    const next = this.family();
    const prev = this.painted;
    // Nothing on the canvas yet: there is no drawing to diff against, and the
    // first commit is also where "an orphan state draws nothing" is decided.
    if (prev === null) return true;
    // Same drawing, or a drawing that is now empty: the diff says it exactly.
    if (prev === next || next === 'none') return false;
    return true;
  }

  /** The grouped / drilled projection, or `null` when the raw set is drawn. */
  private projected(): ClusterView | null {
    return projectGraph(this.state.nodes, this.state.edges, {
      ...this.state.view,
      // A search names files, and a file inside a bubble is a result nobody can
      // see or click. Grouping stands down for the duration of one.
      searching: this.state.search.query.trim() !== '' && this.state.search.status !== 'idle',
    });
  }

  /**
   * What is actually on the canvas, for the list beside it. The list is built
   * from the same call the canvas is, so a row is always something that can be
   * pointed at - a module when the canvas shows modules, a file when it shows
   * files.
   */
  getProjection(): ClusterView | null {
    return this.projected();
  }

  /** The bucket behind a module super-node id. */
  clusterKeyOf(elementId: string): string {
    return clusterKeyOfId(elementId);
  }

  private expandedIds(): Set<string> {
    return new Set(Object.entries(this.state.expands).filter(([, s]) => s.status === 'ready').map(([id]) => id));
  }

  /** What the canvas should hold right now, as elements. */
  private elementsForCurrentView(): GraphElement[] {
    const signature = this.signature();
    if (signature === 'empty' || signature === 'orphans') return [];
    const view = this.projected();
    if (view) {
      const drawn = new Set(view.nodes.map((n) => n.id));
      return toElements({ nodes: view.nodes, edges: view.edges, groups: [] }, {
        degree: degreesOf(view.edges),
        matches: this.state.search.matches.filter((id) => drawn.has(id)),
        expanded: this.expandedIds(),
      });
    }
    const degree = degreesOf(this.state.edges);
    const expanded = this.expandedIds();
    const isSearching = this.state.search.query.trim() !== '';
    let visibleNodes = this.state.nodes;
    let visibleEdges = this.state.edges;
    if (!isSearching && visibleNodes.length > Math.max(this.drawLimit, LAZY_NODE_THRESHOLD)) {
      const pinned = new Set<string>(expanded);
      if (this.state.focus) pinned.add(this.state.focus);
      // Bounded ranking, not a full sort of the loaded set: only `drawLimit`
      // nodes are ever kept, so sorting 30k of them to keep 48 was pure waste.
      const kept = new Set<string>(pinned);
      if (kept.size < this.drawLimit) {
        for (const n of topKByDegree(visibleNodes, degree, this.drawLimit)) {
          if (kept.size >= this.drawLimit) break;
          kept.add(n.id);
        }
      }
      visibleNodes = this.state.nodes.filter((n) => kept.has(n.id));
      visibleEdges = this.state.edges.filter((e) => kept.has(e.source) && kept.has(e.target));
    }
    return toElements({ nodes: visibleNodes, edges: visibleEdges, groups: [] }, {
      degree,
      matches: this.state.search.matches,
      expanded,
    });
  }

  /**
   * Rebuild the drawing from the state and hand it to the host in one batch.
   * Only called when the *shape* changed; the incremental path below covers
   * "the same shape, with more or fewer elements in it".
   */
  private paint(opts: { fit?: boolean } = {}): void {
    if (this.disposed) return;
    this.painted = this.family();
    this.host.replaceElements(this.elementsForCurrentView());
    // A rebuild replaces the elements, so every class the *state* owns has to
    // be stamped again: the focus ring, the expanded nodes and the search
    // matches are descriptions of what is loaded, not of what a tap did, and
    // they are exactly the classes the incremental path applies by hand.
    this.stampStateClasses();
    this.applyViewClasses();
    // The layout is not optional here, and this line is the fix for "the canvas
    // is empty with one circle in the middle". A replaced element arrives with no
    // position, and cytoscape renders every unpositioned node at the origin — so
    // a rebuild followed only by `fit()` framed a box the width of ONE node no
    // matter how many were loaded, and drew N circles and N labels perfectly on
    // top of one another. The only layout run before this point was the one at
    // mount, which ran against an empty graph.
    this.host.relayout();
    if (opts.fit ?? true) this.host.fit();
  }

  /** Re-apply the classes that describe the state rather than an interaction. */
  private stampStateClasses(): void {
    const expanded = [...this.expandedIds()];
    const matches = this.state.search.matches;
    if (this.state.focus) this.host.addClass([this.state.focus], 'haru-focus');
    // One call for the whole set: the host batches it, and a per-node loop here
    // was exactly the "one recalc per element" this architecture avoids.
    if (expanded.length) this.host.addClass(expanded, 'haru-expanded');
    if (matches.length) this.host.addClass(matches, 'haru-match');
  }

  /**
   * The label budget, the density flag and the two dim filters, in one call.
   *
   * `labeled` is computed from what is *drawn*, not from the loaded set: in the
   * grouped view the hubs are modules, and naming the twelve biggest of those
   * is the difference between a legend you can read and a wall of text.
   */
  private applyViewClasses(): void {
    const signature = this.signature();
    // Empty and orphan states draw nothing, so nothing in them has a name and
    // nothing in them is dense: those are properties of a drawing.
    const blank = signature === 'empty' || signature === 'orphans';
    const view = blank ? null : this.projected();
    const nodes = view ? view.nodes : this.state.nodes;
    const edges = view ? view.edges : this.state.edges;
    this.host.applyViewClasses({
      labeled: blank ? [] : hubLabelIds(nodes, degreesOf(edges)),
      dense: !blank && edges.length > DENSE_EDGE_COUNT,
      isolate: this.isolate,
      cyclesOnly: this.cyclesOnly,
    });
  }

  /**
   * How the canvas aggregates. `auto` is the default and the honest answer for
   * a graph this size; `off` is for one small enough to read node for node.
   */
  setClusterMode(mode: ClusterMode): void {
    if (this.disposed || mode === this.state.view.cluster) return;
    this.dispatch({ type: 'view/cluster', mode });
    this.paint({ fit: true });
  }

  /** Drill into a module, or back out with `null`. One level, never nested. */
  drill(key: string | null): void {
    if (this.disposed) return;
    const focus = this.state.focus;
    this.dispatch({ type: 'view/drill', key });
    // The focused element is gone either way, so the focus ring and the
    // inspector's subject cannot outlive it.
    if (focus) this.host.removeClass([focus], ['haru-focus']);
    this.paint({ fit: true });
  }

  /** Is a canvas id a module super-node? A tap on one drills instead of expanding. */
  isClusterElement(id: string): boolean {
    return isClusterId(id);
  }

  /** Isolate one legend entry, or `null` to show everything again. */
  setIsolate(isolate: GraphIsolate): void {
    this.isolate = isolate;
    this.applyViewClasses();
  }

  getIsolate(): GraphIsolate {
    return this.isolate;
  }

  /** Keep only what takes part in a cycle. A view filter, never a data one. */
  setCyclesOnly(on: boolean): void {
    this.cyclesOnly = on;
    this.applyViewClasses();
  }

  /** Reconcile the host with what the state gained and lost. */
  private commit(
    before: GraphState,
    after: GraphState,
    opts: { fit?: boolean; restore?: Viewport; relayout?: boolean } = {},
  ): void {
    if (this.disposed) return;
    // A saved viewport is restored before anything moves, so the layout (or the
    // rebuild) happens underneath it rather than a fit dragging it away.
    if (opts.restore) this.host.setViewport(opts.restore);
    if (this.transformChanged()) {
      this.paint({ fit: opts.fit });
      return;
    }
    this.painted = this.family();
    const { nodes, edges } = removable(before, after);
    if (nodes.length || edges.length) this.host.removeElements(nodes, edges);
    const added = addedKeys(before, after);
    if (added.nodes.length || added.edges.length) {
      this.host.addElements(this.elementsFor(after, added.nodes, added.edges));
    }
    // A search's marks are the previous result set's to take away and the new
    // one's to put on; everything else keeps the class it already had.
    if (before.search.matches.length) this.host.removeClass(before.search.matches, ['haru-match']);
    if (after.search.matches.length) this.host.addClass(after.search.matches, 'haru-match');
    if (opts.fit) {
      this.host.fit();
      this.applyViewClasses();
    } else if (opts.relayout ?? true) {
      this.host.relayout();
      this.applyViewClasses();
    } else {
      // No layout ran (going back restores a viewport), but the element set
      // still changed: labels, density and dim filters describe what is drawn
      // now, and skipping this left them describing the level just left.
      this.applyViewClasses();
    }
  }

  /** Cytoscape elements for a named subset of what the state holds. */
  private elementsFor(state: GraphState, nodeIds: string[], edgeKeys: string[]): GraphElement[] {
    const nodes = new Map(state.nodes.map((n) => [n.id, n]));
    // `edgeKeys` is a subset of `state.edges`; index it once instead of scanning
    // the whole edge list for every key (which was O(edges x added edges)).
    const edges = new Map(state.edges.map((e) => [edgeKey(e), e]));
    const graph: GraphJson = {
      nodes: nodeIds.map((id) => nodes.get(id)).filter((n): n is GraphNode => Boolean(n)),
      edges: edgeKeys.map((k) => edges.get(k)).filter((e): e is GraphEdge => Boolean(e)),
      groups: [],
    };
    return toElements(graph, {
      degree: degreesOf(state.edges),
      matches: state.search.matches,
      expanded: this.expandedIds(),
    });
  }

  dispose(): void {
    this.disposed = true;
    this.listeners.clear();
  }
}
