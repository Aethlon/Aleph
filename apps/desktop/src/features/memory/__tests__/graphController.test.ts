/**
 * The drill-down state machine.
 *
 * There is no canvas in jsdom, so the cytoscape core is replaced by a
 * `GraphHost` fake that records exactly which calls the controller makes. That
 * is the point: the contract this file pins down is "expand calls add, collapse
 * calls remove, and a reply that lost its race never reaches either".
 *
 * The three failure modes it exists to prevent, all of which produced the same
 * symptom in the old canvas view:
 *
 *  - **Stale replies.** Expand is async and rapid; a slow `graph_expand` that
 *    lands after the user collapsed the node must not re-add what was freed.
 *  - **Shared ownership.** Two communities can both reach the same file.
 *    Collapsing one of them must not take the file away from the other.
 *  - **Conflated empty states.** "Not indexed", "indexed but unconnected" and
 *    "search matched nothing" all rendered as the same blank panel.
 */
import { describe, it, expect, beforeEach, vi } from 'vitest';
import type { GraphEdge, GraphJson, GraphNode } from '../../../lib/api/memory';
import { DENSE_EDGE_COUNT, GRAPH_LOAD_TIMEOUT_MS, GraphController, deriveEmptyState, graphReducer, type GraphFetch, type GraphHost, type GraphViewClasses } from '../graph/graphController';
import { edgeRef, type GraphElement } from '../graph/graphModel';
import { initialGraphState, type Viewport } from '../graph/graphTypes';

// -- fixtures -----------------------------------------------------------------

const node = (id: string, over: Partial<GraphNode> = {}): GraphNode => ({
  id,
  label: id,
  node_type: id.startsWith('community:') ? 'community' : 'file',
  metadata: {},
  ...over,
});
const edge = (source: string, target: string, kind = 'imports'): GraphEdge => ({ source, target, kind });
const graph = (nodes: GraphNode[], edges: GraphEdge[] = []): GraphJson => ({ nodes, edges, groups: [] });

/** A promise the test resolves by hand, so ordering is the test's to choose. */
function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

// -- host fake ----------------------------------------------------------------

interface HostCalls {
  added: GraphElement[][];
  replaced: GraphElement[][];
  viewClasses: GraphViewClasses[];
  removed: { nodes: string[]; edges: string[] }[];
  addClass: { ids: string[]; cls: string }[];
  removeClass: { ids: string[]; classes: string[] }[];
  centred: string[];
  viewportsSet: Viewport[];
  relayouts: number;
  fits: number;
}

function makeHost() {
  const calls: HostCalls = {
    added: [],
    replaced: [],
    viewClasses: [],
    removed: [],
    addClass: [],
    removeClass: [],
    centred: [],
    viewportsSet: [],
    relayouts: 0,
    fits: 0,
  };
  let viewport: Viewport = { pan: { x: 0, y: 0 }, zoom: 1 };
  const host: GraphHost = {
    addElements: (els) => calls.added.push(els),
    replaceElements: (els) => calls.replaced.push(els),
    applyViewClasses: (view) => calls.viewClasses.push(view),
    removeElements: (nodes, edges) => calls.removed.push({ nodes, edges }),
    addClass: (ids, cls) => calls.addClass.push({ ids, cls }),
    removeClass: (ids, classes) => calls.removeClass.push({ ids, classes }),
    centreNode: (id) => calls.centred.push(id),
    viewport: () => viewport,
    setViewport: (v) => {
      viewport = v;
      calls.viewportsSet.push(v);
    },
    fit: () => {
      calls.fits += 1;
    },
    relayout: () => {
      calls.relayouts += 1;
    },
  };
  return { calls, host, move: (v: Viewport) => (viewport = v) };
}

const idsOf = (elements: GraphElement[]) => elements.filter((e) => e.group === 'nodes').map((e) => String(e.data.id)).sort();
const edgeIdsOf = (elements: GraphElement[]) => elements.filter((e) => e.group === 'edges').map((e) => String(e.data.id)).sort();
/**
 * Everything the host was asked to draw, across both mechanisms. The graph has
 * two: `addElements` diffs one drill-down onto the drawing, and
 * `replaceElements` rebuilds it when the *shape* changes (a grouping mode, a
 * drill-in, an orphan state). Which one ran is an implementation detail; that
 * the elements reached the host is the contract.
 */
const drawn = (calls: HostCalls) => [...calls.added.flat(), ...calls.replaced.flat()];

function makeFetch(over: Partial<GraphFetch> = {}): GraphFetch {
  return {
    overview: vi.fn(async () => graph([])),
    expand: vi.fn(async () => graph([])),
    search: vi.fn(async () => graph([])),
    ...over,
  };
}

// -- load ---------------------------------------------------------------------

describe('graph load', () => {
  it('loads the bounded root graph and asks the host to fit it', async () => {
    const { calls, host } = makeHost();
    const fetch = makeFetch({ overview: vi.fn(async () => graph([node('community:1'), node('community:2')], [edge('community:1', 'community:2')])) });
    const controller = new GraphController(fetch, host, 'C:/proj');

    await controller.load('C:/proj');

    expect(fetch.overview).toHaveBeenCalledWith('C:/proj');
    const state = controller.getState();
    expect(state.nodes).toHaveLength(2);
    expect(state.overview.status).toBe('ready');
    expect(calls.fits).toBe(1);
    expect(idsOf(drawn(calls))).toEqual(['community:1', 'community:2']);
    // The client never asks for more than the root: there is no load-all path.
    expect(Object.keys(fetch)).toEqual(['overview', 'expand', 'search']);
  });

  it('reports a failure instead of showing an empty graph', async () => {
    const { host } = makeHost();
    const controller = new GraphController(makeFetch({ overview: vi.fn(async () => { throw new Error('no database'); }) }), host, 'd');
    await controller.load('d');
    expect(controller.getState().overview).toMatchObject({ status: 'error', error: expect.stringContaining('no database') });
  });

  it('says a silent read is taking too long, and still accepts its late answer', async () => {
    // A cold graph derivation is seconds of whole-index work. The panel must
    // not sit on "loading" forever, but a slow answer is not a failed one: the
    // timeout is a status, and the real reply replaces it when it lands.
    vi.useFakeTimers();
    try {
      const { host } = makeHost();
      const slow = deferred<GraphJson>();
      const controller = new GraphController(makeFetch({ overview: () => slow.promise }), host, 'd');
      const load = controller.load('d');

      await vi.advanceTimersByTimeAsync(GRAPH_LOAD_TIMEOUT_MS);
      expect(controller.getState().overview.status).toBe('error');
      expect(controller.getState().overview.error).toContain('has not answered');

      slow.resolve(graph([node('community:1')]));
      await load;
      expect(controller.getState().overview.status).toBe('ready');
      expect(controller.getState().nodes.map((n) => n.id)).toEqual(['community:1']);
    } finally {
      vi.useRealTimers();
    }
  });

  it('discards a root load that lost the race to a newer one', async () => {
    const { host, calls } = makeHost();
    const slow = deferred<GraphJson>();
    const fast = deferred<GraphJson>();
    const fetch = makeFetch({
      overview: vi.fn().mockReturnValueOnce(slow.promise).mockReturnValueOnce(fast.promise),
    });
    const controller = new GraphController(fetch, host, 'd');

    const first = controller.load('d');
    const second = controller.load('d');
    fast.resolve(graph([node('community:new')]));
    await second;
    slow.resolve(graph([node('community:stale')]));
    await first;

    expect(controller.getState().nodes.map((n) => n.id)).toEqual(['community:new']);
    expect(calls.added.flat().map((e) => String(e.data.id))).not.toContain('community:stale');
  });

  it('drops a reply that arrived after the project changed', async () => {
    const { host } = makeHost();
    const pending = deferred<GraphJson>();
    const overview = vi.fn().mockReturnValueOnce(pending.promise).mockResolvedValueOnce(graph([]));
    const controller = new GraphController(makeFetch({ overview }), host, 'a');
    const run = controller.load('a');
    await controller.load('b');
    pending.resolve(graph([node('community:from-a')]));
    await run;
    expect(controller.getState().dir).toBe('b');
    expect(controller.getState().nodes.map((n) => n.id)).toEqual([]);
  });

  it('refresh replaces the loaded set instead of stacking on top of it', async () => {
    const { calls, host } = makeHost();
    const overview = vi
      .fn()
      .mockResolvedValueOnce(graph([node('community:old')], [edge('community:old', 'community:gone')]))
      .mockResolvedValueOnce(graph([node('community:new')]));
    const controller = new GraphController(makeFetch({ overview }), host, 'd');
    await controller.load('d');
    calls.removed.length = 0;
    calls.added.length = 0;
    calls.replaced.length = 0;

    await controller.refresh();

    expect(controller.getState().nodes.map((n) => n.id)).toEqual(['community:new']);
    // The stale community and the edge to it are removed, not left behind.
    expect(calls.removed[0].nodes).toEqual(['community:old']);
    expect(calls.removed[0].edges).toEqual(['imports|community:old|community:gone']);
    expect(idsOf(drawn(calls))).toEqual(['community:new']);
    expect(controller.getState().trail).toEqual([]);
  });
});

// -- drill-down ---------------------------------------------------------------

describe('drill-down', () => {
  beforeEach(() => {
    vi.useRealTimers();
  });

  it('adds one hop, centres the node, and records the pre-drill viewport', async () => {
    const { calls, host, move } = makeHost();
    const fetch = makeFetch({
      overview: vi.fn(async () => graph([node('community:1')])),
      expand: vi.fn(async () => graph([node('community:1'), node('f:a'), node('f:b')], [edge('community:1', 'f:a'), edge('community:1', 'f:b')])),
    });
    const controller = new GraphController(fetch, host, 'd');
    await controller.load('d');
    move({ pan: { x: 120, y: -40 }, zoom: 1.75 });

    await controller.expand('community:1');

    const state = controller.getState();
    expect(state.nodes.map((n) => n.id)).toEqual(['community:1', 'f:a', 'f:b']);
    expect(state.trail).toHaveLength(1);
    expect(state.trail[0]).toMatchObject({ nodeId: 'community:1', viewport: { pan: { x: 120, y: -40 }, zoom: 1.75 } });
    expect(state.focus).toBe('community:1');
    expect(calls.centred).toEqual(['community:1']);
    // The host ends up holding exactly the loaded set: the node that was
    // already known is not duplicated by the drill-down. This went from one hop
    // as an `addElements` diff to one rebuild when the loaded set crossed from
    // "no relationships" into a drawable one, because from the diff's point of
    // view nothing had been added - the node it already knew about had never
    // been drawn.
    expect(calls.added).toEqual([]);
    expect(calls.replaced[0]).toEqual([]);
    expect(idsOf(calls.replaced[1])).toEqual(['community:1', 'f:a', 'f:b']);
    expect(edgeIdsOf(calls.replaced[1])).toEqual(['edge:imports|community:1|f:a', 'edge:imports|community:1|f:b']);
  });

  it('marks the node as pending while its expansion is in flight', async () => {
    const { calls, host } = makeHost();
    const pending = deferred<GraphJson>();
    const controller = new GraphController(
      makeFetch({ overview: vi.fn(async () => graph([node('community:1')])), expand: vi.fn(() => pending.promise) }),
      host,
      'd',
    );
    await controller.load('d');

    const run = controller.expand('community:1');
    expect(calls.addClass).toContainEqual({ ids: ['community:1'], cls: 'haru-pending' });
    expect(controller.getState().expands['community:1'].status).toBe('loading');

    pending.resolve(graph([node('community:1'), node('f:a')], [edge('community:1', 'f:a')]));
    await run;

    expect(calls.removeClass).toContainEqual({ ids: ['community:1'], classes: ['haru-pending'] });
    expect(calls.addClass).toContainEqual({ ids: ['community:1'], cls: 'haru-expanded' });
  });

  it('marks a dead end as a leaf instead of pretending it is still loading', async () => {
    const { calls, host } = makeHost();
    const controller = new GraphController(
      makeFetch({ overview: vi.fn(async () => graph([node('f:leaf')])), expand: vi.fn(async () => graph([node('f:leaf')])) }),
      host,
      'd',
    );
    await controller.load('d');
    const addsAfterLoad = calls.added.length;
    await controller.expand('f:leaf');
    expect(calls.addClass).toContainEqual({ ids: ['f:leaf'], cls: 'haru-leaf' });
    // A dead end adds nothing at all - not an empty batch, nothing.
    expect(calls.added.length).toBe(addsAfterLoad);
  });

  it('drops an edge whose endpoint the response did not include', async () => {
    const { host } = makeHost();
    const controller = new GraphController(
      makeFetch({
        overview: vi.fn(async () => graph([node('a')])),
        // `b` is referenced by an edge but never sent, so the edge is unusable.
        expand: vi.fn(async () => graph([node('a')], [edge('a', 'ghost')])),
      }),
      host,
      'd',
    );
    await controller.load('d');
    await controller.expand('a');
    expect(controller.getState().edges).toHaveLength(0);
  });
});

// -- collapse / back ----------------------------------------------------------

describe('collapse and back', () => {
  const twoLevel = () => {
    const { calls, host, move } = makeHost();
    const fetch = makeFetch({
      overview: vi.fn(async () => graph([node('community:1'), node('community:2')], [edge('community:1', 'community:2')])),
      expand: vi.fn(async (_d: string, id: string) =>
        id === 'community:1'
          ? graph([node('community:1'), node('f:a'), node('f:shared')], [edge('community:1', 'f:a'), edge('community:1', 'f:shared')])
          : graph([node('community:2'), node('f:b'), node('f:shared')], [edge('community:2', 'f:b'), edge('community:2', 'f:shared')]),
      ),
    });
    return { calls, host, fetch, move };
  };

  it('removes exactly what the collapsed level added', async () => {
    const { calls, host, fetch } = twoLevel();
    const controller = new GraphController(fetch, host, 'd');
    await controller.load('d');
    await controller.expand('community:1');
    calls.removed.length = 0;

    controller.collapse('community:1');

    expect(calls.removed).toEqual([{ nodes: ['f:a', 'f:shared'], edges: ['imports|community:1|f:a', 'imports|community:1|f:shared'] }]);
    expect(controller.getState().nodes.map((n) => n.id).sort()).toEqual(['community:1', 'community:2']);
    expect(calls.removeClass).toContainEqual({ ids: ['community:1'], classes: ['haru-expanded', 'haru-leaf', 'haru-pending'] });
  });

  it('keeps an element another level also contributed', async () => {
    const { host, fetch } = twoLevel();
    const controller = new GraphController(fetch, host, 'd');
    await controller.load('d');
    await controller.expand('community:1');
    await controller.expand('community:2');
    // `f:shared` is reachable from both communities.
    expect(controller.getState().nodeOwners['f:shared']).toEqual(['community:1', 'community:2']);

    controller.collapse('community:1');

    const remaining = controller.getState().nodes.map((n) => n.id);
    expect(remaining).toContain('f:shared');
    expect(remaining).not.toContain('f:a');
    // `f:b` belongs to the level that is still open.
    expect(remaining).toContain('f:b');
    expect(controller.getState().edges.some((e) => e.source === 'community:2' && e.target === 'f:shared')).toBe(true);
    expect(controller.getState().edges.some((e) => e.target === 'f:a')).toBe(false);
  });

  it('restores the viewport it saved when going back', async () => {
    const { calls, host, fetch, move } = twoLevel();
    const controller = new GraphController(fetch, host, 'd');
    await controller.load('d');
    move({ pan: { x: 10, y: 20 }, zoom: 1 });
    await controller.expand('community:1');
    move({ pan: { x: 900, y: 640 }, zoom: 2.5 });
    await controller.expand('community:2');
    expect(controller.getState().trail).toHaveLength(2);

    // Back out of level 2 returns to where the viewport was *before* that
    // drill; back out of level 1 returns to the original view.
    controller.back();
    expect(calls.viewportsSet[calls.viewportsSet.length - 1]).toEqual({ pan: { x: 900, y: 640 }, zoom: 2.5 });
    controller.back();
    expect(calls.viewportsSet[calls.viewportsSet.length - 1]).toEqual({ pan: { x: 10, y: 20 }, zoom: 1 });
    expect(controller.getState().trail).toHaveLength(0);
    expect(controller.getState().focus).toBeNull();
    expect(controller.getState().nodes.map((n) => n.id).sort()).toEqual(['community:1', 'community:2']);
  });

  it('refuses to go back when nothing has been drilled into', () => {
    const { calls, host } = makeHost();
    const controller = new GraphController(makeFetch(), host, 'd');
    controller.back();
    expect(calls.viewportsSet).toHaveLength(0);
  });
});

// -- stale replies ------------------------------------------------------------

describe('stale replies', () => {
  it('discards an expansion that lands after the node was collapsed', async () => {
    const { calls, host } = makeHost();
    const pending = deferred<GraphJson>();
    const controller = new GraphController(
      makeFetch({
        overview: vi.fn(async () => graph([node('a')])),
        expand: vi.fn(() => pending.promise),
      }),
      host,
      'd',
    );
    await controller.load('d');

    const run = controller.expand('a');
    controller.collapse('a');
    pending.resolve(graph([node('a'), node('late')], [edge('a', 'late')]));
    await run;

    expect(controller.getState().nodes.map((n) => n.id)).toEqual(['a']);
    expect(calls.added.flat().map((e) => String(e.data.id))).not.toContain('late');
    expect(calls.centred).toEqual([]);
  });

  it('discards the first of two expansions of the same node', async () => {
    const { host } = makeHost();
    const first = deferred<GraphJson>();
    const second = deferred<GraphJson>();
    const expand = vi.fn().mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    const controller = new GraphController(
      makeFetch({ overview: vi.fn(async () => graph([node('a')])), expand }),
      host,
      'd',
    );
    await controller.load('d');

    const runA = controller.expand('a');
    const runB = controller.expand('a');
    second.resolve(graph([node('a'), node('second')], [edge('a', 'second')]));
    await runB;
    first.resolve(graph([node('a'), node('first')], [edge('a', 'first')]));
    await runA;

    expect(controller.getState().nodes.map((n) => n.id)).toEqual(['a', 'second']);
  });

  it('keeps two different nodes expanding at once', async () => {
    const { host } = makeHost();
    const a = deferred<GraphJson>();
    const b = deferred<GraphJson>();
    const expand = vi.fn().mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise);
    const controller = new GraphController(
      makeFetch({ overview: vi.fn(async () => graph([node('a'), node('b')])), expand }),
      host,
      'd',
    );
    await controller.load('d');

    const runA = controller.expand('a');
    const runB = controller.expand('b');
    a.resolve(graph([node('a'), node('x')], [edge('a', 'x')]));
    await runA;
    b.resolve(graph([node('b'), node('y')], [edge('b', 'y')]));
    await runB;

    expect(controller.getState().nodes.map((n) => n.id).sort()).toEqual(['a', 'b', 'x', 'y']);
    expect(controller.getState().trail.map((f) => f.nodeId)).toEqual(['a', 'b']);
  });

  it('rejects an expand/ok that names a request the state never issued', () => {
    const state = graphReducer(initialGraphState('d'), { type: 'expand/start', requestId: 7, nodeId: 'a' });
    const stale = graphReducer(state, { type: 'expand/ok', requestId: 3, nodeId: 'a', graph: graph([node('a'), node('b')]), viewport: { pan: { x: 0, y: 0 }, zoom: 1 } });
    expect(stale).toBe(state);
    expect(stale.nodes).toHaveLength(0);
  });

  it('rejects an expand/ok for a node with no live request at all', () => {
    const state = initialGraphState('d');
    expect(graphReducer(state, { type: 'expand/ok', requestId: 1, nodeId: 'a', graph: graph([node('a')]), viewport: { pan: { x: 0, y: 0 }, zoom: 1 } })).toBe(state);
  });
});

// -- search -------------------------------------------------------------------

describe('graph search', () => {
  it('replaces the previous result set rather than piling onto it', async () => {
    const { calls, host } = makeHost();
    const search = vi
      .fn()
      .mockResolvedValueOnce(graph([node('s:one'), node('s:two')], [edge('s:one', 's:two')]))
      .mockResolvedValueOnce(graph([node('s:three')]));
    const controller = new GraphController(
      makeFetch({ overview: vi.fn(async () => graph([node('community:1')])), search }),
      host,
      'd',
    );
    await controller.load('d');

    await controller.search('one');
    expect(controller.getState().search.matches).toEqual(['s:one', 's:two']);

    calls.removed.length = 0;
    await controller.search('three');

    const remaining = controller.getState().nodes.map((n) => n.id);
    expect(remaining).toEqual(['community:1', 's:three']);
    expect(controller.getState().search.matches).toEqual(['s:three']);
    expect(calls.removed[0].nodes.sort()).toEqual(['s:one', 's:two']);
    expect(calls.removeClass).toContainEqual({ ids: ['s:one', 's:two'], classes: ['haru-match'] });
    expect(calls.addClass).toContainEqual({ ids: ['s:three'], cls: 'haru-match' });
  });

  it('never filters client-side over a graph that was never loaded', async () => {
    const { host } = makeHost();
    const search = vi.fn(async () => graph([node('s:hit')]));
    const controller = new GraphController(
      makeFetch({ overview: vi.fn(async () => graph([node('community:1')])), search }),
      host,
      'd',
    );
    await controller.load('d');
    await controller.search('needle');
    // The single call carries the query; nothing in the client filtered anything.
    expect(search).toHaveBeenCalledTimes(1);
    expect(search).toHaveBeenCalledWith('d', 'needle');
  });

  it('drops a search reply that lost the race', async () => {
    const { host } = makeHost();
    const slow = deferred<GraphJson>();
    const fast = deferred<GraphJson>();
    const search = vi.fn().mockReturnValueOnce(slow.promise).mockReturnValueOnce(fast.promise);
    const controller = new GraphController(
      makeFetch({ overview: vi.fn(async () => graph([node('community:1')])), search }),
      host,
      'd',
    );
    await controller.load('d');

    const a = controller.search('old');
    const b = controller.search('new');
    fast.resolve(graph([node('s:new')]));
    await b;
    slow.resolve(graph([node('s:old')]));
    await a;

    expect(controller.getState().search.matches).toEqual(['s:new']);
    expect(controller.getState().nodes.map((n) => n.id)).toEqual(['community:1', 's:new']);
  });

  it('clears the result set and its elements', async () => {
    const { calls, host } = makeHost();
    const controller = new GraphController(
      makeFetch({ overview: vi.fn(async () => graph([node('community:1')])), search: vi.fn(async () => graph([node('s:hit')])) }),
      host,
      'd',
    );
    await controller.load('d');
    await controller.search('needle');
    calls.removed.length = 0;

    controller.clearSearch();

    expect(controller.getState().nodes.map((n) => n.id)).toEqual(['community:1']);
    expect(calls.removed).toEqual([{ nodes: ['s:hit'], edges: [] }]);
    expect(calls.removeClass).toContainEqual({ ids: ['s:hit'], classes: ['haru-match'] });
  });

  it('treats a blank query as "clear", not as a search for nothing', async () => {
    const { host } = makeHost();
    const search = vi.fn(async () => graph([node('s:hit')]));
    const controller = new GraphController(
      makeFetch({ overview: vi.fn(async () => graph([node('community:1')])), search }),
      host,
      'd',
    );
    await controller.load('d');
    await controller.search('needle');
    await controller.search('   ');
    expect(search).toHaveBeenCalledTimes(1);
    expect(controller.getState().search.query).toBe('');
  });
});

// -- focus --------------------------------------------------------------------

describe('focus', () => {
  it('moves the class from the previous node to the new one', async () => {
    const { calls, host } = makeHost();
    const controller = new GraphController(makeFetch(), host, 'd');
    controller.focus('a');
    controller.focus('b');
    expect(calls.removeClass).toContainEqual({ ids: ['a'], classes: ['haru-focus'] });
    expect(calls.addClass).toContainEqual({ ids: ['b'], cls: 'haru-focus' });
    expect(controller.getState().focus).toBe('b');
    controller.focus(null);
    expect(calls.removeClass).toContainEqual({ ids: ['b'], classes: ['haru-focus'] });
  });
});

// -- empty states -------------------------------------------------------------

describe('empty states', () => {
  const ready = (over: Partial<ReturnType<typeof initialGraphState>> = {}) => ({ ...initialGraphState('d'), ...over });

  it('says the project is not indexed when there is nothing at all', () => {
    expect(deriveEmptyState(ready(), { indexing: false })).toEqual({ kind: 'not-indexed' });
  });

  it('says indexing is in progress rather than claiming the project is empty', () => {
    expect(deriveEmptyState(ready(), { indexing: true })).toEqual({ kind: 'indexing' });
  });

  it('separates "indexed but unconnected" from "not indexed"', () => {
    const state = ready({ nodes: [node('a'), node('b')], edges: [] });
    expect(deriveEmptyState(state, { indexing: false })).toEqual({ kind: 'no-connections', nodeCount: 2 });
  });

  it('separates "search matched nothing" from both of the others', () => {
    const state = ready({
      nodes: [node('community:1')],
      edges: [edge('community:1', 'x')],
      search: { requestId: 1, status: 'ready', error: null, query: 'zzz', matches: [] },
    });
    expect(deriveEmptyState(state, { indexing: false })).toEqual({ kind: 'search-missed', query: 'zzz' });
  });

  it('still shows content once a search matches something', () => {
    const state = ready({
      nodes: [node('community:1')],
      edges: [edge('community:1', 'x')],
      search: { requestId: 1, status: 'ready', error: null, query: 'x', matches: ['x'] },
    });
    expect(deriveEmptyState(state, { indexing: false })).toEqual({ kind: 'content' });
  });

  it('surfaces a failed query as an error, not as an empty graph', () => {
    const state = ready({ overview: { requestId: 1, status: 'error', error: 'no such table' } });
    expect(deriveEmptyState(state, { indexing: false })).toEqual({ kind: 'error', error: 'no such table' });
  });

  it('shows loading only while the very first read is in flight', () => {
    const loading = ready({ overview: { requestId: 1, status: 'loading', error: null } });
    expect(deriveEmptyState(loading, { indexing: false })).toEqual({ kind: 'loading' });
    const loaded = ready({ nodes: [node('a')], edges: [edge('a', 'b')], overview: { requestId: 1, status: 'loading', error: null } });
    expect(deriveEmptyState(loaded, { indexing: true })).toEqual({ kind: 'content' });
  });
});

// -- the view transform ------------------------------------------------------

describe('grouping', () => {
  /** `perModule` files in each of `modules` directories, wired into one ring. */
  function project(perModule: number, modules: number) {
    const nodes: GraphNode[] = [];
    const edges: GraphEdge[] = [];
    for (let m = 0; m < modules; m += 1) {
      for (let i = 0; i < perModule; i += 1) {
        nodes.push(node(`m${m}:f${i}`, { file: `frontend/src/area${m}/deep/file${i}.ts` }));
      }
    }
    for (let m = 0; m < modules; m += 1) {
      edges.push(edge(`m${m}:f0`, `m${(m + 1) % modules}:f0`));
      for (let i = 1; i < perModule; i += 1) edges.push(edge(`m${m}:f0`, `m${m}:f${i}`, 'uses'));
    }
    return { nodes, edges };
  }

  const idsOf = (elements: GraphElement[]) => elements.filter((e) => e.group === 'nodes').map((e) => String(e.data.id)).sort();

  it('groups a big load into modules without touching the loaded set', async () => {
    const { calls, host } = makeHost();
    const { nodes, edges } = project(15, 4);
    const controller = new GraphController(makeFetch({ overview: vi.fn(async () => graph(nodes, edges)) }), host, 'd');

    await controller.load('d');

    // The state is the truth and is untouched: 60 files and 60 relationships.
    expect(controller.getState().nodes).toHaveLength(60);
    expect(controller.getState().edges).toHaveLength(60);
    // The canvas gets four bubbles and four collapsed links.
    const sent = calls.replaced[calls.replaced.length - 1];
    expect(idsOf(sent)).toEqual(['cluster:area0/deep', 'cluster:area1/deep', 'cluster:area2/deep', 'cluster:area3/deep']);
    expect(sent.filter((e) => e.group === 'edges')).toHaveLength(4);
    // And the list beside it is built from the same projection.
    expect(controller.getProjection()?.nodes).toHaveLength(4);
  });

  it('leaves a small load alone', async () => {
    const { calls, host } = makeHost();
    const { nodes, edges } = project(5, 4);
    const controller = new GraphController(makeFetch({ overview: vi.fn(async () => graph(nodes, edges)) }), host, 'd');

    await controller.load('d');

    expect(calls.replaced[calls.replaced.length - 1].filter((e) => e.group === 'nodes')).toHaveLength(20);
    expect(controller.getProjection()).toBeNull();
  });

  it('draws every node when the grouping is turned off', async () => {
    const { calls, host } = makeHost();
    const { nodes, edges } = project(15, 4);
    const controller = new GraphController(makeFetch({ overview: vi.fn(async () => graph(nodes, edges)) }), host, 'd');
    await controller.load('d');

    controller.setClusterMode('off');

    expect(controller.getState().view.cluster).toBe('off');
    expect(calls.replaced[calls.replaced.length - 1].filter((e) => e.group === 'nodes')).toHaveLength(60);
    expect(controller.getProjection()).toBeNull();
  });

  it('stands the grouping down while a search is running', async () => {
    const { calls, host } = makeHost();
    const { nodes, edges } = project(15, 4);
    const controller = new GraphController(
      makeFetch({
        overview: vi.fn(async () => graph(nodes, edges)),
        search: vi.fn(async () => graph([...nodes, node('hit', { file: 'frontend/src/area0/deep/hit.ts' })], [...edges, edge('m0:f0', 'hit', 'uses')])),
      }),
      host,
      'd',
    );
    await controller.load('d');
    expect(controller.getProjection()?.nodes).toHaveLength(4);

    await controller.search('hit');

    // A search names files. Grouping them into a bubble would hide the one
    // thing the user asked for, so the drawing goes back to the loaded set.
    expect(controller.getProjection()).toBeNull();
    const drawnNodes = calls.replaced[calls.replaced.length - 1].filter((e) => e.group === 'nodes');
    expect(drawnNodes.some((e) => String(e.data.id) === 'hit')).toBe(true);
    expect(drawnNodes.find((e) => String(e.data.id) === 'hit')?.classes).toContain('haru-match');

    controller.clearSearch();
    // And it comes back when the query does.
    expect(controller.getProjection()?.nodes).toHaveLength(4);
  });

  it('drills into a module and back out, rebuilding only at the ends', async () => {
    const { calls, host } = makeHost();
    const { nodes, edges } = project(15, 4);
    const controller = new GraphController(makeFetch({ overview: vi.fn(async () => graph(nodes, edges)) }), host, 'd');
    await controller.load('d');
    const rebuildsAfterLoad = calls.replaced.length;

    controller.drill('area0/deep');

    expect(controller.getState().view.drilled).toBe('area0/deep');
    const inside = calls.replaced[calls.replaced.length - 1].filter((e) => e.group === 'nodes');
    // Its fifteen files, drawn as themselves.
    expect(inside.filter((e) => String(e.data.id) === 'm0:f3')).toHaveLength(1);
    // Its two neighbours, still collapsed.
    expect(inside.filter((e) => String(e.data.id).startsWith('cluster:'))).toHaveLength(2);
    // A tap on a bubble is a drill, not an expansion: nothing was fetched.
    expect(controller.isClusterElement('cluster:area0/deep')).toBe(true);
    expect(controller.clusterKeyOf('cluster:area0/deep')).toBe('area0/deep');

    controller.drill(null);

    expect(controller.getState().view.drilled).toBeNull();
    expect(idsOf(calls.replaced[calls.replaced.length - 1])).toHaveLength(4);
    expect(calls.replaced.length).toBe(rebuildsAfterLoad + 2);
  });

  it('retires the drilled bucket when the grouping changes under it', async () => {
    const { host } = makeHost();
    const { nodes, edges } = project(15, 4);
    const controller = new GraphController(makeFetch({ overview: vi.fn(async () => graph(nodes, edges)) }), host, 'd');
    await controller.load('d');
    controller.drill('area0/deep');

    controller.setClusterMode('language');

    // `area0/deep` is a directory name; under a language grouping it means
    // nothing, and a drill-in that points at nothing is worse than none.
    expect(controller.getState().view.drilled).toBeNull();
  });

  it('regroups when a drill-down crosses the threshold', async () => {
    const { calls, host } = makeHost();
    // 36 files: under the threshold, drawn raw.
    const under = project(9, 4);
    expect(under.nodes).toHaveLength(36);
    // One hop in brings eight more files, which is what crosses it.
    const extra = Array.from({ length: 8 }, (_, i) => node(`m0:x${i}`, { file: `frontend/src/area0/deep/x${i}.ts` }));
    const controller = new GraphController(
      makeFetch({
        overview: vi.fn(async () => graph(under.nodes, under.edges)),
        expand: vi.fn(async () =>
          graph(
            [...under.nodes, ...extra],
            [...under.edges, ...extra.map((e) => edge('m0:f0', e.id, 'uses'))],
          ),
        ),
      }),
      host,
      'd',
    );
    await controller.load('d');
    expect(controller.getProjection()).toBeNull();
    const rebuildsAfterLoad = calls.replaced.length;

    await controller.expand('m0:f0');

    // The neighbourhood pushed the loaded set past 40, and the drawing is now
    // a different set of elements - so it is rebuilt rather than diffed.
    expect(controller.getState().nodes).toHaveLength(44);
    expect(controller.getProjection()?.nodes).toHaveLength(4);
    expect(calls.replaced.length).toBeGreaterThan(rebuildsAfterLoad);
  });
});

describe('labels, density and dimming', () => {
  const last = (calls: HostCalls) => calls.viewClasses[calls.viewClasses.length - 1];

  it('names the hubs of what is drawn, and nothing else', async () => {
    const { calls, host } = makeHost();
    const nodes = Array.from({ length: 40 }, (_, i) => node(`f:${i}`, { file: `src/f${i}.ts` }));
    const edges: GraphEdge[] = [];
    for (let i = 1; i < 12; i += 1) edges.push(edge('f:0', `f:${i}`));
    for (let i = 12; i < 40; i += 1) edges.push(edge(`f:${i}`, `f:${(i + 1) % 40}`));
    const controller = new GraphController(makeFetch({ overview: vi.fn(async () => graph(nodes, edges)) }), host, 'd');

    await controller.load('d');

    // 40 is one node below the grouping threshold, so this is the raw drawing.
    expect(calls.replaced[calls.replaced.length - 1].filter((e) => e.group === 'nodes')).toHaveLength(40);
    // The budget, spent on the only node that is actually connected to
    // something: a name per node is what made the old canvas a wall of text.
    expect(last(calls).labeled).toContain('f:0');
    expect(last(calls).labeled.length).toBeLessThan(12);
    expect(last(calls).labeled).not.toContain('f:39');
  });

  it('re-labels after a drill-down instead of leaving the old hubs named', async () => {
    const { calls, host } = makeHost();
    const nodes = Array.from({ length: 20 }, (_, i) => node(`f:${i}`, { file: `src/f${i}.ts` }));
    const edges: GraphEdge[] = [edge('f:0', 'f:1')];
    const controller = new GraphController(
      makeFetch({
        overview: vi.fn(async () => graph(nodes, edges)),
        expand: vi.fn(async () => graph([...nodes, node('f:new', { file: 'src/new.ts' })], [...edges, edge('f:new', 'f:19'), edge('f:new', 'f:18'), edge('f:new', 'f:17')])),
      }),
      host,
      'd',
    );
    await controller.load('d');
    // A two-edge graph has no hub worth naming, so the budget falls back to the
    // best of a flat lot - and stops at four.
    expect(last(calls).labeled).toContain('f:0');
    expect(last(calls).labeled.length).toBeLessThanOrEqual(4);

    await controller.expand('f:19');

    // The budget follows the topology rather than sticking to whoever was named
    // last time: `f:new` arrived with three relationships and `f:0` has one, so
    // the name moves.
    expect(last(calls).labeled).toEqual(['f:new']);
  });

  it('marks a big edge set dense and a small one not', async () => {
    const { calls, host } = makeHost();
    const nodes = Array.from({ length: 20 }, (_, i) => node(`f:${i}`, { file: `src/f${i}.ts` }));
    const sparse: GraphEdge[] = [edge('f:0', 'f:1'), edge('f:2', 'f:3')];
    const dense: GraphEdge[] = [];
    for (let i = 0; i < 20; i += 1) {
      for (let j = 1; j < 14; j += 1) dense.push(edge(`f:${i}`, `f:${(i + j) % 20}`, 'uses'));
    }
    expect(dense.length).toBeGreaterThan(DENSE_EDGE_COUNT);
    const controller = new GraphController(
      makeFetch({
        overview: vi.fn().mockResolvedValueOnce(graph(nodes, sparse)).mockResolvedValueOnce(graph(nodes, dense)),
      }),
      host,
      'd',
    );

    await controller.load('d');
    expect(last(calls).dense).toBe(false);

    await controller.refresh();
    expect(last(calls).dense).toBe(true);
  });

  it('dims through one predicate, so a legend isolation and the cycle filter compose', async () => {
    const { calls, host } = makeHost();
    const controller = new GraphController(
      makeFetch({
        overview: vi.fn(async () =>
          graph(
            [node('a', { file: 'src/a.rs' }), node('b', { file: 'src/b.py', metadata: { in_cycle: true } })],
            [edge('a', 'b', 'imports')],
          ),
        ),
      }),
      host,
      'd',
    );
    await controller.load('d');
    expect(last(calls).isolate).toBeNull();
    expect(last(calls).cyclesOnly).toBe(false);

    controller.setIsolate({ kind: 'language', language: 'rust' });
    expect(last(calls).isolate).toEqual({ kind: 'language', language: 'rust' });

    controller.setCyclesOnly(true);
    // Both filters are carried, not merged: the host owns the composition.
    expect(last(calls).cyclesOnly).toBe(true);
    expect(last(calls).isolate).toEqual({ kind: 'language', language: 'rust' });

    controller.setIsolate(null);
    expect(last(calls).isolate).toBeNull();
    expect(controller.getIsolate()).toBeNull();
    // Filtering never changed the loaded set, only what is painted.
    expect(controller.getState().nodes).toHaveLength(2);
  });
});

describe('the orphan state', () => {
  it('draws nothing and keeps the loaded nodes for the list and the card', async () => {
    const { calls, host } = makeHost();
    const controller = new GraphController(
      makeFetch({ overview: vi.fn(async () => graph([node('a', { file: 'src/a.rs' }), node('b', { file: 'src/b.rs' })])) }),
      host,
      'd',
    );

    await controller.load('d');

    // Cytoscape stacks every element at the origin, so a graph of isolated
    // nodes drawn "as it is" is four labels on top of one another.
    expect(calls.replaced[calls.replaced.length - 1]).toEqual([]);
    expect(controller.getState().nodes).toHaveLength(2);
    expect(deriveEmptyState(controller.getState(), { indexing: false })).toEqual({ kind: 'no-connections', nodeCount: 2 });
    // Nothing is labelled either: there is nothing on the canvas to name.
    expect(lastClassIds(calls)).toEqual([]);
  });
});

function lastClassIds(calls: HostCalls): string[] {
  return calls.viewClasses[calls.viewClasses.length - 1]?.labeled ?? [];
}

// -- element keys -------------------------------------------------------------

describe('element identity', () => {
  it('namespaces edge keys the way the host looks them up', () => {
    expect(edgeRef('imports|a|b')).toBe('edge:imports|a|b');
  });
});
