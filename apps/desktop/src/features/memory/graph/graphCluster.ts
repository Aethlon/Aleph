/**
 * Client-side aggregation for the graph canvas.
 *
 * Why this exists: the root load is 150 nodes / ~1,143 edges. Drawn node for
 * node that is a blob — and at a 300px canvas in the side panel every label
 * in it overlaps. The fix is not "smaller nodes", it is *fewer things to draw*:
 * group the loaded set into the modules the project already has (directory of
 * the file, or dominant language) and let the user drill into one.
 *
 * Three properties this file guarantees, because the alternative is a graph
 * that lies:
 *
 * 1. **No edges are invented.** A cluster edge is a real edge collapsed;
 *    several edges between the same pair of modules become one edge whose
 *    `weight` is how many. Internal edges are *counted*, never drawn - a
 *    module that contains 40 files is one node with `member_count: 40`, not a
 *    40-edge scribble inside a circle.
 * 2. **The raw set is never mutated.** `GraphState` keeps the real nodes; this
 *    is a projection the controller re-derives whenever the view transform
 *    changes, so the inspector and the node list still read truth.
 * 3. **Drill-in is reversible.** `buildDrilledView` puts one cluster's members
 *    back on the canvas as themselves while the *other* modules stay collapsed,
 *    which is the only shape that answers "what is in this module?" without
 *    loading 150 files at once.
 */
import type { GraphEdge, GraphNode } from '../../../lib/api/memory';
import { edgeWeight, idKind, languageOf } from './graphModel';

/** What the user asked for. `auto` decides from the size of the loaded set. */
export type ClusterMode = 'auto' | 'off' | 'module' | 'language';
/** What `auto` resolved to. */
export type ResolvedClusterMode = 'off' | 'module' | 'language';

/**
 * Above this many loaded nodes the raw draw is a blob. Chosen against the two
 * real shapes of the data: a project overview is 150-500 nodes, and the
 * community level of the same index is 10-40 — so this keeps the latter raw
 * (where every node is a real thing worth naming) and groups the former.
 */
export const CLUSTER_THRESHOLD = 40;

/** Fewer groups than this and grouping has hidden more than it has shown. */
export const MIN_CLUSTERS = 3;

/** Node id namespace for a super-node, so a cluster can never collide. */
export const CLUSTER_PREFIX = 'cluster:';
export const CLUSTER_NODE_TYPE = 'cluster';

export const isClusterId = (id: string): boolean => id.startsWith(CLUSTER_PREFIX);

/**
 * How many real edges a collapsed edge stands for. Re-exported for the call
 * sites that learned this vocabulary from the projection; the definition lives
 * in `graphModel` beside the element builder that also needs it.
 */
export { edgeWeight };

export const CLUSTER_MODE_LABELS: Record<ClusterMode, string> = {
  auto: 'auto',
  off: 'every node',
  module: 'by module',
  language: 'by language',
};

/**
 * Should the canvas group at all? `auto` is the only mode with a threshold;
 * an explicit choice is the user's call even when it collapses to one group,
 * which `buildClusterView` then declines to do (see `MIN_CLUSTERS`).
 */
export function resolveClusterMode(mode: ClusterMode, nodeCount: number): ResolvedClusterMode {
  if (mode === 'off') return 'off';
  if (mode === 'module' || mode === 'language') return mode;
  return nodeCount > CLUSTER_THRESHOLD ? 'module' : 'off';
}

/** Last two segments of a path: `a/b/c/d` -> `c/d`. */
const tailSegments = (path: string, keep: number): string => {
  const parts = path.split(/[\\/]+/).filter(Boolean);
  return parts.slice(-keep).join('/');
};

const parentDir = (file: string): string => {
  const cut = Math.max(file.lastIndexOf('/'), file.lastIndexOf('\\'));
  return cut <= 0 ? '' : file.slice(0, cut);
};

/**
 * The bucket a node belongs to.
 *
 * The backend already aggregates two levels of its own — `community:` nodes
 * and `dir:` nodes — and those are honoured as-is: re-grouping a community
 * by its (absent) file would throw away the grouping the indexer computed.
 * Everything else falls back to the file's module, then to its node type, so
 * every loaded node lands in exactly one bucket and none is silently dropped.
 */
export function clusterKeyOf(node: GraphNode, mode: ResolvedClusterMode): string {
  const kind = idKind(node.id);
  if (kind === 'community') return node.id;
  if (kind === 'dir') return node.id;

  const meta = (node.metadata ?? {}) as Record<string, unknown>;
  if (mode === 'language') {
    const lang = languageOf(node);
    return lang === 'other' ? `lang:${node.node_type || 'node'}` : lang;
  }

  const path = node.file ?? (typeof meta.path === 'string' ? (meta.path as string) : '');
  if (path) {
    const dir = parentDir(path);
    return dir ? tailSegments(dir, 2) : tailSegments(path, 1);
  }
  return node.node_type ? `type:${node.node_type}` : 'unfiled';
}

/** Human name for a bucket: a directory reads as itself, a type gets a plural. */
export function clusterLabelOf(key: string): string {
  if (key.startsWith('type:')) return `${key.slice('type:'.length)}s`;
  if (key.startsWith('lang:')) return key.slice('lang:'.length);
  if (key.startsWith('dir:')) return tailSegments(key.slice('dir:'.length), 2);
  if (key.startsWith('community:')) return `community ${key.slice('community:'.length)}`;
  return key;
}

/**
 * A collapsed edge: a real `GraphEdge` plus how many real edges it stands for.
 * The backend has no `weight` — this only ever exists on a client-side
 * projection, so it is additive and `GraphEdge` stays untouched.
 */
export interface ClusterEdge extends GraphEdge {
  weight: number;
}

export interface ClusterView {
  /** Either real nodes (drilled in) or synthesised super-nodes. */
  nodes: GraphNode[];
  /** Real edges, or collapsed cross-cluster edges. Never both invented. */
  edges: ClusterEdge[];
  /** clusterId (or nodeId, when drilled) -> the ids it stands for. */
  members: Map<string, string[]>;
  /** Edges that were collapsed *into* the nodes rather than drawn. */
  internalEdges: number;
  /** Cross-cluster edges, before they were collapsed per pair. */
  crossEdges: number;
}

const emptyView = (): ClusterView => ({
  nodes: [],
  edges: [],
  members: new Map(),
  internalEdges: 0,
  crossEdges: 0,
});

const clusterIdOf = (key: string): string => `${CLUSTER_PREFIX}${key}`;

/** The bucket key of a rendered element id - the inverse of `clusterIdOf`. */
export const clusterKeyOfId = (elementId: string): string =>
  elementId.slice(CLUSTER_PREFIX.length);

/**
 * The one place that decides what the canvas draws.
 *
 * The controller and the list beside it both call this rather than each
 * re-deriving it: two copies of "what is on screen" drift the moment one of them
 * is edited, and the failure mode is a list of files next to a canvas of
 * modules. `null` means "draw the loaded set as it is".
 *
 * `searching` suspends grouping outright. A search names specific files, and a
 * file inside a bubble is a result the user cannot see, cannot select and
 * cannot read - the exact thing they searched for, hidden by the feature that
 * was meant to help.
 */
export function projectGraph(
  nodes: GraphNode[],
  edges: GraphEdge[],
  view: { cluster: ClusterMode; drilled: string | null; searching?: boolean },
): ClusterView | null {
  if (nodes.length === 0 || edges.length === 0) return null;
  if (view.searching) return null;
  const mode = resolveClusterMode(view.cluster, nodes.length);
  if (mode === 'off') return null;
  if (!view.drilled) return buildClusterView(nodes, edges, mode);
  // The bucket can be collapsed away under us; grouping is the honest
  // fallback and beats an empty canvas.
  return buildDrilledView(nodes, edges, mode, view.drilled) ?? buildClusterView(nodes, edges, mode);
}

/**
 * Collapse the loaded set into one node per bucket.
 *
 * Returns `null` when grouping would not help — fewer than `MIN_CLUSTERS`
 * buckets, or no edges at all (the orphan state is the empty card's job, not
 * five circles in a ring). `null` means "draw the raw set", which is what the
 * controller checks to decide whether the view transform is active.
 */
export function buildClusterView(
  nodes: GraphNode[],
  edges: GraphEdge[],
  mode: ResolvedClusterMode,
): ClusterView | null {
  if (mode === 'off' || nodes.length === 0 || edges.length === 0) return null;

  const keyOf = new Map<string, string>();
  const groups = new Map<string, { label: string; nodes: GraphNode[]; languages: Map<string, number>; cycle: boolean }>();
  for (const node of nodes) {
    const key = clusterKeyOf(node, mode);
    keyOf.set(node.id, key);
    const hit = groups.get(key) ?? {
      label: clusterLabelOf(key),
      nodes: [],
      languages: new Map<string, number>(),
      cycle: false,
    };
    hit.nodes.push(node);
    const lang = languageOf(node);
    hit.languages.set(lang, (hit.languages.get(lang) ?? 0) + 1);
    const meta = (node.metadata ?? {}) as Record<string, unknown>;
    if (meta.in_cycle === true || (typeof meta.in_cycle_count === 'number' && meta.in_cycle_count > 0)) {
      hit.cycle = true;
    }
    groups.set(key, hit);
  }
  if (groups.size < MIN_CLUSTERS) return null;

  // Dominant language per bucket: what a reader expects a module's colour to
  // mean, and it keeps the language legend meaningful after grouping.
  const dominant = (counts: Map<string, number>): string => {
    let best = 'other';
    let n = -1;
    for (const [lang, count] of counts) {
      if (lang !== 'other' && count > n) {
        best = lang;
        n = count;
      }
    }
    return best;
  };

  const view = emptyView();
  for (const [key, hit] of groups) {
    const id = clusterIdOf(key);
    view.members.set(id, hit.nodes.map((n) => n.id));
    view.nodes.push({
      id,
      label: hit.label,
      node_type: CLUSTER_NODE_TYPE,
      metadata: {
        member_count: hit.nodes.length,
        language: dominant(hit.languages),
        cluster_key: key,
        cluster_mode: mode,
        in_cycle: hit.cycle,
      },
    });
  }

  // One edge per *pair* of buckets, keeping the most frequent real kind and
  // the real edge it came from: `weight` is how many relationships collapsed.
  const pairs = new Map<string, { weight: number; kinds: Map<string, number> }>();
  for (const edge of edges) {
    const from = keyOf.get(edge.source);
    const to = keyOf.get(edge.target);
    if (!from || !to) continue;
    if (from === to) {
      view.internalEdges += 1;
      continue;
    }
    view.crossEdges += 1;
    const pairId = from < to ? `${from}|${to}` : `${to}|${from}`;
    const hit = pairs.get(pairId) ?? { weight: 0, kinds: new Map<string, number>() };
    hit.weight += 1;
    hit.kinds.set(edge.kind, (hit.kinds.get(edge.kind) ?? 0) + 1);
    pairs.set(pairId, hit);
  }

  for (const [pairId, hit] of pairs) {
    const [from, to] = pairId.split('|');
    // The dominant kind is decided once per collapsed edge. Recomputing it on
    // every real edge was O(real edges x distinct kinds) for a value that only
    // matters after the loop.
    let kind = 'other';
    let best = 0;
    for (const [candidate, count] of hit.kinds) {
      if (count > best) {
        best = count;
        kind = candidate;
      }
    }
    view.edges.push({ source: clusterIdOf(from), target: clusterIdOf(to), kind, weight: hit.weight });
  }
  view.nodes.sort((a, b) => a.label.localeCompare(b.label));
  return view;
}

/**
 * One level of drill-in: the chosen bucket's members come back as themselves,
 * and every *other* bucket that touches them stays collapsed so the reader can
 * see both "what is in here" and "who talks to it" in one frame.
 *
 * `null` when the bucket is gone (a collapse or a reload retired it) — the
 * controller then falls back to the grouped view instead of an empty canvas.
 */
export function buildDrilledView(
  nodes: GraphNode[],
  edges: GraphEdge[],
  mode: ResolvedClusterMode,
  key: string,
): ClusterView | null {
  if (mode === 'off' || nodes.length === 0) return null;
  const keyOf = new Map<string, string>();
  for (const node of nodes) keyOf.set(node.id, clusterKeyOf(node, mode));
  const inside = new Set(nodes.filter((n) => keyOf.get(n.id) === key).map((n) => n.id));
  if (inside.size === 0) return null;

  const otherKeys = new Set<string>();
  const keptEdges: ClusterEdge[] = [];
  for (const edge of edges) {
    const fromInside = inside.has(edge.source);
    const toInside = inside.has(edge.target);
    const weight = edgeWeight(edge);
    if (fromInside && toInside) {
      keptEdges.push({ ...edge, weight });
      continue;
    }
    if (!fromInside && !toInside) continue;
    const outsideId = fromInside ? edge.target : edge.source;
    const outsideKey = keyOf.get(outsideId);
    if (!outsideKey || outsideKey === key) continue;
    otherKeys.add(outsideKey);
    // The neighbour stays a super-node; the endpoint is rewritten onto it.
    keptEdges.push({
      ...edge,
      source: fromInside ? edge.source : clusterIdOf(outsideKey),
      target: toInside ? edge.target : clusterIdOf(outsideKey),
      weight,
    });
  }

  const view = emptyView();

  // How much of the drilled bucket each neighbour actually touches: the number
  // of real edges leaving the module, which is the number worth sizing by.
  const neighbours = new Map<string, number>();
  for (const edge of keptEdges) {
    for (const endpoint of [edge.source, edge.target]) {
      if (!isClusterId(endpoint)) continue;
      const partner = endpoint === edge.source ? edge.target : edge.source;
      if (isClusterId(partner)) continue;
      neighbours.set(endpoint, (neighbours.get(endpoint) ?? 0) + 1);
    }
  }
  for (const k of otherKeys) {
    const id = clusterIdOf(k);
    view.members.set(id, []);
    view.nodes.push({
      id,
      label: clusterLabelOf(k),
      node_type: CLUSTER_NODE_TYPE,
      metadata: {
        member_count: neighbours.get(id) ?? 1,
        cluster_key: k,
        cluster_mode: mode,
        neighbour_of: key,
      },
    });
  }
  for (const node of nodes) {
    if (!inside.has(node.id)) continue;
    view.members.set(node.id, [node.id]);
    view.nodes.push(node);
  }

  // Collapse the edges between the neighbour clusters so the drilled view does
  // not re-introduce the scribble it was opened to escape.
  const pairCounts = new Map<string, number>();
  for (const edge of keptEdges) {
    if (isClusterId(edge.source) && isClusterId(edge.target) && edge.source !== edge.target) {
      const pair = edge.source < edge.target ? `${edge.source}|${edge.target}` : `${edge.target}|${edge.source}`;
      pairCounts.set(pair, (pairCounts.get(pair) ?? 0) + 1);
    }
  }
  const seen = new Set<string>();
  for (const edge of keptEdges) {
    if (isClusterId(edge.source) && isClusterId(edge.target)) {
      if (edge.source === edge.target) {
        view.internalEdges += 1;
        continue;
      }
      const pair = edge.source < edge.target ? `${edge.source}|${edge.target}` : `${edge.target}|${edge.source}`;
      if (seen.has(pair)) continue;
      seen.add(pair);
      view.crossEdges += 1;
      view.edges.push({ ...edge, weight: pairCounts.get(pair) ?? 1 });
      continue;
    }
    view.crossEdges += 1;
    view.edges.push(edge);
  }
  return view;
}