/**
 * Client-side aggregation.
 *
 * The contract this file pins down is that grouping never *invents* anything:
 * a module node is a count of real nodes, a module edge is a real edge
 * collapsed, and an edge inside a module is counted rather than drawn. That is
 * the difference between an overview and a lie - a graph that shows twelve
 * modules and their 1,143 relationships has to be traceable back to the 150
 * nodes and 1,143 edges the index actually holds.
 *
 * The second contract is reversibility: a drill-in puts one bucket's members
 * back as themselves and leaves every other bucket collapsed, and `null` says
 * "that bucket is gone" rather than returning an empty canvas.
 */
import { describe, it, expect } from 'vitest';
import type { GraphEdge, GraphJson, GraphNode } from '../../../lib/api/memory';
import {
  CLUSTER_THRESHOLD,
  MIN_CLUSTERS,
  buildClusterView,
  buildDrilledView,
  clusterKeyOf,
  clusterLabelOf,
  edgeWeight,
  isClusterId,
  projectGraph,
  resolveClusterMode,
} from '../graph/graphCluster';

const node = (id: string, over: Partial<GraphNode> = {}): GraphNode => ({
  id,
  label: id,
  node_type: 'file',
  metadata: {},
  ...over,
});
const edge = (source: string, target: string, kind = 'imports'): GraphEdge => ({ source, target, kind });

/** `perModule` files in each of `modules` directories, wired into one ring. */
function project(perModule: number, modules: number): GraphJson {
  const nodes: GraphNode[] = [];
  const edges: GraphEdge[] = [];
  for (let m = 0; m < modules; m += 1) {
    for (let i = 0; i < perModule; i += 1) {
      nodes.push(node(`m${m}:f${i}`, { file: `frontend/src/area${m}/deep/file${i}.ts` }));
    }
  }
  // Each module imports the next, so every module has exactly one neighbour.
  for (let m = 0; m < modules; m += 1) {
    edges.push(edge(`m${m}:f0`, `m${(m + 1) % modules}:f0`, 'imports'));
    for (let i = 1; i < perModule; i += 1) edges.push(edge(`m${m}:f0`, `m${m}:f${i}`, 'uses'));
  }
  return { nodes, edges, groups: [] };
}

describe('cluster keys', () => {
  it('buckets a file by the last two segments of its directory', () => {
    expect(clusterKeyOf(node('a', { file: 'frontend/src/area0/deep/file1.ts' }), 'module')).toBe('area0/deep');
    expect(clusterKeyOf(node('b', { file: 'src/main.rs' }), 'module')).toBe('src');
    expect(clusterKeyOf(node('c', { file: 'main.rs' }), 'module')).toBe('main.rs');
  });

  it('keeps the grouping the indexer already computed', () => {
    // A community and a directory node are the index's own aggregates;
    // re-bucketing them by a file they do not have would throw that work away.
    expect(clusterKeyOf(node('community:7', { node_type: 'community' }), 'module')).toBe('community:7');
    expect(clusterKeyOf(node('dir:src/graph'), 'module')).toBe('dir:src/graph');
    expect(clusterLabelOf('dir:src/graph')).toBe('src/graph');
    expect(clusterLabelOf('community:7')).toBe('community 7');
  });

  it('buckets by language when that is the grouping', () => {
    expect(clusterKeyOf(node('a', { file: 'src/a.rs' }), 'language')).toBe('rust');
    expect(clusterKeyOf(node('b', { file: 'src/a.py' }), 'language')).toBe('python');
    // Nothing recognisable: bucketed by its own kind rather than dropped.
    expect(clusterKeyOf(node('c', { node_type: 'plan' }), 'language')).toBe('lang:plan');
  });

  it('buckets a node with no file by its type', () => {
    expect(clusterKeyOf(node('c', { node_type: 'symbol' }), 'module')).toBe('type:symbol');
    expect(clusterLabelOf('type:symbol')).toBe('symbols');
  });
});

describe('when to group', () => {
  it('groups automatically only once the set is big enough to need it', () => {
    expect(resolveClusterMode('auto', CLUSTER_THRESHOLD)).toBe('off');
    expect(resolveClusterMode('auto', CLUSTER_THRESHOLD + 1)).toBe('module');
    expect(resolveClusterMode('off', 5_000)).toBe('off');
    expect(resolveClusterMode('language', 5_000)).toBe('language');
  });
});

describe('the grouped view', () => {
  const { nodes, edges } = project(8, 4);
  const view = buildClusterView(nodes, edges, 'module');

  it('is one node per module, sized by what it holds', () => {
    expect(view).not.toBeNull();
    expect(view?.nodes).toHaveLength(MIN_CLUSTERS + 1);
    for (const n of view?.nodes ?? []) {
      expect(n.node_type).toBe('cluster');
      expect((n.metadata as Record<string, unknown>).member_count).toBe(8);
      expect(isClusterId(n.id)).toBe(true);
    }
    // Every member is accounted for, and every member is a real node id.
    const members = [...(view?.members.values() ?? [])].flat();
    expect(members).toHaveLength(nodes.length);
    expect(new Set(members)).toEqual(new Set(nodes.map((n) => n.id)));
  });

  it('collapses relationships instead of inventing them', () => {
    // Four modules in a ring: four cross-module edges, one per pair, plus one
    // edge per module for the seven internal relationships that are counted.
    expect(view?.crossEdges).toBe(4);
    expect(view?.internalEdges).toBe(4 * 7);
    expect(view?.edges).toHaveLength(4);
    for (const e of view?.edges ?? []) {
      expect(isClusterId(e.source)).toBe(true);
      expect(isClusterId(e.target)).toBe(true);
      expect(e.weight).toBe(1);
    }
    // Nothing is drawn for what happens inside a module: that is the scribble
    // this view exists to not have.
    const drawnEdges = (view?.edges ?? []).filter((e) => e.source === e.target);
    expect(drawnEdges).toEqual([]);
  });

  it('counts the relationships a collapsed edge stands for', () => {
    // Everything happens inside a module: nothing is drawn, and the count is
    // not lost either.
    const internal = buildClusterView(nodes, edges.filter((e) => e.kind === 'uses'), 'module');
    expect(internal?.edges).toHaveLength(0);
    expect(internal?.internalEdges).toBe(28);
    expect(internal?.crossEdges).toBe(0);

    const both = buildClusterView(
      [
        node('a', { file: 'src/x/one.ts' }),
        node('b', { file: 'src/x/two.ts' }),
        node('c', { file: 'src/y/three.ts' }),
        node('d', { file: 'src/y/four.ts' }),
        // A third module, so the grouping is worth doing at all.
        node('e', { file: 'src/z/five.ts' }),
      ],
      [edge('a', 'b', 'uses'), edge('a', 'c', 'imports'), edge('b', 'c', 'uses'), edge('a', 'd', 'uses'), edge('a', 'e', 'references')],
      'module',
    );
    expect(both?.crossEdges).toBe(4);
    expect(both?.internalEdges).toBe(1);
    // `src/x` and `src/y`, one edge between them carrying all three of theirs;
    // `src/z` gets its own, because there is only the one.
    expect(both?.edges).toHaveLength(2);
    const xy = (both?.edges ?? []).find((e) => !e.target.startsWith('cluster:src/z') && e.source.startsWith('cluster:src/x'));
    expect(edgeWeight(xy!)).toBe(3);
    // A backend edge counts one.
    expect(edgeWeight(edge('a', 'b'))).toBe(1);
  });

  it('declines to group when grouping would hide more than it shows', () => {
    // Two groups is one group and a leftover.
    expect(buildClusterView(nodes, edges, 'module')).not.toBeNull();
    const two = buildClusterView(
      [node('a', { file: 'src/x/one.ts' }), node('b', { file: 'src/y/two.ts' })],
      [edge('a', 'b')],
      'module',
    );
    expect(two).toBeNull();
    // And there is nothing to connect in an orphan state.
    expect(buildClusterView([node('a')], [], 'module')).toBeNull();
    expect(buildClusterView([], [], 'module')).toBeNull();
  });
});

describe('the drilled view', () => {
  const { nodes, edges } = project(8, 4);
  const view = buildDrilledView(nodes, edges, 'module', 'area0/deep');

  it('opens one module and leaves its neighbours collapsed', () => {
    expect(view).not.toBeNull();
    const ids = view?.nodes.map((n) => n.id) ?? [];
    // The eight files, as themselves.
    expect(ids.filter((id) => !isClusterId(id))).toHaveLength(8);
    // And the two modules it talks to - a ring of four, so two neighbours -
    // still one node each.
    expect(ids.filter((id) => isClusterId(id))).toHaveLength(2);
  });

  it('keeps the relationships that cross the boundary, and only those', () => {
    const drawn = view?.edges ?? [];
    // Seven relationships inside the module and two that leave it. Both are
    // real edges, drawn between one file and one collapsed neighbour.
    expect(drawn.filter((e) => !isClusterId(e.source) && !isClusterId(e.target))).toHaveLength(7);
    expect(drawn.filter((e) => isClusterId(e.source) || isClusterId(e.target))).toHaveLength(2);
    // Edges between two modules the user cannot see are not drawn: the whole
    // point of drilling in is to stop drawing the blob.
    expect(drawn.filter((e) => isClusterId(e.source) && isClusterId(e.target))).toHaveLength(0);
    expect(drawn.every((e) => e.source !== e.target)).toBe(true);
  });

  it('says so when the bucket is gone', () => {
    expect(buildDrilledView(nodes, edges, 'module', 'nowhere/at/all')).toBeNull();
  });

  it('falls back to the grouped view rather than an empty canvas', () => {
    const big = project(15, 4);
    expect(big.nodes).toHaveLength(60);
    const projected = projectGraph(big.nodes, big.edges, { cluster: 'auto', drilled: 'nowhere/at/all' });
    expect(projected?.nodes).toHaveLength(4);
    // The same request without a drill-in is the grouped view already.
    expect(projectGraph(big.nodes, big.edges, { cluster: 'auto', drilled: null })?.nodes).toHaveLength(4);
  });

  it('is `null` for the raw set, and the raw set is the answer then', () => {
    expect(projectGraph(nodes, edges, { cluster: 'off', drilled: null })).toBeNull();
    expect(projectGraph([node('a')], [], { cluster: 'auto', drilled: null })).toBeNull();
    expect(projectGraph([], [], { cluster: 'auto', drilled: null })).toBeNull();
  });

  it('stands down for a search, because a search names files', () => {
    const big = project(15, 4);
    expect(projectGraph(big.nodes, big.edges, { cluster: 'auto', drilled: null })).not.toBeNull();
    // A result inside a bubble is a result nobody can click or read.
    expect(projectGraph(big.nodes, big.edges, { cluster: 'auto', drilled: null, searching: true })).toBeNull();
  });
});