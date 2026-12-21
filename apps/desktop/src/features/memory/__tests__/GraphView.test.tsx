// GraphView reaches the DOM, and cytoscape does not exist in jsdom.
//
// `cytoscape` itself is stubbed with a recording core - the same approach
// `terminalSplitView.test.tsx` takes with `react-resizable-panels`: the heavy
// dependency is replaced with the smallest thing that still has the shape the
// component codes against, and everything under test is the mapping the
// component owns. Here that mapping is: which bounded command it invokes, which
// class it puts on which element, and which of the three empty states it shows.
//
// The real state machine is tested against a `GraphHost` fake in
// `graphController.test.ts`; this file checks the wiring end to end, including
// that the root load is the only thing that happens on mount.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, act, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { GraphJson } from '../../../lib/api/memory';

// -- cytoscape stub -----------------------------------------------------------

/**
 * Recorded state lives on `all` / `vp` rather than `elements` / `viewport`
 * because the core also has *methods* by those names, and a stub that merges
 * the two would silently replace its own bookkeeping.
 */


// `vi.mock` is hoisted above every top-level binding, so the core factory has
// to live inside `vi.hoisted` for the mock factory to close over it.
const h = vi.hoisted(() => {
  interface Ele {
    key: string;
    /** Internal discriminator; the cytoscape surface for it is `group()`. */
    kind: 'nodes' | 'edges';
    group: () => 'nodes' | 'edges';
    payload: Record<string, unknown>;
    data: (key: string) => unknown;
    addClass: (c: string | string[]) => void;
    removeClass: (c: string | string[]) => void;
    hasClass: (c: string) => boolean;
    classes: Set<string>;
    removed: boolean;
    id: () => string;
    incomers: () => { length: number };
  }
  interface Core {
    all: Ele[];
    added: unknown[][];
    removed: Ele[];
    options: Record<string, unknown>;
    styles: unknown[];
    layouts: string[];
    /** Every layout run, with the `fit` flag it was given. */
    layoutFits: boolean[];
    events: [string, string | undefined, unknown][];
    vp: { pan: { x: number; y: number }; zoom: number };
    fitCalls: number;
    resizeCalls: number;
    centreCalls: number;
    batchDepth: number;
    maxBatchDepth: number;
  }
  const cores: Core[] = [];

  const makeEle = (spec: { group?: string; data?: Record<string, unknown>; classes?: unknown }): Ele => {
    const payload = { ...(spec.data ?? {}) } as Record<string, unknown>;
    const key = String(payload.id ?? '');
    const classes = new Set<string>(
      (Array.isArray(spec.classes) ? (spec.classes as string[]) : String(spec.classes ?? '').split(/\s+/)).filter(Boolean),
    );
    const kind = spec.group === 'edges' ? 'edges' : 'nodes';
    const addClass = (c: string | string[]) => {
      for (const cls of Array.isArray(c) ? c : [c]) classes.add(cls);
    };
    const removeClass = (c: string | string[]) => {
      for (const cls of Array.isArray(c) ? c : [c]) classes.delete(cls);
    };
    return {
      key,
      kind,
      // cytoscape exposes the group as a getter, and the host asks for it that
      // way when it decides what a dim filter applies to.
      group: () => kind,
      payload,
      data: (name: string) => payload[name],
      addClass,
      removeClass,
      hasClass: (c: string) => classes.has(c),
      classes,
      removed: false,
      id: () => key,
      incomers: () => ({ length: 0 }),
    };
  };

  const makeCore = (options: Record<string, unknown> = {}): Core => {
    const core: Core = {
      all: [],
      added: [],
      removed: [],
      options,
      styles: [],
      layouts: [],
      layoutFits: [],
      events: [],
      vp: { pan: { x: 0, y: 0 }, zoom: 1 },
      fitCalls: 0,
      resizeCalls: 0,
      centreCalls: 0,
      batchDepth: 0,
      maxBatchDepth: 0,
    };
    const live = () => core.all.filter((e) => !e.removed);
    const collection = (eles: Ele[]) => {
      const api = {
        length: eles.length,
        nonempty: () => eles.length > 0,
        empty: () => eles.length === 0,
        toArray: () => eles,
        forEach: (fn: (e: Ele) => void) => eles.forEach(fn),
        addClass: (c: string | string[]) => {
          for (const e of eles) for (const cls of Array.isArray(c) ? c : [c]) e.classes.add(cls);
          return api;
        },
        removeClass: (c: string | string[]) => {
          for (const e of eles) for (const cls of Array.isArray(c) ? c : [c]) e.classes.delete(cls);
          return api;
        },
        select: () => api,
        unselect: () => api,
        remove: () => {
          for (const e of eles) {
            if (e.removed) continue;
            e.removed = true;
            core.removed.push(e);
          }
          return api;
        },
        data: (key: string, value?: unknown) => {
          for (const e of eles) e.payload[key] = value;
          return value === undefined ? undefined : api;
        },

        connectedEdges: () => {
          const ids = new Set(eles.map((e) => e.key));
          return collection(
            live().filter(
              (e) => e.kind === 'edges' && (ids.has(String(e.payload.source)) || ids.has(String(e.payload.target))),
            ),
          );
        },
        map: (fn: (e: Ele) => unknown) => eles.map(fn),
        /**
         * The drawing's extent. The stub has no layout, so the nodes are laid out
         * on a grid by insertion order — which is enough for the framing contract:
         * what `fit()` reads is a box, and a grid of `nodeCount` nodes produces a
         * box that grows with the count, exactly as a real layout's does.
         */
        boundingBox: () => {
          const cell = 60;
          const cols = Math.max(1, Math.ceil(Math.sqrt(eles.length)));
          const rows = Math.max(1, Math.ceil(eles.length / cols));
          return {
            x1: 0,
            y1: 0,
            x2: cols * cell,
            y2: rows * cell,
            w: cols * cell,
            h: rows * cell,
          };
        },
      };
      return api;
    };
    const self = () => core as unknown as Core;
    Object.assign(core, {
      nodes: () => collection(live().filter((e) => e.kind === 'nodes')),
      edges: () => collection(live().filter((e) => e.kind === 'edges')),
      elements: () => collection(live()),
      getElementById: (id: string) => collection(live().filter((e) => e.key === id)),
      batch: (fn: () => void) => {
        core.batchDepth += 1;
        core.maxBatchDepth = Math.max(core.maxBatchDepth, core.batchDepth);
        try {
          fn();
        } finally {
          core.batchDepth -= 1;
        }
      },
      add: (specs: unknown) => {
        core.added.push(specs as unknown[]);
        for (const spec of specs as { group?: string; data?: Record<string, unknown>; classes?: unknown }[]) {
          const key = String(spec.data?.id ?? '');
          if (live().some((e) => e.key === key)) continue;
          core.all.push(makeEle(spec));
        }
        return self();
      },
      remove: (eles: { toArray: () => Ele[] }) => {
        for (const e of eles.toArray()) {
          e.removed = true;
          core.removed.push(e);
        }
      },
      style: (sheet: unknown) => {
        core.styles.push(sheet);
      },
      layout: (opts: { name: string; fit?: boolean }) => {
        core.layouts.push(opts.name);
        core.layoutFits.push(Boolean(opts.fit));
        return { run: () => undefined, one: () => undefined, on: () => undefined, stop: () => undefined };
      },
      on: (evt: string, arg2: string | unknown, arg3?: unknown) => {
        core.events.push([evt, typeof arg2 === 'string' ? arg2 : undefined, (arg3 ?? arg2) as unknown]);
        return self();
      },
      off: () => self(),
      resize: () => {
        core.resizeCalls += 1;
      },
      fit: () => {
        core.fitCalls += 1;
      },
      animate: () => self(),
      center: () => {
        core.centreCalls += 1;
      },
      zoom: (arg?: unknown) => {
        if (typeof arg === 'number') return core.vp.zoom;
        if (arg && typeof arg === 'object' && 'level' in (arg as Record<string, unknown>)) {
          core.vp.zoom = (arg as { level: number }).level;
          return self();
        }
        return core.vp.zoom;
      },
      viewport: (arg?: unknown) => {
        if (arg) {
          core.vp = arg as Core['vp'];
          return self();
        }
        return core.vp;
      },
      width: () => 800,
      height: () => 600,
      minZoom: () => 0.05,
      maxZoom: () => 3,
      destroy: () => undefined,
    });
    return core;
  };

  return { cores, makeCore };
});

const { cores } = h;

// Layout registration is modelled for real, because that is where the bug was.
// `cytoscape-cose-bilkent` and `cytoscape-dagre` are UMD bundles whose export is
// the *registrar* — `module.exports = (cy) => cy('layout', 'name', Impl)` — not
// a layout definition. The old mock exported a plain object, so the production
// code calling `cytoscape('use', name, object)` typechecked and ran, registered
// nothing, and every layout threw `No such layout found`. A mock that returns an
// object cannot catch that; one that is callable and has to register through the
// same `('layout', name, impl)` channel the real package uses can.
const registeredLayouts = new Set<string>();

vi.mock('cytoscape', () => {
  const factory = (first: unknown, second?: unknown, third?: unknown) => {
    if (typeof first === 'string') {
      if (first === 'layout') {
        // Three args = registration (`cy('layout', name, impl)`); two = lookup.
        if (third !== undefined) {
          registeredLayouts.add(second as string);
          return undefined;
        }
        return registeredLayouts.has(second as string) ? { name: second } : undefined;
      }
      return undefined;
    }
    const core = h.makeCore((first ?? {}) as Record<string, unknown>);
    cores.push(core);
    return core;
  };
  return { default: factory };
});

vi.mock('cytoscape-cose-bilkent', () => ({
  default: (cy: (kind: string, name: string, impl: unknown) => void) => {
    cy('layout', 'cose-bilkent', { name: 'cose-bilkent' });
  },
}));

vi.mock('cytoscape-dagre', () => ({
  default: (cy: (kind: string, name: string, impl: unknown) => void) => {
    cy('layout', 'dagre', { name: 'dagre' });
  },
}));

// -- tauri + stores -----------------------------------------------------------

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (cmd: string, args?: unknown) => invokeMock(cmd, args) }));

const startIndexing = vi.fn(async () => undefined);
const haru = {
  indexVersion: 0,
  indexingStatus: 'idle',
  indexPhase: 'Idle',
  currentProject: { path: 'C:/proj' },
  startIndexing,
};
vi.mock('../../../store/haruStore', () => ({
  useHaruStore: Object.assign((selector: (s: typeof haru) => unknown) => selector(haru), { getState: () => haru }),
}));
vi.mock('../../../store', () => ({
  useStore: (selector: (s: { currentDir: string }) => unknown) => selector({ currentDir: 'C:/proj' }),
}));

// -- jsdom gaps ---------------------------------------------------------------

class ResizeObserverStub {
  private static targets: ResizeObserverStub[] = [];
  callback: ResizeObserverCallback;
  constructor(cb: ResizeObserverCallback) {
    this.callback = cb;
    ResizeObserverStub.targets.push(this);
  }
  observe() {}
  unobserve() {}
  disconnect() {}
  /** jsdom never lays out, so a test that needs the narrow state says so. */
  static fire(width: number) {
    for (const t of ResizeObserverStub.targets) {
      t.callback([{ contentRect: { width, height: 600 } } as unknown as ResizeObserverEntry], t as unknown as ResizeObserver);
    }
  }
  static reset() {
    ResizeObserverStub.targets = [];
  }
}

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', ResizeObserverStub);
  ResizeObserverStub.reset();
  cores.length = 0;
  invokeMock.mockReset();
  startIndexing.mockClear();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

// -- fixtures -----------------------------------------------------------------

const graph = (nodes: Record<string, unknown>[], edges: Record<string, unknown>[] = []): GraphJson =>
  ({ nodes, edges, groups: [] }) as unknown as GraphJson;

const n = (id: string, over: Record<string, unknown> = {}) => ({ id, label: id, node_type: 'file', metadata: {}, ...over });

const lastCore = () => cores[cores.length - 1];
const liveNode = (id: string) => lastCore().all.find((e) => e.key === id && !e.removed);
const classesOf = (id: string) => [...(liveNode(id)?.classes ?? [])];
const invoked = (cmd: string) => invokeMock.mock.calls.filter((c) => c[0] === cmd);

import GraphView from '../GraphView';

const renderView = async () => {
  const result = render(<GraphView />);
  // A macrotask tick drains the whole invoke -> dispatch -> setState chain.
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
  return result;
};


describe('GraphView on mount', () => {
  it('asks for the bounded root graph and nothing else', async () => {
    invokeMock.mockImplementation(async (cmd: string) => (cmd === 'graph_overview' ? graph([n('community:1')]) : graph([])));
    await renderView();

    expect(invokeMock.mock.calls.length).toBeGreaterThan(0);
    expect(invokeMock.mock.calls.every((c) => String(c[0]).startsWith('graph_'))).toBe(true);
    expect(invoked('graph_overview')).toHaveLength(1);
    expect(invoked('graph_overview')[0][1]).toMatchObject({ dir: 'C:/proj', limit: 150 });
    // The old view had a "load everything" call; there is no such command.
    expect(invoked('get_memory_graph')).toHaveLength(0);
    expect(invoked('graph_expand')).toHaveLength(0);
  });

  it('creates one cytoscape core with the renderer budget applied', async () => {
    invokeMock.mockImplementation(async () => graph([n('community:1'), n('dir:b')]));
    await renderView();
    expect(cores).toHaveLength(1);
    // The canvas budget from the brief, asserted on the constructor options
    // rather than on a screenshot nobody can take here.
    expect(lastCore().options).toMatchObject({
      hideEdgesOnViewport: true,
      textureOnViewport: true,
      pixelRatio: 1,
    });
    // The zoom ceiling is part of that budget and it is not 3: at 3, the
    // smallest node the stylesheet maps (14px) tops out at 42px apparent, which
    // is the speck a lone node used to be framed as.
    expect(lastCore().options).toMatchObject({ minZoom: 0.05, maxZoom: 6 });
    expect((lastCore().options.style as unknown[]).length).toBeGreaterThan(0);
    expect(lastCore().layouts).toContain('cose-bilkent');
    expect(lastCore().resizeCalls).toBeGreaterThan(0);
  });

  /**
   * The "empty canvas with one tiny circle in the middle" bug, at the level of
   * the wiring rather than of the arithmetic.
   *
   * A replaced cytoscape element arrives with NO position, and cytoscape renders
   * every unpositioned node at the origin. So a rebuild followed only by `fit()`
   * framed a box the width of one node however many were loaded, and drew N
   * circles and N labels perfectly stacked. The only layout that had ever run was
   * the one at mount — against an empty graph, before anything was loaded.
   *
   * The stub records layout runs with the `fit` flag they were given, so this
   * asserts the ordering the fix depends on: a layout that is asked NOT to fit,
   * followed by the framing pass that does.
   */
  it('runs a layout over the elements it just inserted, before framing them', async () => {
    invokeMock.mockImplementation(async () =>
      graph([n('a'), n('b'), n('c')], [{ source: 'a', target: 'b', kind: 'imports' }, { source: 'b', target: 'c', kind: 'imports' }]),
    );
    await renderView();
    const core = lastCore();

    // The mount layout, on an empty graph, is the one that may fit: nothing is
    // drawn yet, so there is nothing to frame.
    expect(core.layoutFits[0]).toBe(true);

    // After the root load, a layout ran again — and it ran on the elements that
    // had just been added, which is the pair that was missing. It asked NOT to
    // fit, because the framing pass runs next and owns the viewport.
    expect(core.layoutFits.length).toBeGreaterThan(1);
    expect(core.layoutFits.slice(1)).toContain(false);
    expect(core.fitCalls).toBeGreaterThan(0);
  });

  it('centres a lone node instead of framing the corner of its box', async () => {
    // One drawn node: the host centres the collection rather than fitting a box,
    // so the node's own label cannot push the circle off-axis.
    invokeMock.mockImplementation(async () => graph([n('lonely')], [{ source: 'lonely', target: 'lonely', kind: 'uses' }]));
    await renderView();
    expect(lastCore().centreCalls).toBeGreaterThan(0);
  });

  it('inserts the root elements in one batched add', async () => {
    invokeMock.mockImplementation(async () => graph([n('community:1'), n('dir:b')], [{ source: 'community:1', target: 'dir:b', kind: 'imports' }]));
    await renderView();
    expect(lastCore().added).toHaveLength(1);
    expect(lastCore().maxBatchDepth).toBe(1);
    expect(lastCore().all.map((e) => e.key).sort()).toEqual(['community:1', 'dir:b', 'edge:imports|community:1|dir:b']);
  });
});

describe('GraphView drill-down', () => {
  it('drills in from the node list and adds the neighbourhood', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'graph_overview') return graph([n('community:1')]);
      if (cmd === 'graph_expand') return graph([n('community:1'), n('f:a')], [{ source: 'community:1', target: 'f:a', kind: 'imports' }]);
      return graph([]);
    });
    const user = userEvent.setup();
    await renderView();

    await user.click(await screen.findByText('community:1'));
    await waitFor(() => expect(invoked('graph_expand')).toHaveLength(1));
    expect(invoked('graph_expand')[0][1]).toMatchObject({ dir: 'C:/proj', nodeId: 'community:1', limit: 500 });

    await waitFor(() => expect(liveNode('f:a')).toBeDefined());
    expect(classesOf('community:1')).toContain('haru-expanded');
    expect(classesOf('community:1')).toContain('haru-focus');
  });

  it('collapses a level and removes the elements it added', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'graph_overview') return graph([n('community:1')]);
      if (cmd === 'graph_expand') return graph([n('community:1'), n('f:a')], [{ source: 'community:1', target: 'f:a', kind: 'imports' }]);
      return graph([]);
    });
    const user = userEvent.setup();
    await renderView();
    await user.click(await screen.findByText('community:1'));
    await waitFor(() => expect(liveNode('f:a')).toBeDefined());

    const collapse = await screen.findByRole('button', { name: 'Collapse community:1' });
    await user.dblClick(collapse);

    await waitFor(() => expect(liveNode('f:a')).toBeUndefined());
    expect(liveNode('community:1')).toBeDefined();
  });

  it('marks the node as pending while the expansion is in flight', async () => {
    // A drawable graph: a node with no relationships is not on the canvas at
    // all, and an orphan state shows its progress in the node list instead.
    let release: (v: GraphJson) => void = () => undefined;
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'graph_overview') return graph([n('community:1'), n('f:pre')], [{ source: 'community:1', target: 'f:pre', kind: 'imports' }]);
      if (cmd === 'graph_expand') return new Promise<GraphJson>((res) => (release = res));
      return graph([]);
    });
    const user = userEvent.setup();
    await renderView();
    await user.click(await screen.findByText('community:1'));

    await waitFor(() => expect(classesOf('community:1')).toContain('haru-pending'));
    await act(async () => {
      release(graph([n('community:1'), n('f:a')], [{ source: 'community:1', target: 'f:a', kind: 'imports' }]));
    });
    await waitFor(() => expect(classesOf('community:1')).not.toContain('haru-pending'));
  });

  it('goes back and restores the viewport it saved', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'graph_overview') return graph([n('community:1')]);
      if (cmd === 'graph_expand') return graph([n('community:1'), n('f:a')], [{ source: 'community:1', target: 'f:a', kind: 'imports' }]);
      return graph([]);
    });
    const user = userEvent.setup();
    await renderView();
    const back = screen.getByRole('button', { name: 'Back out of this node' });
    expect(back).toBeDisabled();

    await user.click(await screen.findByText('community:1'));
    await waitFor(() => expect(screen.getByRole('button', { name: 'Back out of this node' })).toBeEnabled());

    await act(async () => {
      lastCore().vp = { pan: { x: 320, y: 240 }, zoom: 1.5 };
    });
    await user.click(screen.getByRole('button', { name: 'Back out of this node' }));
    expect(lastCore().vp).toEqual({ pan: { x: 0, y: 0 }, zoom: 1 });
    expect(screen.getByRole('button', { name: 'Back out of this node' })).toBeDisabled();
  });
});

describe('GraphView search', () => {
  it('searches the whole project graph and marks the matches', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'graph_overview') return graph([n('community:1')]);
      if (cmd === 'graph_search') return graph([n('s:hit')]);
      return graph([]);
    });
    const user = userEvent.setup();
    await renderView();

    await user.type(screen.getByLabelText('Search the project graph'), 'needle');
    await waitFor(() => expect(invoked('graph_search')).toHaveLength(1));
    expect(invoked('graph_search')[0][1]).toMatchObject({ dir: 'C:/proj', query: 'needle', limit: 100 });
    await waitFor(() => expect(classesOf('s:hit')).toContain('haru-match'));
  });
});

describe('GraphView empty states', () => {
  it('says the project is not indexed, with one action', async () => {
    invokeMock.mockImplementation(async () => graph([]));
    await renderView();
    expect(await screen.findByText("this project isn't indexed yet")).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Re-index now' })).toBeInTheDocument();
    expect(screen.queryByText('no connections found')).not.toBeInTheDocument();
  });

  it('says "no connections" when the nodes came back with no edges', async () => {
    invokeMock.mockImplementation(async () => graph([n('a'), n('b')]));
    await renderView();
    expect(await screen.findByText('no connections found')).toBeInTheDocument();
    expect(screen.queryByText("this project isn't indexed yet")).not.toBeInTheDocument();
  });

  it('says the search matched nothing when a query returns no nodes', async () => {
    invokeMock.mockImplementation(async (cmd: string) => (cmd === 'graph_search' ? graph([]) : graph([n('community:1')])));
    const user = userEvent.setup();
    await renderView();
    await user.type(screen.getByLabelText('Search the project graph'), 'zzzz');
    expect(await screen.findByText('nothing matches “zzzz”')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Clear the search' })).toBeInTheDocument();
  });

  it('reports a failed query as an error rather than an empty graph', async () => {
    invokeMock.mockImplementation(async () => {
      throw new Error('no such table: graph_nodes');
    });
    await renderView();
    expect(await screen.findByText('the graph could not be read')).toBeInTheDocument();
    expect(screen.getByText(/no such table/)).toBeInTheDocument();
  });

  it('gives the not-indexed state its single action', async () => {
    invokeMock.mockImplementation(async () => graph([]));
    const user = userEvent.setup();
    await renderView();
    await user.click(await screen.findByRole('button', { name: 'Re-index now' }));
    expect(startIndexing).toHaveBeenCalled();
  });
});

describe('GraphView cycle highlighting', () => {
  it('classifies cycle nodes and edges, and offers a cycle-only filter', async () => {
    invokeMock.mockImplementation(async () =>
      graph([n('c:1', { metadata: { in_cycle: true } }), n('c:2')], [{ source: 'c:1', target: 'c:2', kind: 'imports', in_cycle: true }]),
    );
    const user = userEvent.setup();
    await renderView();

    await waitFor(() => expect(classesOf('c:1')).toContain('haru-cycle'));
    const cycleEdge = lastCore().all.find((e) => e.key === 'edge:imports|c:1|c:2');
    expect(cycleEdge?.classes.has('haru-cycle-edge')).toBe(true);
    expect(screen.getByText('in a cycle')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /Show only nodes in a cycle/i }));
    expect(classesOf('c:2')).toContain('haru-dim');
    expect(classesOf('c:1')).not.toContain('haru-dim');
  });
});

describe('GraphView layout picker', () => {
  it('offers force, degree, hierarchical and import tree', async () => {
    invokeMock.mockImplementation(async () => graph([n('a'), n('b')], [{ source: 'a', target: 'b', kind: 'imports' }]));
    await renderView();
    const options = [...document.querySelectorAll('option')].map((o) => o.textContent);
    expect(options.some((o) => o?.startsWith('force'))).toBe(true);
    expect(options.some((o) => o?.startsWith('by degree'))).toBe(true);
    expect(options.some((o) => o?.startsWith('hierarchical'))).toBe(true);
    expect(options.some((o) => o?.startsWith('import tree'))).toBe(true);
  });

it('offers the hierarchical layout as runnable once dagre is registered', async () => {
  invokeMock.mockImplementation(async () => graph([n('a')]));
  await renderView();
  const option = [...document.querySelectorAll('option')].find((o) => o.textContent?.startsWith('hierarchical'));
  // `cytoscape-dagre` is a real dependency now and `registerGraphLayouts`
  // registers it, so the picker must offer it as runnable rather than
  // advertising a package that is actually present. The honest-unavailable
  // path is still covered by `isLayoutAvailable`'s own contract.
  expect(option?.textContent).not.toContain('cytoscape-dagre');
  expect(option).toBeEnabled();
});

it('runs the chosen layout', async () => {
    invokeMock.mockImplementation(async () => graph([n('a'), n('b')], [{ source: 'a', target: 'b', kind: 'imports' }]));
    const user = userEvent.setup();
    await renderView();
    await user.selectOptions(screen.getByLabelText('Layout'), 'breadthfirst');
    await waitFor(() => expect(lastCore().layouts).toContain('breadthfirst'));
  });

  // The default layout is `cose-bilkent`, an extension. If it is not
  // registered, every render throws `No such layout 'cose-bilkent' found` and
  // the panel shows nothing but that message — which is exactly what the app
  // did, because the extension packages export a registrar and the code handed
  // them to `cytoscape('use', …)` instead.
  it('registers the extension layouts it defaults to', async () => {
    invokeMock.mockImplementation(async () => graph([n('a'), n('b')], [{ source: 'a', target: 'b', kind: 'imports' }]));
    await renderView();
    expect(registeredLayouts.has('cose-bilkent')).toBe(true);
    expect(registeredLayouts.has('dagre')).toBe(true);
  });

  it('runs the default layout without throwing', async () => {
    invokeMock.mockImplementation(async () => graph([n('a'), n('b')], [{ source: 'a', target: 'b', kind: 'imports' }]));
    await renderView();
    await waitFor(() => expect(lastCore().layouts).toContain('cose-bilkent'));
  });
});

describe('GraphView at panel widths', () => {
  /**
   * These two tests used to assert that a panel under 600px hides the list and
   * offers "Full screen". That was the dead end the screenshot showed: the
   * graph could not be read in the panel it shipped in, and the only way out
   * was to leave the workspace.
   *
   * They now assert the opposite contract, which is the point of the change:
   *  - the canvas is never replaced by a message at any width;
   *  - the node list moves into a drawer the user controls, instead of being
   *    taken away;
   *  - the escape hatch is a panel-local expand, not a navigation.
   * The old `OPEN_FULLSCREEN_EVENT` assertion is gone with the button: nothing
   * in the app listened to that event, and the memory panel already promotes
   * itself to the workbench from its own header (`openViewTab` in
   * `MemoryPanel.tsx`), which is the right place for that decision.
   */
  it('keeps the graph on screen in a narrow panel instead of demanding full screen', async () => {
    invokeMock.mockImplementation(async () => graph([n('a')]));
    await renderView();
    expect(screen.getByLabelText('Search the project graph')).toBeInTheDocument();

    await act(async () => {
      ResizeObserverStub.fire(420);
    });

    // The canvas is still there, and nothing says it cannot be used here.
    expect(screen.getByTestId('haru-graph-canvas')).toBeInTheDocument();
    expect(screen.queryByText(/too narrow/i)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /full screen/i })).not.toBeInTheDocument();
  });

  it('moves the node list into a drawer the user opens, rather than removing it', async () => {
    invokeMock.mockImplementation(async () => graph([n('a'), n('b')], [{ source: 'a', target: 'b', kind: 'imports' }]));
    const user = userEvent.setup();
    await renderView();

    await act(async () => {
      ResizeObserverStub.fire(420);
    });

    // Narrow: the list stands aside so the canvas keeps the full width.
    expect(screen.queryByLabelText('Search the project graph')).not.toBeInTheDocument();
    const open = screen.getByRole('button', { name: 'Show the node list' });
    expect(screen.getByTestId('haru-graph-canvas')).toBeInTheDocument();

    await user.click(open);

    // Open: the same list, as a drawer over the canvas. Still one of them -
    // two copies would be two sets of controls with the same names.
    expect(screen.getByLabelText('Search the project graph')).toBeInTheDocument();
    expect(screen.getAllByText('a')).toHaveLength(1);
    expect(screen.getByRole('button', { name: 'Close the node list' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Close the node list' }));
    expect(screen.queryByLabelText('Search the project graph')).not.toBeInTheDocument();
  });

  it('expands the canvas inside the panel, and puts everything back', async () => {
    invokeMock.mockImplementation(async () => graph([n('a')]));
    const user = userEvent.setup();
    const { container } = await renderView();

    await user.click(screen.getByRole('button', { name: 'Give the whole panel to the graph' }));

    // The canvas now owns the panel: no toolbar, no list, no scroll away.
    expect(container.querySelector('[data-haru-graph-fill="true"]')).not.toBeNull();
    expect(screen.getByTestId('haru-graph-canvas')).toBeInTheDocument();
    expect(screen.queryByLabelText('Layout')).not.toBeInTheDocument();
    // Zoom and fit survive, on the canvas edge.
    expect(screen.getByRole('button', { name: 'Zoom in' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Fit to screen' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Put the graph controls back' }));
    expect(screen.getByLabelText('Layout')).toBeInTheDocument();
    expect(container.querySelector('[data-haru-graph-fill="true"]')).toBeNull();
  });

  it('re-fits on a resize instead of re-solving the layout', async () => {
    invokeMock.mockImplementation(async () => graph([n('a'), n('b'), n('c')], [{ source: 'a', target: 'b', kind: 'imports' }]));
    await renderView();
    const layoutsBefore = lastCore().layouts.length;
    const fitsBefore = lastCore().fitCalls;

    await act(async () => {
      ResizeObserverStub.fire(700);
      // Long enough for the throttled redraw to land.
      await new Promise((resolve) => setTimeout(resolve, 40));
    });

    // The panel got wider: the drawing is framed again, and no physics solve
    // was paid for it. Dragging the panel edge used to run one per frame.
    expect(lastCore().fitCalls).toBeGreaterThan(fitsBefore);
    expect(lastCore().layouts).toHaveLength(layoutsBefore);
  });

  /**
   * A three-node drawing in an 800x600 canvas fits at a zoom far above 1, which
   * is what makes the two-node case distinguishable: `cy.fit` divides the canvas
   * by a ~40px node, `maxZoom` clamps the answer to 3, and the node is then a
   * 120px circle marooned in 800px of empty background with its label printed
   * across it. The host frames a drawing this small against a floor instead -
   * asserted here through the viewport the core was actually given, not through
   * a computed style jsdom cannot produce.
   */
  it('frames a tiny drawing above a legible floor instead of at maxZoom', async () => {
    invokeMock.mockImplementation(async () => graph([n('lonely')], [{ source: 'lonely', target: 'lonely', kind: 'uses' }]));
    await renderView();
    const core = lastCore();
    // One drawn node: `frameDrawing`'s solo branch, `min(wanted, allowed)`.
    // `wanted` is `soloMinPx / nodeWidth`, which is well above 1 and well below
    // the 3 `maxZoom` would have given.
    // The node is drawn at a legible size, and specifically NOT at the `maxZoom`
    // of 3 that `cy.fit` clamps the raw division to.
    expect(core.vp.zoom).toBeGreaterThan(1);
    expect(core.vp.zoom).toBeLessThan(3);
  });

  it('keeps the inspector usable in a narrow panel by dropping it to a sheet', async () => {
    invokeMock.mockImplementation(async () => graph([n('a'), n('b')], [{ source: 'a', target: 'b', kind: 'imports' }]));
    const user = userEvent.setup();
    await renderView();

    await act(async () => {
      ResizeObserverStub.fire(420);
    });
    await user.click(screen.getByRole('button', { name: 'Show the node list' }));
    await user.click(await screen.findByText('a'));
    await waitFor(() => expect(invoked('graph_expand')).toHaveLength(1));

    // At 420px a 300px side inspector would leave 120px of canvas, so it drops
    // to a sheet over the bottom of it and the canvas stays whole.
    expect(await screen.findByText('connections (1)')).toBeInTheDocument();
    expect(screen.getByTestId('haru-graph-canvas')).toBeInTheDocument();
  });
});

describe('GraphView canvas surface', () => {
  it('draws the dot grid under the canvas and keeps a live zoom readout', async () => {
    invokeMock.mockImplementation(async () => graph([n('a'), n('b')], [{ source: 'a', target: 'b', kind: 'imports' }]));
    const { container } = await renderView();

    expect(container.querySelector('.haru-graph-dots')).not.toBeNull();
    const readout = container.querySelector('.haru-graph-zoom');
    // The opening frame is whatever the framing pass chose (a two-node drawing
    // can fit above 100%), so the contract is a percentage, not a constant.
    expect(readout?.textContent).toMatch(/^\d+%$/);

    // The viewport handler is rAF-throttled: the readout follows the canvas,
    // not every synthetic event that produced it.
    const onViewport = lastCore().events.find(([evt]) => evt === 'viewport')?.[2] as (() => void) | undefined;
    expect(onViewport).toBeDefined();
    lastCore().vp = { pan: { x: 40, y: 20 }, zoom: 1.5 };
    await act(async () => {
      onViewport!();
      await new Promise((resolve) => setTimeout(resolve, 30));
    });
    expect(readout?.textContent).toBe('150%');
  });

  it('selects a relationship and inspects its endpoints', async () => {
    invokeMock.mockImplementation(async () =>
      graph([n('a'), n('b')], [{ source: 'a', target: 'b', kind: 'imports' }]),
    );
    const user = userEvent.setup();
    await renderView();

    const onEdgeTap = lastCore().events.find(([evt, selector]) => evt === 'tap' && selector === 'edge')?.[2] as
      | ((event: { target: { id: () => string } }) => void)
      | undefined;
    expect(onEdgeTap).toBeDefined();

    await act(async () => {
      onEdgeTap!({ target: { id: () => 'edge:imports|a|b' } });
    });

    const inspector = await screen.findByTestId('haru-graph-edge-inspector');
    expect(inspector).toHaveTextContent('relationship');
    expect(inspector).toHaveTextContent('imports');
    expect(screen.getByRole('button', { name: 'Source' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Source' }));
    await waitFor(() => expect(screen.queryByTestId('haru-graph-edge-inspector')).not.toBeInTheDocument());
  });

  it('falls back to the in-panel fill when the WebView has no fullscreen API', async () => {
    invokeMock.mockImplementation(async () => graph([n('a')]));
    const user = userEvent.setup();
    const { container } = await renderView();

    await user.click(screen.getByRole('button', { name: 'Fullscreen' }));
    await waitFor(() => expect(container.querySelector('[data-haru-graph-fill="true"]')).not.toBeNull());
    // The filled mode keeps a usable control surface rather than a bare canvas.
    expect(screen.getByRole('button', { name: 'Zoom in' })).toBeInTheDocument();
  });

  it('highlights direct neighbors on hover and toggles Obsidian display settings', async () => {
    invokeMock.mockImplementation(async () =>
      graph([n('a'), n('b'), n('c')], [{ source: 'a', target: 'b', kind: 'imports' }]),
    );
    const user = userEvent.setup();
    await renderView();

    const onHoverIn = lastCore().events.find(([evt, sel]) => evt === 'mouseover' && sel === 'node')?.[2] as
      | ((event: { target: { id: () => string } }) => void)
      | undefined;
    expect(onHoverIn).toBeDefined();

    await act(async () => {
      onHoverIn!({ target: { id: () => 'a' } });
    });

    const nodeClasses = (id: string) =>
      lastCore().all.find((e) => e.kind === 'nodes' && e.key === id)?.classes ?? new Set<string>();
    expect(nodeClasses('a').has('haru-hover')).toBe(true);
    expect(nodeClasses('b').has('haru-neighbor')).toBe(true);
    expect(nodeClasses('c').has('haru-hover-dim')).toBe(true);

    await user.click(screen.getByRole('button', { name: 'Graph display settings' }));
    expect(screen.getByRole('dialog', { name: 'Graph display settings' })).toBeInTheDocument();
    expect(screen.getByLabelText('Directional arrows')).toBeInTheDocument();
  });
});

describe('GraphView grouping and labelling', () => {
  const many = (count: number) =>
    Array.from({ length: count }, (_, i) =>
      n(`f:${String(i).padStart(3, '0')}`, { file: `frontend/src/features/mod${i % 4}/file${i}.ts` }),
    );
  const manyEdges = (count: number) =>
    Array.from({ length: count }, (_, i) => ({
      source: `f:${String(i % count).padStart(3, '0')}`,
      target: `f:${String((i + 1) % count).padStart(3, '0')}`,
      kind: 'imports',
    }));
  const drawnNodes = () => lastCore().all.filter((e) => e.kind === 'nodes' && !e.removed).map((e) => e.key);

  it('groups a large set into modules and offers the choice', async () => {
    invokeMock.mockImplementation(async () => graph(many(60), manyEdges(60)));
    await renderView();

    // 60 nodes is past the grouping threshold, so what reaches the canvas is
    // four module bubbles rather than sixty labelled circles.
    expect(drawnNodes().sort()).toEqual([
      'cluster:features/mod0',
      'cluster:features/mod1',
      'cluster:features/mod2',
      'cluster:features/mod3',
    ]);
    // And the list beside it is a list of those four, not of 150 files.
    expect(screen.getAllByText('features/mod0')).toHaveLength(1);
    expect(screen.getByLabelText('Group the nodes')).toHaveValue('auto');
  });

  it('draws every node when the grouping is turned off', async () => {
    invokeMock.mockImplementation(async () => graph(many(60), manyEdges(60)));
    const user = userEvent.setup();
    await renderView();

    await user.selectOptions(screen.getByLabelText('Group the nodes'), 'off');

    expect(drawnNodes()).toHaveLength(60);
  });

  it('drills into a module from the list, and back out again', async () => {
    invokeMock.mockImplementation(async () => graph(many(60), manyEdges(60)));
    const user = userEvent.setup();
    await renderView();

    await user.click(screen.getAllByText('features/mod0')[0]);

    // Inside the module: its own files, drawn as themselves, with the modules
    // it talks to still collapsed so the neighbourhood is not lost.
    await waitFor(() => expect(drawnNodes()).toContain('f:000'));
    expect(drawnNodes().filter((k) => k.startsWith('cluster:')).length).toBeGreaterThan(0);
    expect(screen.getByRole('button', { name: /Back to every module/ })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /Back to every module/ }));
    await waitFor(() => expect(drawnNodes()).toHaveLength(4));
  });

  it('labels only the hubs, and always the focused one', async () => {
    // 12 nodes in one module: under the grouping threshold, so drawn raw.
    const nodes = many(12);
    const edges = manyEdges(11);
    for (let i = 0; i < 8; i += 1) edges.push({ source: 'f:000', target: `f:${String(i).padStart(3, '0')}`, kind: 'uses' });
    invokeMock.mockImplementation(async () => graph(nodes, edges));
    const user = userEvent.setup();
    await renderView();

    const labelled = () =>
      lastCore().all.filter((e) => e.kind === 'nodes' && !e.removed && e.classes.has('haru-label')).map((e) => e.key).sort();
    // The budget, spent on the connected hubs. Eleven labels are not what makes
    // a graph readable; eleven overlapping text boxes are.
    expect(labelled().length).toBeLessThanOrEqual(4);
    expect(labelled()).toContain('f:000');
    expect(labelled()).not.toContain('f:011');

    // Focus is the other half of the policy - the node you are looking at is
    // named whatever the budget says.
    await user.click(screen.getAllByText('f:005')[0]);
    await waitFor(() => expect(classesOf('f:005')).toContain('haru-focus'));
  });

  it('paints a dense edge set differently from a small one', async () => {
    // 40 files, 440 relationships: raw, so the edges are really 440 of them.
    const nodes = many(40);
    const edges: Record<string, unknown>[] = [];
    for (let i = 0; i < 40; i += 1) {
      for (let j = 1; j < 12; j += 1) {
        edges.push({ source: `f:${String(i).padStart(3, '0')}`, target: `f:${String((i + j) % 40).padStart(3, '0')}`, kind: 'uses' });
      }
    }
    invokeMock.mockImplementation(async () => graph(nodes, edges));
    const user = userEvent.setup();
    await renderView();
    await user.selectOptions(screen.getByLabelText('Group the nodes'), 'off');

    // Past the density threshold the edges give up their opacity and their
    // arrowheads rather than turning into a grey scribble.
    const drawn = lastCore().all.filter((e) => e.kind === 'edges');
    expect(drawn.length).toBeGreaterThan(240);
    expect(drawn.every((e) => e.classes.has('haru-dense'))).toBe(true);
  });
});

