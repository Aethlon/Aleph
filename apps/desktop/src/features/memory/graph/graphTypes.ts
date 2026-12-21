/**
 * Graph view vocabulary.
 *
 * Everything the drill-down needs to name lives here so the reducer, the model
 * and the tests agree on one set of words. Node ids are opaque - the backend
 * may send `community:<id>`, `dir:<path>` or a `graph_nodes.id` - so nothing
 * here parses them. Nothing in this file touches cytoscape, React or Tauri.
 */
import type { GraphEdge, GraphNode } from '../../../lib/api/memory';
import type { ClusterMode } from './graphCluster';

export interface Viewport {
  pan: { x: number; y: number };
  zoom: number;
}

/**
 * One level of the drill-down. `addedNodes` / `addedEdges` are the element keys
 * this level introduced, so collapsing the level removes exactly what it added
 * and nothing another expansion also contributed.
 */
export interface TrailFrame {
  nodeId: string;
  label: string;
  viewport: Viewport;
  addedNodes: string[];
  addedEdges: string[];
}

export type RequestStatus = 'idle' | 'loading' | 'ready' | 'error';

export interface RequestSlice {
  /** Monotonic id of the newest request for this slice. */
  requestId: number;
  status: RequestStatus;
  error: string | null;
}

export const idleSlice = (requestId = 0): RequestSlice => ({ requestId, status: 'idle', error: null });

export interface SearchSlice extends RequestSlice {
  query: string;
  /** Node ids the last search matched - what the `haru-match` class is applied to. */
  matches: string[];
}

export interface GraphState {
  dir: string;
  overview: RequestSlice;
  /** nodeId -> slice for the newest expand of that node. */
  expands: Record<string, RequestSlice>;
  search: SearchSlice;
  /**
   * How the canvas draws `nodes` / `edges` - the only view concern in the
   * state. It is here, rather than in React, because a drill-down changes the
   * loaded set: without it in the state the transform would have to be
   * re-derived by hand after every expand, and the two views would drift.
   */
  view: GraphViewSlice;
  /** Every element the client currently holds, in insertion order. */
  nodes: GraphNode[];
  edges: GraphEdge[];
  /** nodeId -> the node ids whose expansion introduced it. */
  nodeOwners: Record<string, string[]>;
  /** edgeKey -> the node ids whose expansion introduced it. */
  edgeOwners: Record<string, string[]>;
  focus: string | null;
  trail: TrailFrame[];
}

export interface GraphViewSlice {
  /** `auto` groups by module once the loaded set is big enough to need it. */
  cluster: ClusterMode;
  /** The bucket the user drilled into, or `null` for the grouped view. */
  drilled: string | null;
}

export const initialViewSlice = (): GraphViewSlice => ({ cluster: 'auto', drilled: null });

export const initialGraphState = (dir = ''): GraphState => ({
  dir,
  overview: idleSlice(),
  expands: {},
  search: { ...idleSlice(), query: '', matches: [] },
  view: initialViewSlice(),
  nodes: [],
  edges: [],
  nodeOwners: {},
  edgeOwners: {},
  focus: null,
  trail: [],
});
