/**
 * Bounds on the graph's expensive paths.
 *
 * Three things this pins, each one a real cost that a correctness-only test
 * would never see:
 *
 *  - `topKByDegree` must agree exactly with sort-then-slice, because it
 *    replaced that expression to avoid sorting the whole loaded set on every
 *    paint;
 *  - the first drawing of a large raw graph is capped and grows on demand, so
 *    loading a 30k-node index cannot try to render all of it at once;
 *  - ownership and per-node request slices are bounded: a collapse removes the
 *    node's slice instead of leaving an idle tombstone, and a root reload
 *    retires every drill slice.
 *
 * The host is a recording fake (the same shape `graphController.test.ts`
 * uses): what is asserted is what reached the canvas, not how it painted.
 */
import { describe, it, expect, vi } from 'vitest';
import type { GraphEdge, GraphJson, GraphNode } from '../../../lib/api/memory';
import {
  GraphController,
  LAZY_NODE_BATCH,
  type GraphFetch,
  type GraphHost,
  type GraphViewClasses,
} from '../graph/graphController';
import { degreesOf, topKBy, topKByDegree } from '../graph/graphModel';
import type { GraphElement } from '../graph/graphModel';
import type { Viewport } from '../graph/graphTypes';

const node = (id: string, over: Partial<GraphNode> = {}): GraphNode => ({
  id,
  label: id,
  node_type: 'file',
  metadata: {},
  ...over,
});
const edge = (source: string, target: string, kind = 'imports'): GraphEdge => ({ source, target, kind });
const graph = (nodes: GraphNode[], edges: GraphEdge[] = []): GraphJson => ({ nodes, edges, groups: [] });

function makeHost() {
  const replaced: GraphElement[][] = [];
  const host: GraphHost = {
    addElements: () => {},
    removeElements: () => {},
    replaceElements: (els) => replaced.push(els),
    applyViewClasses: (_view: GraphViewClasses) => {},
    addClass: () => {},
    removeClass: () => {},
    centreNode: () => {},
    viewport: (): Viewport => ({ pan: { x: 0, y: 0 }, zoom: 1 }),
    setViewport: () => {},
    fit: () => {},
    relayout: () => {},
  };
  const drawnNodes = () =>
    replaced[replaced.length - 1]?.filter((e) => e.group === 'nodes').length ?? 0;
  return { host, replaced, drawnNodes };
}

const makeFetch = (over: Partial<GraphFetch> = {}): GraphFetch => ({
  overview: vi.fn(async () => graph([])),
  expand: vi.fn(async () => graph([])),
  search: vi.fn(async () => graph([])),
  ...over,
});

describe('topKByDegree', () => {
  const nodes = Array.from({ length: 500 }, (_, i) => node(`n${i}`));
  const degree = new Map(nodes.map((n, i) => [n.id, (i * 7) % 13]));

  it('agrees exactly with sort-then-slice', () => {
    for (const k of [1, 8, 48, 200, 500, 900]) {
      const expected = [...nodes]
        .sort((a, b) => (degree.get(b.id) ?? 0) - (degree.get(a.id) ?? 0) || a.id.localeCompare(b.id))
        .slice(0, k)
        .map((n) => n.id);
      expect(topKByDegree(nodes, degree, k).map((n) => n.id), `k=${k}`).toEqual(expected);
    }
  });

  it('returns nothing for a zero budget', () => {
    expect(topKByDegree(nodes, degree, 0)).toEqual([]);
  });

  it('keeps ties in their original order', () => {
    const items = [{ id: 'a' }, { id: 'b' }, { id: 'c' }];
    const score = new Map([['a', 1], ['b', 1], ['c', 2]]);
    // Strict `better`: equal scores never displace an earlier item.
    expect(topKBy(items, (x, y) => (score.get(x.id) ?? 0) > (score.get(y.id) ?? 0), 2).map((i) => i.id)).toEqual(['c', 'a']);
  });
});

describe('bounded drawing', () => {
  const many = (n: number) => {
    const nodes = Array.from({ length: n }, (_, i) => node(`f:${i}`, { file: `src/f${i}.ts` }));
    const edges = nodes.slice(1).map((n, i) => edge(nodes[i].id, n.id));
    return { nodes, edges };
  };

  it('caps the first raw drawing and grows it on demand', async () => {
    const { nodes, edges } = many(500);
    const { host, drawnNodes } = makeHost();
    const controller = new GraphController(makeFetch({ overview: vi.fn(async () => graph(nodes, edges)) }), host, 'd');
    await controller.load('d');
    // 500 nodes would group; the cap is about the raw drawing.
    controller.setClusterMode('off');

    expect(controller.drawnSummary()).toEqual({ shown: LAZY_NODE_BATCH, total: 500, hasMore: true });
    expect(drawnNodes()).toBeLessThanOrEqual(LAZY_NODE_BATCH);

    controller.loadMore();
    expect(controller.drawnSummary()).toMatchObject({ shown: LAZY_NODE_BATCH * 2, hasMore: true });
    expect(drawnNodes()).toBeLessThanOrEqual(LAZY_NODE_BATCH * 2);
  });

  it('drops a collapsed node\'s slice instead of keeping an idle one', async () => {
    const { host } = makeHost();
    const controller = new GraphController(
      makeFetch({
        overview: vi.fn(async () => graph([node('hub'), node('seed')], [edge('hub', 'seed')])),
        expand: vi.fn(async () => graph([node('hub'), node('f:a')], [edge('hub', 'f:a')])),
      }),
      host,
      'd',
    );
    await controller.load('d');
    await controller.expand('hub');
    expect(controller.getState().expands.hub?.status).toBe('ready');

    controller.collapse('hub');
    expect(controller.getState().expands.hub).toBeUndefined();
  });

  it('retires every drill slice on a root reload', async () => {
    const { host } = makeHost();
    const controller = new GraphController(
      makeFetch({
        overview: vi.fn(async () => graph([node('hub'), node('seed')], [edge('hub', 'seed')])),
        expand: vi.fn(async () => graph([node('hub'), node('f:a')], [edge('hub', 'f:a')])),
      }),
      host,
      'd',
    );
    await controller.load('d');
    await controller.expand('hub');
    await controller.refresh();
    expect(controller.getState().expands).toEqual({});
  });

  it('merges ownership for a large neighbourhood without losing a shared element', async () => {
    const { host } = makeHost();
    const many = Array.from({ length: 3000 }, (_, i) => node(`f:${i}`));
    const manyEdges = many.map((n) => edge('hub', n.id));
    const controller = new GraphController(
      makeFetch({
        overview: vi.fn(async () => graph([node('hub'), node('seed')], [edge('hub', 'seed')])),
        expand: vi.fn(async () => graph([node('hub'), ...many], manyEdges)),
      }),
      host,
      'd',
    );
    await controller.load('d');
    await controller.expand('hub');

    const owners = controller.getState().nodeOwners;
    expect(owners['f:0']).toEqual(['hub']);
    expect(controller.getState().nodes).toHaveLength(3002);
    // Degrees from the whole loaded edge set, so the ranking has real input.
    expect(degreesOf(controller.getState().edges).get('hub')).toBe(3001);
  });
});
