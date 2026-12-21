/**
 * cytoscape wiring: core options, the class-based stylesheet, the layout
 * registry, and the `GraphHost` the drill-down controller talks to.
 *
 * Renderer choice, and why it is not up for debate: the canvas renderer does
 * 20 FPS at 1,200 nodes / 16k edges and 3 FPS at 3,200 / 68k. The WebGL
 * renderer is 3-5x faster and costs 1.8-8.5 GB of GPU memory, which OOMs on the
 * software-rendered WebView2 that ships with the Windows build. The bounded
 * level-of-detail this view works to - a few hundred elements, never 30,000 -
 * is what keeps canvas fast, so the options below are the documented wins and
 * none of them are optional decoration.
 */
import cytoscape from 'cytoscape';
import registerCoseBilkent from 'cytoscape-cose-bilkent';
import registerDagre from 'cytoscape-dagre';
import {
  CLS_DENSE,
  CLS_DIM,
  CLS_HOVER,
  CLS_HOVER_DIM,
  CLS_LABEL,
  CLS_NEIGHBOR,
  SOLO_DRAWING_NODES,
  buildStylesheet,
  edgeRef,
  frameDrawing,
  resolveGraphMetrics,
  resolvePalette,
  type GraphDisplayOptions,
  type GraphElement,
  type GraphPalette,
} from './graphModel';
import type { GraphHost, GraphViewClasses } from './graphController';
import type { Viewport } from './graphTypes';

let registered = false;

/**
 * Register the two extension layouts.
 *
 * Both packages are UMD bundles whose export is the *registrar*, not a layout
 * definition: `module.exports = function register(cytoscape) { cytoscape('layout',
 * 'cose-bilkent', _CoSELayout) }`. So the call is `register(cytoscape)`, and
 * `cytoscape('use', name, value)` does not work — `use` expects an object with
 * a `.name`, and handing it the registrar function registers nothing. That
 * mismatch is silent at runtime and threw `No such layout 'cose-bilkent'
 * found` on every render, which is why the memory panel showed nothing but
 * that error.
 *
 * `registered` is set after the calls, not before: if either registrar throws,
 * the next attempt must still be allowed to run.
 */
export function registerGraphLayouts(): void {
  if (registered) return;
  registerCoseBilkent(cytoscape);
  registerDagre(cytoscape);
  registered = true;
}

export interface GraphLayoutDef {
  id: string;
  label: string;
  /**
   * Layouts that are not part of core cytoscape stay in the list and report
   * themselves unavailable, so the picker can say why instead of silently
   * running a different layout - which is exactly how "the graph looked wrong"
   * stayed invisible.
   */
  requires?: string;
}

/** The picker's "decide for me" entry. */
export const AUTO_LAYOUT = 'auto';

export const GRAPH_LAYOUTS: readonly GraphLayoutDef[] = [
  { id: AUTO_LAYOUT, label: 'auto' },
  { id: 'cose-bilkent', label: 'force' },
  { id: 'concentric', label: 'by degree' },
  { id: 'dagre', label: 'hierarchical' },
  { id: 'breadthfirst', label: 'import tree' },
];

export const DEFAULT_LAYOUT = AUTO_LAYOUT;

/**
 * `auto` is the default because the right layout is a function of the drawing,
 * and the drawing changes size by an order of magnitude between the first load
 * and a drill-down:
 *
 * - **grouped or drilled** - a handful of nodes with real tiers (module ->
 *   file). `dagre` reads that structure and costs one frame.
 * - **up to ~60 raw nodes** - physics, because it is the only layout that needs
 *   no root to hang everything from.
 * - **past that** - rings by degree. A force layout of 150 nodes and 1,100
 *   edges is the hairball this view exists to stop producing, and concentric
 *   gives every hub its own ring with no overlaps left to argue about.
 */
export function resolveLayoutId(id: string, opts: { nodeCount: number; clustered: boolean }): string {
  if (id !== AUTO_LAYOUT) return id;
  if (opts.clustered) return opts.nodeCount <= 40 ? 'dagre' : 'cose-bilkent';
  // Prefer force-directed layout up to 140 nodes so medium/large graphs spread
  // organically instead of stacking hubs vertically down the 12-o'clock axis.
  return opts.nodeCount <= 140 ? 'cose-bilkent' : 'concentric';
}

/** True when the drawing is made of module super-nodes rather than real ones. */
const isClusteredDraw = (cy: cytoscape.Core): boolean =>
  cy.nodes().toArray().some((n) => n.data('kind') === 'cluster');

/**
 * Physics budget by size. `numIter` is a full physics pass per iteration, so
 * the old flat 1,200 was several hundred milliseconds of blocked main thread on
 * the biggest graphs this view ever loads - and the extra passes were buying
 * nothing a reader could see.
 */
function iterationsFor(nodeCount: number): number {
  if (nodeCount <= 60) return 1_200;
  if (nodeCount <= 160) return 600;
  return 300;
}

/** Repulsion and edge length scale with the area the nodes have to share. */
function spreadFor(nodeCount: number): { repulsion: number; edgeLength: number } {
  if (nodeCount <= 60) return { repulsion: 5_200, edgeLength: 68 };
  if (nodeCount <= 160) return { repulsion: 9_800, edgeLength: 92 };
  return { repulsion: 16_000, edgeLength: 120 };
}

/** Core cytoscape exposes registered extensions through this overload. */
export function isLayoutAvailable(id: string): boolean {
  if (id === AUTO_LAYOUT) return true;
  try {
    return Boolean(cytoscape('layout', id));
  } catch {
    return false;
  }
}

/**
 * One layout per core, so a new run stops the one in flight. Two physics
 * layouts solving the same graph at once is how the main thread ends up blocked
 * for twice as long as either one needs.
 */
const running = new WeakMap<cytoscape.Core, cytoscape.Layouts>();

/** Node ids with no incoming edge - the roots of the import tree. */
function importRoots(cy: cytoscape.Core): string[] {
  const roots: string[] = [];
  cy.nodes().forEach((n) => {
    if (n.incomers('edge').length === 0) roots.push(n.id());
  });
  return roots.length ? roots : cy.nodes().toArray().map((n) => n.id());
}

/**
 * `LayoutOptions` is a discriminated union over the layouts cytoscape bundles.
 * `cose-bilkent` and `dagre` are extensions and are not in it, and the shipped
 * `.d.ts` also types `roots` as `string[]` in one union member and
 * `NodeSingular[]` in another - so each branch is narrowed once, here, rather
 * than casting at the call site.
 */
const layoutOptions = (options: Record<string, unknown>): cytoscape.LayoutOptions =>
  options as unknown as cytoscape.LayoutOptions;

/**
 * Run a layout. `fit: false` for a re-layout after a drill-down: the user just
 * chose where to look, and yanking the viewport back is the fastest way to make
 * a graph feel broken.
 */
export function runLayout(cy: cytoscape.Core, id: string, opts: { fit?: boolean; repulsionScale?: number } = {}): void {
  const fit = opts.fit ?? false;
  const repulsionScale = opts.repulsionScale ?? 1;
  const nodeCount = cy.nodes().length;
  const resolved = resolveLayoutId(id, { nodeCount, clustered: isClusteredDraw(cy) });
  const spread = spreadFor(nodeCount);
  const effectiveRepulsion = Math.round(spread.repulsion * repulsionScale);
  const effectiveEdgeLength = Math.round(spread.edgeLength * Math.max(0.7, Math.min(1.6, 0.75 + repulsionScale * 0.25)));
  // The layout's own padding is the same clearance the framing pass asks for, so
  // a node never lands where the frame will crop it. One token, both callers.
  const pad = resolveGraphMetrics().fitPad;
  let layout: cytoscape.Layouts;
  switch (resolved) {
    case 'concentric':
      layout = cy.layout(
        layoutOptions({
          name: 'concentric',
          animate: false,
          fit,
          equidistant: true,
          concentric: (node: cytoscape.NodeSingular) => Number(node.data('degree') ?? 0),
          // Bin degrees into 4-5 populated rings rather than 1-node levels
          // that Cytoscape places on a straight 12-o'clock vertical axis.
          levelWidth: (nodes: cytoscape.NodeCollection) =>
            Math.max(4, Math.ceil(nodes.maxDegree() / 5)),
          minNodeSpacing: 54,
          padding: pad,
        }),
      );
      break;
    case 'breadthfirst':
      layout = cy.layout(
        layoutOptions({
          name: 'breadthfirst',
          animate: false,
          fit,
          directed: true,
          roots: importRoots(cy),
          spacingFactor: 1.1,
          padding: pad,
        }),
      );
      break;
    case 'dagre':
      layout = cy.layout(
        layoutOptions({
          name: 'dagre',
          animate: false,
          fit,
          rankDir: 'LR',
          nodeSep: 28,
          rankSep: 110,
          edgeSep: 12,
          padding: pad,
        }),
      );
      break;
    default:
      layout = cy.layout(
        layoutOptions({
          name: 'cose-bilkent',
          animate: false,
          fit,
          nodeRepulsion: effectiveRepulsion,
          idealEdgeLength: effectiveEdgeLength,
          edgeElasticity: 0.45,
          nestingFactor: 1.15,
          gravity: 0.48,
          numIter: iterationsFor(nodeCount),
          tile: true,
          tilingPaddingVertical: 12,
          tilingPaddingHorizontal: 12,
        }),
      );
      break;
  }
  running.get(cy)?.stop();
  running.set(cy, layout);
  layout.run();
}

/** One frame, at most: the last call in a burst wins. */
export function rafThrottle<T extends unknown[]>(fn: (...args: T) => void): ((...args: T) => void) & { cancel: () => void } {
  let handle: number | null = null;
  let last: T;
  const wrapped = (...args: T) => {
    last = args;
    if (handle !== null) return;
    handle = requestAnimationFrame(() => {
      handle = null;
      fn(...last);
    });
  };
  wrapped.cancel = () => {
    if (handle !== null) cancelAnimationFrame(handle);
    handle = null;
  };
  return wrapped;
}

export interface CytoscapeHandle {
  cy: cytoscape.Core;
  palette: GraphPalette;
  applyPalette(): void;
  setDisplayOptions(display: GraphDisplayOptions): void;
  destroy(): void;
}

export function createGraph(container: HTMLElement, options: { onPalette?: (p: GraphPalette) => void } = {}): CytoscapeHandle {
  registerGraphLayouts();
  const palette = resolvePalette();
  let displayOptions: GraphDisplayOptions = {};
  const cy = cytoscape({
    container,
    style: buildStylesheet(palette, displayOptions),
    // Renderer budget. `hideEdgesOnViewport` drops off-screen edges - edges are
    // the bottleneck, not nodes. `textureOnViewport` plus `pixelRatio: 1` drops
    // the backing store to CSS pixels, which is most of the fill rate on a
    // software-rendered WebView2.
    hideEdgesOnViewport: true,
    textureOnViewport: true,
    pixelRatio: 1,
    motionBlur: false,
    // The low floor is deliberate: this view is asked to fit a whole project's
    // modules into whatever box it is given, and 150 nodes in a 300px side
    // panel needs a zoom of about 0.15. Clamping at 0.1 would clip the drawing
    // off-screen instead of letting the reader see the shape of it.
    minZoom: 0.05,
    /**
     * The ceiling is not arbitrary. At `maxZoom: 3` the framing floor in
     * `frameDrawing` is unreachable for the smallest node the stylesheet maps
     * (`NODE_MIN_PX`, 14px): 14 x 3 = 42px, which is the speck this ceiling is
     * load-bearing against. 6 lets a lone leaf reach a legible size and gives
     * the reader's own pinch-zoom somewhere to go on a dense hub.
     */
    maxZoom: 6,
    wheelSensitivity: 0.2,
    boxSelectionEnabled: false,
    selectionType: 'single',
    autounselectify: false,
  });

  const applyPalette = () => {
    const next = resolvePalette();
    Object.assign(palette, next);
    // `cy.style(sheet)` replaces the stylesheet wholesale, which is cheaper
    // than diffing rules and cannot leave a stale selector behind.
    cy.style(buildStylesheet(palette, displayOptions));
    options.onPalette?.({ ...palette });
  };

  const setDisplayOptions = (display: GraphDisplayOptions) => {
    displayOptions = { ...display };
    cy.style(buildStylesheet(palette, displayOptions));
  };

  // The caller needs the resolved palette to paint the legend, and the first
  // resolution happens here rather than on the first theme change.
  options.onPalette?.({ ...palette });

  // A theme switch is a class change on <html>; every flavour of it (mode, id,
  // custom) goes through that attribute, so one observer covers all of them.
  const observer = new MutationObserver(() => applyPalette());
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ['class', 'style', 'data-theme'] });

  return {
    cy,
    palette,
    applyPalette,
    setDisplayOptions,
    destroy: () => {
      observer.disconnect();
      cy.destroy();
    },
  };
}

/**
 * The controller's window onto cytoscape.
 *
 * Everything that mutates more than one element goes through `cy.batch()`:
 * without it a 200-edge drill-down is 200 style recalcs spread over 200 frames.
 * The same rule is why `applyViewClasses` takes the whole view at once and
 * diffs it here, rather than the controller looping over nodes itself.
 */
export function createGraphHost(cy: cytoscape.Core, options: { onFit?: () => void } = {}): GraphHost & {
  setLayout(id: string): void;
  select(id: string | null): void;
  zoomBy(factor: number): void;
  setHover(nodeId: string | null): void;
} {
  let layoutId = DEFAULT_LAYOUT;
  /** What `applyViewClasses` last wrote, so a repeat is free. */
  let applied: GraphViewClasses | null = null;
  /** The node under the pointer, if any. */
  let hovered: string | null = null;
  /** The framing clearance, resolved from `--graph-fit-pad`. */
  const metrics = resolveGraphMetrics();

  const select = (id: string | null) => {
    // Nodes and edges share the selection: a tap on either is one choice, and
    // `null` is the canvas tap that clears it.
    cy.elements().unselect();
    if (!id) return;
    const ele = cy.getElementById(id);
    if (ele.nonempty()) ele.select();
  };

  /** Does this element survive the current dim filters? */
  const keptByFilter = (ele: cytoscape.SingularElementArgument, view: GraphViewClasses): boolean => {
    // `group` is a getter on the singular element, not a field.
    const isEdge = ele.group() === 'edges';
    if (view.cyclesOnly) {
      // An edge takes part in a cycle when either end does, which is what the
      // eye needs to follow the dashed ring rather than a dotted half of it.
      const inCycle =
        ele.data('inCycle') === true ||
        (isEdge &&
          (cy.getElementById(String(ele.data('source'))).data('inCycle') === true ||
            cy.getElementById(String(ele.data('target'))).data('inCycle') === true));
      if (inCycle) return true;
      if (!isEdge) return false;
    }
    if (view.isolate?.kind === 'language') {
      const language = String(ele.data('language') ?? '');
      if (!isEdge && language === view.isolate.language) return true;
      // Keep the language's edges: dimming them would leave the isolated
      // islands unconnected and read as "these have no relationships".
      if (isEdge) {
        const from = cy.getElementById(String(ele.data('source'))).data('language');
        const to = cy.getElementById(String(ele.data('target'))).data('language');
        if (from === view.isolate.language || to === view.isolate.language) return true;
      }
      return false;
    }
    return true;
  };

  return {
    setLayout(id: string) {
      layoutId = id;
    },
    select,
    zoomBy(factor: number) {
      cy.zoom({ level: cy.zoom() * factor, renderedPosition: { x: cy.width() / 2, y: cy.height() / 2 } });
    },
    /**
     * The label budget, the edge density and the dim filters, applied as one
     * batched diff.
     *
     * The label set is the important half: removing `haru-label` from every node
     * and adding it back to the hubs would be 150 class writes on every
     * drill-down, so only the nodes whose label state actually changed are
     * touched. The rest of the graph keeps the label it was inserted with.
     */
    applyViewClasses(view: GraphViewClasses) {
      // Only the label set can be diffed: the other three fields describe
      // predicates over every element, and re-running them is one batched pass.
      if (applied && applied.dense === view.dense && applied.cyclesOnly === view.cyclesOnly && sameIsolate(applied.isolate, view.isolate)) {
        const wanted = new Set(view.labeled);
        const stale = applied.labeled.filter((id) => !wanted.has(id));
        const fresh = view.labeled.filter((id) => !applied?.labeled.includes(id));
        if (!stale.length && !fresh.length) return;
        applied = view;
        cy.batch(() => {
          for (const id of stale) {
            const ele = cy.getElementById(id);
            if (ele.nonempty()) ele.removeClass(CLS_LABEL);
          }
          for (const id of fresh) {
            const ele = cy.getElementById(id);
            if (ele.nonempty()) ele.addClass(CLS_LABEL);
          }
        });
        return;
      }

      applied = view;
      const wanted = new Set(view.labeled);
      cy.batch(() => {
        cy.nodes().forEach((node: cytoscape.SingularElementArgument) => {
          const shouldLabel = wanted.has(node.id());
          if (shouldLabel === node.hasClass(CLS_LABEL)) return;
          if (shouldLabel) node.addClass(CLS_LABEL);
          else node.removeClass(CLS_LABEL);
        });

        // Density is an edge-only concern: the class is applied to edges, and
        // the rules that read it only style edges.
        cy.edges().forEach((edge: cytoscape.SingularElementArgument) => {
          if (view.dense === edge.hasClass(CLS_DENSE)) return;
          if (view.dense) edge.addClass(CLS_DENSE);
          else edge.removeClass(CLS_DENSE);
        });

        // Dimming is one predicate over every element rather than per-filter
        // bookkeeping, so the cycle filter and a legend isolation compose.
        cy.elements().forEach((ele: cytoscape.SingularElementArgument) => {
          const keep = keptByFilter(ele, view);
          if (keep === !ele.hasClass(CLS_DIM)) return;
          if (keep) ele.removeClass(CLS_DIM);
          else ele.addClass(CLS_DIM);
        });
      });
    },
    /**
     * Obsidian-style neighborhood spotlight on hover: illuminate the hovered node,
     * its direct neighbors and connecting edges, and gently dim unrelated elements.
     */
    setHover(nodeId: string | null) {
      if (hovered === nodeId) return;
      hovered = nodeId;
      cy.batch(() => {
        const neighborNodeIds = new Set<string>();
        const neighborEdgeIds = new Set<string>();
        if (nodeId) {
          cy.edges().forEach((edge: cytoscape.SingularElementArgument) => {
            const src = String(edge.data('source') ?? '');
            const tgt = String(edge.data('target') ?? '');
            if (src === nodeId || tgt === nodeId) {
              neighborEdgeIds.add(edge.id());
              if (src !== nodeId) neighborNodeIds.add(src);
              if (tgt !== nodeId) neighborNodeIds.add(tgt);
            }
          });
        }
        cy.elements().forEach((ele: cytoscape.SingularElementArgument) => {
          const id = ele.id();
          const isEdge = ele.group() === 'edges';
          if (ele.hasClass(CLS_HOVER) && id !== nodeId) ele.removeClass(CLS_HOVER);
          if (!nodeId) {
            if (ele.hasClass(CLS_NEIGHBOR)) ele.removeClass(CLS_NEIGHBOR);
            if (ele.hasClass(CLS_HOVER_DIM)) ele.removeClass(CLS_HOVER_DIM);
            return;
          }
          const isHovered = !isEdge && id === nodeId;
          const isNeighbor = isEdge ? neighborEdgeIds.has(id) : neighborNodeIds.has(id);
          if (isHovered) {
            if (!ele.hasClass(CLS_HOVER)) ele.addClass(CLS_HOVER);
            if (ele.hasClass(CLS_NEIGHBOR)) ele.removeClass(CLS_NEIGHBOR);
            if (ele.hasClass(CLS_HOVER_DIM)) ele.removeClass(CLS_HOVER_DIM);
          } else if (isNeighbor) {
            if (!ele.hasClass(CLS_NEIGHBOR)) ele.addClass(CLS_NEIGHBOR);
            if (ele.hasClass(CLS_HOVER_DIM)) ele.removeClass(CLS_HOVER_DIM);
          } else {
            if (ele.hasClass(CLS_NEIGHBOR)) ele.removeClass(CLS_NEIGHBOR);
            if (!ele.hasClass(CLS_HOVER_DIM)) ele.addClass(CLS_HOVER_DIM);
          }
        });
      });
    },
    addElements(elements: GraphElement[]) {
      if (!elements.length) return;
      cy.batch(() => {
        cy.add(elements as unknown as cytoscape.ElementDefinition[]);
        // Degree drives both the size mapping and the concentric ordering, so
        // the endpoints of the new edges are the only elements whose data has
        // to be touched - never the whole graph.
        const touched = new Set<string>();
        for (const el of elements) {
          if (el.group === 'edges') {
            const src = el.data.source;
            const tgt = el.data.target;
            if (typeof src === 'string') touched.add(src);
            if (typeof tgt === 'string') touched.add(tgt);
          }
        }
        touched.forEach((id) => {
          const ele = cy.getElementById(id);
          if (ele.empty()) return;
          ele.data('degree', ele.connectedEdges().length);
        });
      });
    },
    /**
     * The whole drawing in one batch. Used when the shape changes - the
     * grouping mode, a drill-in, an orphan state - where a per-element diff
     * would be both slower and describing a drawing that no longer exists.
     */
    replaceElements(elements: GraphElement[]) {
      hovered = null;
      cy.batch(() => {
        cy.elements().remove();
        if (elements.length) cy.add(elements as unknown as cytoscape.ElementDefinition[]);
      });
      // The new elements carry none of the old view classes, so the next
      // `applyViewClasses` has to walk the whole set rather than diff it.
      applied = null;
    },
    removeElements(nodeIds: string[], edgeKeys: string[]) {
      if (!nodeIds.length && !edgeKeys.length) return;
      cy.batch(() => {
        for (const id of nodeIds) cy.remove(cy.getElementById(id));
        for (const key of edgeKeys) cy.remove(cy.getElementById(edgeRef(key)));
      });
    },
    addClass(ids: string[], cls: string) {
      if (!ids.length) return;
      cy.batch(() => {
        for (const id of ids) {
          const ele = cy.getElementById(id);
          if (ele.nonempty()) ele.addClass(cls);
        }
      });
    },
    removeClass(ids: string[], classes: string[]) {
      if (!ids.length) return;
      cy.batch(() => {
        for (const id of ids) {
          const ele = cy.getElementById(id);
          if (ele.nonempty()) ele.removeClass(classes);
        }
      });
    },
    centreNode(nodeId: string) {
      const ele = cy.getElementById(nodeId);
      if (ele.empty()) return;
      cy.animate({ center: { eles: ele }, duration: 220, easing: 'ease-out-cubic' });
    },
    viewport(): Viewport {
      // `cy.viewport()` with no argument is the documented getter; the shipped
      // `.d.ts` only declares the setter overload, hence the narrowing.
      const v = (cy as unknown as { viewport(): { pan: cytoscape.Position; zoom: number } }).viewport();
      return { pan: { x: v.pan.x, y: v.pan.y }, zoom: v.zoom };
    },
    setViewport(v: Viewport) {
      cy.viewport({ pan: v.pan, zoom: v.zoom });
    },
    /**
     * Frame the whole drawing, and frame a *small* drawing honestly.
     *
     * `cy.fit` is the right call for a real graph and the wrong one for one or
     * two nodes: it divides the canvas by the drawing's box, so a lone 40px
     * node asks for a zoom of ~17, `maxZoom` clamps it to 3, and the reader is
     * left with a small circle adrift in an empty canvas and its label printed
     * across it. `frameDrawing` owns that decision (see `graphModel.ts`), and
     * this is only the adapter: it measures, asks, and writes the viewport.
     * Nothing is drawn when there is nothing to draw - an empty fit against an
     * empty box divides by zero and used to leave the viewport somewhere else
     * entirely.
     */
    fit() {
      const nodes = cy.nodes();
      const count = nodes.length;
      if (count === 0) {
        options.onFit?.();
        return;
      }
      const box = nodes.boundingBox({ includeLabels: true, includeNodes: true, includeEdges: false });
      const frame = frameDrawing({
        nodeCount: count,
        bbox: { x: box.x1, y: box.y1, w: box.w, h: box.h },
        viewport: { w: cy.width(), h: cy.height() },
        padding: metrics.fitPad,
        soloMinPx: metrics.soloMinPx,
        soloShare: metrics.soloShare,
        minZoom: cy.minZoom(),
        maxZoom: cy.maxZoom(),
      });
      if (!frame) {
        options.onFit?.();
        return;
      }
      if (count <= SOLO_DRAWING_NODES) {
        // Centring the node rather than fitting the box: at this size the node's
        // own label is the widest thing about it, and a box centred on the label
        // puts the circle off-axis.
        cy.viewport({ zoom: frame.zoom, pan: { x: 0, y: 0 } });
        cy.center(nodes);
      } else {
        cy.fit(undefined, Math.min(metrics.fitPad, 16));
      }
      options.onFit?.();
    },
    relayout() {
      runLayout(cy, layoutId, { fit: false });
    },
  };
}

/** True when two legend isolations select the same set of elements. */
function sameIsolate(a: GraphViewClasses['isolate'], b: GraphViewClasses['isolate']): boolean {
  if (a === null || b === null) return a === b;
  if (a.kind === 'cycle' && b.kind === 'cycle') return true;
  return a.kind === 'language' && b.kind === 'language' && a.language === b.language;
}

/**
 * The component is rendered both in a ~420px side panel and across a whole
 * workbench stage, so it may assume neither. One observer, reporting the
 * measured content-box width: the canvas has to be told its box changed, and
 * the panel has to be told how much room it has - the layout is a function of
 * that width, so it is the same measurement rather than a second observer.
 *
 * What this deliberately does *not* do is re-run a physics layout per resize
 * frame: the old version did, which meant dragging the sidebar edge ran a
 * 1,200-iteration CoSE-Bilkent solve on every intermediate width. Resizing is a
 * viewport change; the caller throttles its own redraw with `rafThrottle`.
 */
export function observeResize(container: HTMLElement, onResize: (width: number) => void): () => void {
  const observer = new ResizeObserver((entries) => {
    // Only the latest entry matters; earlier ones are already superseded.
    onResize(entries[entries.length - 1]?.contentRect.width ?? container.clientWidth);
  });
  observer.observe(container);
  onResize(container.clientWidth);
  return () => observer.disconnect();
}
