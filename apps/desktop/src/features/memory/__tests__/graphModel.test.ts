/**
 * The graph model: how a `GraphJson` becomes cytoscape elements, and the two
 * invariants that keep the view fast and theme-correct.
 *
 * The first is class-based styling. A `style()` call re-runs the style cascade
 * for that element, so per-element styling of a 300-node drill-down is 300
 * recalcs in one frame; the whole point of the `classes` array is that there is
 * nowhere else to put a colour.
 *
 * The second is that canvas cannot resolve `var()`. Every colour is written as
 * a token expression here and resolved later against the live cascade, so a
 * theme switch re-tints all 16 themes without a hardcoded hex surviving
 * anywhere in this feature.
 */
import { describe, it, expect } from 'vitest';
import type { GraphEdge, GraphJson, GraphNode } from '../../../lib/api/memory';
import { tokensCss } from '../../../packages/ui/tokens/__tests__/tokenSource';
import {
  CLS_CLUSTER,
  CLS_CYCLE,
  CLS_CYCLE_EDGE,
  CLS_DENSE,
  CLS_DIM,
  CLS_EXPANDED,
  CLS_FOCUS,
  CLS_HOVER,
  CLS_HOVER_DIM,
  CLS_LABEL,
  CLS_LEAF,
  CLS_MATCH,
  CLS_NEIGHBOR,
  CLS_PENDING,
  EDGE_COLOR_EXPRESSIONS,
  GRAPH_COLOR_EXPRESSIONS,
  GRAPH_FONT_EXPRESSIONS,
  KIND_COLOR_EXPRESSIONS,
  LABEL_MAX_CHARS,
  GRAPH_METRIC_EXPRESSIONS,
  GRAPH_METRIC_FALLBACK_PX,
  GRAPH_METRIC_FALLBACK_SOLO_SHARE,
  LANGUAGE_COLOR_EXPRESSIONS,
  SOLO_DRAWING_NODES,
  addedKeys,
  buildLegend,
  buildStylesheet,
  degreesOf,
  edgeKey,
  frameDrawing,
  hubLabelIds,
  idKind,
  isInCycle,
  kindClass,
  languageOf,
  resolveCssLength,
  resolveCssRatio,
  resolveGraphMetrics,
  resolvePalette,
  shortLabelOf,
  sizeOf,
  toElements,
  type FrameRequest,
} from '../graph/graphModel';

const node = (id: string, over: Partial<GraphNode> = {}): GraphNode => ({
  id,
  label: id,
  node_type: 'file',
  metadata: {},
  ...over,
});

const edge = (source: string, target: string, over: Partial<GraphEdge> = {}): GraphEdge => ({
  source,
  target,
  kind: 'imports',
  ...over,
});

const graph = (nodes: GraphNode[], edges: GraphEdge[] = []): GraphJson => ({ nodes, edges, groups: [] });

const selectors = (rules: { selector: string }[]): string[] => rules.map((r) => r.selector);

describe('graph elements', () => {
  it('never carries a style property - classes are the only styling surface', () => {
    const elements = toElements(
      graph(
        [
          node('community:1', { node_type: 'community', metadata: { member_count: 40, in_cycle: true } }),
          node('dir:src', { node_type: 'file', file: 'src/main.rs' }),
        ],
        [edge('community:1', 'dir:src', { in_cycle: true })],
      ),
      { matches: ['dir:src'] },
    );

    for (const el of elements) {
      expect(el, `${el.data.id} must not carry a style`).not.toHaveProperty('style');
      expect(el.classes.length, `${el.data.id} must carry at least one class`).toBeGreaterThan(0);
    }
  });

  it('sizes from mapped data, not from a per-element width', () => {
    const big = node('community:big', { node_type: 'community', metadata: { member_count: 900 } });
    const small = node('community:small', { node_type: 'community', metadata: { member_count: 2 } });
    const hub = node('n:hub');
    const edgeList = [edge(hub.id, 'a'), edge(hub.id, 'b'), edge(hub.id, 'c')];

    expect(sizeOf(big, 0)).toBeGreaterThan(sizeOf(small, 0));
    expect(sizeOf(hub, 3)).toBeGreaterThan(sizeOf(hub, 0));

    const [hubEl] = toElements(graph([hub], edgeList)).filter((e) => e.group === 'nodes');
    // The width lives in the stylesheet's `mapData`, so the element only has to
    // carry the number it maps from - which is the degree here.
    expect(hubEl.data.size).toBe(sizeOf(hub, 3));
    expect(hubEl.data.degree).toBe(3);
    expect(String(hubEl.data.width ?? '')).toBe('');
  });

  it('resolves degree over the whole loaded edge set', () => {
    const elements = toElements(graph([node('a'), node('b'), node('c')], [edge('a', 'b'), edge('a', 'c')]));
    const byId = new Map(elements.filter((e) => e.group === 'nodes').map((e) => [e.data.id, e.data]));
    expect(byId.get('a')?.degree).toBe(2);
    expect(byId.get('b')?.degree).toBe(1);
    expect(degreesOf([edge('a', 'b'), edge('a', 'b')]).get('a')).toBe(2);
  });

  it('classifies ids, kinds and languages', () => {
    expect(idKind('community:7')).toBe('community');
    expect(idKind('dir:src/lib')).toBe('dir');
    expect(idKind('graph_nodes:42')).toBe('node');
    expect(kindClass('file')).toBe('haru-kind-file');
    expect(languageOf(node('x', { file: 'src/a.rs' }))).toBe('rust');
    expect(languageOf(node('x', { file: 'a.tsx' }))).toBe('typescript');
    // A community has no file of its own; the dominant language arrives in
    // metadata and must win over nothing.
    expect(languageOf(node('community:1', { node_type: 'community', metadata: { language: 'Rust' } }))).toBe('rust');
    expect(languageOf(node('x'))).toBe('other');
  });

  it('marks a cycle from node metadata and from the edge', () => {
    const inCycle = node('c:1', { metadata: { in_cycle: true } });
    const counted = node('c:2', { metadata: { in_cycle_count: 2 } });
    const clean = node('c:3');
    expect(isInCycle(inCycle)).toBe(true);
    expect(isInCycle(counted)).toBe(true);
    expect(isInCycle(clean)).toBe(false);

    const elements = toElements(graph([inCycle, counted, clean], [edge(inCycle.id, clean.id, { in_cycle: true })]));
    const cycleNode = elements.find((e) => e.group === 'nodes' && e.data.id === 'c:1');
    const cycleEdge = elements.find((e) => e.group === 'edges');
    expect(cycleNode?.classes).toContain(CLS_CYCLE);
    expect(cycleNode?.data.inCycle).toBe(true);
    expect(cycleEdge?.classes).toContain(CLS_CYCLE_EDGE);
    // An edge that is not flagged must not be, whatever the endpoints are.
    expect(toElements(graph([inCycle, clean], [edge(inCycle.id, clean.id)]))[1].classes).not.toContain(CLS_CYCLE_EDGE);
  });

  it('marks search matches and expanded / leaf nodes with classes', () => {
    const elements = toElements(graph([node('a'), node('b')], [edge('a', 'b')]), {
      matches: ['b'],
      expanded: new Set(['a']),
    });
    const byId = new Map(elements.filter((e) => e.group === 'nodes').map((e) => [e.data.id, e.classes]));
    expect(byId.get('a')).toContain(CLS_EXPANDED);
    expect(byId.get('b')).toContain(CLS_MATCH);
    // `b` has an edge, so it is not a dead end.
    expect(byId.get('b')).not.toContain(CLS_LEAF);
    const lonely = toElements(graph([node('solo')])).find((e) => e.group === 'nodes');
    expect(lonely?.classes).toContain(CLS_LEAF);
  });

  it('gives every node and edge a unique cytoscape id', () => {
    const elements = toElements(graph([node('a'), node('b')], [edge('a', 'b')]));
    const ids = elements.map((e) => e.data.id);
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids).toContain('edge:imports|a|b');
  });
});

describe('graph diffing', () => {
  it('reports only what the next graph adds', () => {
    const before = graph([node('a')], []);
    const after = graph([node('a'), node('b')], [edge('a', 'b')]);
    expect(addedKeys(before, after)).toEqual({ nodes: ['b'], edges: ['imports|a|b'] });
    expect(addedKeys(after, after)).toEqual({ nodes: [], edges: [] });
    // Going the other way is a collapse, and the diff says so.
    expect(addedKeys(after, before)).toEqual({ nodes: [], edges: [] });
  });

  it('keys an edge by kind and both endpoints', () => {
    expect(edgeKey(edge('a', 'b', { kind: 'imports' }))).toBe('imports|a|b');
    expect(edgeKey(edge('a', 'b', { kind: 'uses' }))).not.toBe(edgeKey(edge('a', 'b', { kind: 'imports' })));
  });
});

describe('graph stylesheet', () => {
  const rules = buildStylesheet(resolvePalette());

  it('is keyed on classes, never on element identity', () => {
    for (const selector of selectors(rules)) {
      expect(selector, `per-id selector: ${selector}`).not.toMatch(/\[/);
      expect(selector, `per-id selector: ${selector}`).not.toMatch(/["']/);
    }
  });

it('has a rule for every class the view ever puts on an element', () => {
    // The classes the host stamps after insertion, not just the ones an element
    // is built with: `haru-label` is the label budget and `haru-hover` is the
    // pointer, and both are applied to elements that already exist.
    const emitted = [
      CLS_CLUSTER,
      CLS_CYCLE,
      CLS_CYCLE_EDGE,
      CLS_DENSE,
      CLS_DIM,
      CLS_EXPANDED,
      CLS_FOCUS,
      CLS_HOVER,
      CLS_HOVER_DIM,
      CLS_LABEL,
      CLS_LEAF,
      CLS_MATCH,
      CLS_NEIGHBOR,
      CLS_PENDING,
    ];
    const sample = toElements(
      graph(
        [node('community:1', { node_type: 'community', metadata: { member_count: 40, in_cycle: true } }), node('dir:a', { file: 'a.rs' })],
        [edge('community:1', 'dir:a', { in_cycle: true })],
      ),
      { matches: ['dir:a'], expanded: new Set(['community:1']) },
    );
    const classes = new Set(emitted);
    for (const el of sample) for (const c of el.classes) classes.add(c);
    for (const kind of Object.keys(KIND_COLOR_EXPRESSIONS)) classes.add(kindClass(kind));
    classes.add(kindClass('something-the-backend-invented'));
    for (const lang of Object.keys(LANGUAGE_COLOR_EXPRESSIONS)) classes.add(`haru-lang-${lang}`);

    // Every `haru-` class named by a selector, whether the selector is
    // `.haru-x`, `node.haru-x` or `edge.haru-x`.
    const styled = new Set(rules.flatMap((r) => [...r.selector.matchAll(/\.(haru-[a-z0-9-]+)/g)].map((m) => m[1])));
    // `haru-kind-something-the-backend-invented` is deliberately unstyled: an
    // unknown kind falls back to the base node rule rather than needing a
    // palette entry for every string the backend can invent.
    const unstyled = [...classes].filter((c) => !styled.has(c) && !c.startsWith('haru-kind-'));
    expect(unstyled, `classes with no stylesheet rule: ${unstyled.join(', ')}`).toEqual([]);
  });

  it('says nothing at all until a node earns a label', () => {
    // The defect this replaces: 150 nodes each drawing its own name at every
    // zoom is what made the graph unreadable, so the base rule is silent and
    // the label classes are the only way text appears.
    const nodeRule = rules.find((r) => r.selector === 'node');
    expect(nodeRule?.style['text-opacity']).toBe(0);
    const labelRule = rules.find((r) => r.selector === `node.${CLS_LABEL}`);
    expect(labelRule?.style['text-opacity']).toBe(1);
    // Gated on legibility rather than on node size.
    expect(Number(labelRule?.style['min-zoomed-font-size'])).toBeGreaterThan(0);
    // Focus and hover are the exceptions: they always say the name.
    const pointerRules = rules.filter((r) => r.selector.includes(CLS_HOVER) || r.selector.includes(CLS_FOCUS));
    const alwaysNamed = pointerRules.find((r) => r.style['text-opacity'] === 1 && r.style['min-zoomed-font-size'] === 0);
    expect(alwaysNamed, 'focus and hover must label at any zoom').toBeDefined();
  });

  it('never lets a label grow wider than the node it names', () => {
    const nodeRule = rules.find((r) => r.selector === 'node');
    expect(nodeRule?.style['text-wrap']).toBe('ellipsis');
    // Mapped from the node's own size, so a 14px node cannot carry a 200px name.
    expect(String(nodeRule?.style['text-max-width'])).toMatch(/^mapData\(size,/);
    const long = node('symbol', { label: 'a-really-long-symbol-name-that-does-not-fit', file: 'src/a.ts' });
    expect(shortLabelOf(long).length).toBeLessThanOrEqual(LABEL_MAX_CHARS);
    expect(shortLabelOf(long).endsWith('…')).toBe(true);
  });

  it('names the top-N hubs and nobody else', () => {
    // 150 files in a ring: nobody is a hub, so the budget is spent on the few
    // that are connected to everything.
    const nodes = Array.from({ length: 150 }, (_, i) => node(`f:${i}`));
    const edges: GraphEdge[] = [{ source: 'f:0', target: 'f:1', kind: 'imports' }];
    for (let i = 0; i < 120; i += 1) edges.push({ source: 'f:0', target: `f:${i + 2}`, kind: 'uses' });
    const elements = toElements(graph(nodes, edges));
    const labelled = elements.filter((e) => e.classes.includes(CLS_LABEL)).map((e) => String(e.data.id));
    expect(labelled.length).toBeLessThanOrEqual(12);
    expect(labelled).toEqual(['f:0']);
    // A set small enough to read names itself completely.
    expect(hubLabelIds(nodes.slice(0, 3), degreesOf(edges.slice(0, 2)))).toHaveLength(3);
  });

  it('marks the nodes that carry a name with a class, not with a style', () => {
    const elements = toElements(graph([node('a'), node('b')], [edge('a', 'b')]));
    for (const el of elements) expect(el).not.toHaveProperty('style');
    expect(elements.filter((e) => e.group === 'nodes').every((e) => e.classes.includes(CLS_LABEL))).toBe(true);
  });

  it('takes node size from one mapData declaration', () => {
    const nodeRule = rules.find((r) => r.selector === 'node');
    expect(nodeRule?.style.width).toMatch(/^mapData\(size,/);
    expect(nodeRule?.style.height).toMatch(/^mapData\(size,/);
  });

  it('paints no literal colour - every value comes from a resolved token', () => {
    const literal = /#[0-9a-fA-F]{3,8}\b|\brgba?\(/;
    for (const [, value] of Object.entries(GRAPH_COLOR_EXPRESSIONS)) {
      expect(value, `literal colour in GRAPH_COLOR_EXPRESSIONS: ${value}`).not.toMatch(literal);
    }
    for (const table of [KIND_COLOR_EXPRESSIONS, LANGUAGE_COLOR_EXPRESSIONS, EDGE_COLOR_EXPRESSIONS]) {
      for (const [key, value] of Object.entries(table)) {
        expect(value, `literal colour for ${key}: ${value}`).not.toMatch(literal);
        expect(value, `${key} must be a token expression`).toMatch(/var\(--/);
      }
    }
  });

  it('references only tokens tokens.css actually declares', () => {
    const declared = new Set([...tokensCss.matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)].map((m) => m[1]));
    const sources = [
      ...Object.values(GRAPH_COLOR_EXPRESSIONS),
      ...Object.values(GRAPH_FONT_EXPRESSIONS),
      ...Object.values(KIND_COLOR_EXPRESSIONS),
      ...Object.values(LANGUAGE_COLOR_EXPRESSIONS),
      ...Object.values(EDGE_COLOR_EXPRESSIONS),
    ];
    const referenced = new Set(sources.flatMap((s) => [...s.matchAll(/var\(\s*(--[a-zA-Z0-9-]+)/g)].map((m) => m[1])));
    const missing = [...referenced].filter((t) => !declared.has(t));
    expect(missing, `undefined token(s): ${missing.join(', ')}`).toEqual([]);
  });
});

/**
 * The framing metrics: the numbers cytoscape cannot read from CSS itself.
 *
 * Canvas has no cascade, so `--graph-fit-pad` and `--graph-solo-min-px` reach
 * cytoscape through the same hidden probe the palette uses. That probe is a
 * no-op under jsdom, so the fallbacks are load-bearing for every test in this
 * file — and a fallback of `0` would silently frame every drawing against a
 * zero-width canvas, which is the bug this whole block guards against.
 */
describe('graph framing metrics', () => {
  it('declares every metric token tokens.css actually has', () => {
    const declared = new Set([...tokensCss.matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)].map((m) => m[1]));
    const referenced = new Set(
      Object.values(GRAPH_METRIC_EXPRESSIONS).flatMap((s) => [...s.matchAll(/var\(\s*(--[a-zA-Z0-9-]+)/g)].map((m) => m[1])),
    );
    const missing = [...referenced].filter((t) => !declared.has(t));
    expect(missing, `undefined token(s): ${missing.join(', ')}`).toEqual([]);
  });

  it('paints no literal value in a metric expression', () => {
    for (const [key, value] of Object.entries(GRAPH_METRIC_EXPRESSIONS)) {
      expect(value, `${key} must be a token expression`).toMatch(/^var\(--/);
      expect(value, `literal metric for ${key}`).not.toMatch(/#|rgba?\(/);
    }
  });

  it('falls back to a usable value when the cascade cannot be read', () => {
    // jsdom resolves no custom property, so this is the path every test takes.
    // The values are asserted rather than merely "non-zero" because a fallback
    // of 0 is the failure mode these exist to prevent.
    expect(resolveCssLength(GRAPH_METRIC_EXPRESSIONS.fitPad, GRAPH_METRIC_FALLBACK_PX.fitPad))
      .toBe(GRAPH_METRIC_FALLBACK_PX.fitPad);
    expect(resolveCssLength(GRAPH_METRIC_EXPRESSIONS.soloMinPx, GRAPH_METRIC_FALLBACK_PX.soloMinPx))
      .toBe(GRAPH_METRIC_FALLBACK_PX.soloMinPx);
    expect(resolveCssRatio(GRAPH_METRIC_EXPRESSIONS.soloShare, GRAPH_METRIC_FALLBACK_SOLO_SHARE))
      .toBe(GRAPH_METRIC_FALLBACK_SOLO_SHARE);
  });

  it('reports the same three numbers the host frames against', () => {
    const metrics = resolveGraphMetrics();
    expect(metrics.fitPad).toBeGreaterThan(0);
    expect(metrics.soloMinPx).toBeGreaterThan(0);
    // A share, not a length: > 1 would mean "fill the canvas" and frame every
    // lone node larger than the panel it is in.
    expect(metrics.soloShare).toBeGreaterThan(0);
    expect(metrics.soloShare).toBeLessThanOrEqual(1);
  });
});

/**
 * `frameDrawing` is the whole of the "empty canvas with one tiny circle in it"
 * bug, and it is pure precisely so it can be asserted here with no canvas.
 */
describe('graph framing', () => {
  /* The ceiling the core is configured with (`cytoscapeSetup.ts`). It is not 3:
     at 3, the smallest node the stylesheet maps (14px) tops out at 42px
     apparent, which is the speck the framing floor exists to prevent. */
  const CORE_MAX_ZOOM = 6;

  const base: FrameRequest = {
    nodeCount: 1,
    bbox: { x: 0, y: 0, w: 40, h: 40 },
    viewport: { w: 800, h: 600 },
    padding: 28,
    soloMinPx: 48,
    soloShare: 0.25,
    minZoom: 0.05,
    maxZoom: CORE_MAX_ZOOM,
  };

  it('refuses to frame an empty drawing at all', () => {
    // `cy.fit` against an empty box divides by zero; the answer here is "do
    // nothing", so the caller leaves the viewport where it was.
    expect(frameDrawing({ ...base, nodeCount: 0 })).toBeNull();
  });

  it('refuses to frame into a canvas the padding has already consumed', () => {
    expect(frameDrawing({ ...base, viewport: { w: 40, h: 40 } })).toBeNull();
  });

  it('gives a lone node a legible size instead of a speck in an empty canvas', () => {
    // A small node in a small panel: the ceiling is nowhere near binding, so this
    // is the case the floor is written for. `cy.fit` would divide 344 by 14 and
    // answer a zoom of 24, `maxZoom` would clamp it to 3, and a 14px node would
    // be a 42px speck in a 400px panel.
    const small = frameDrawing({
      ...base,
      bbox: { x: 0, y: 0, w: 14, h: 14 },
      viewport: { w: 400, h: 300 },
    });
    expect(small).not.toBeNull();
    expect(14 * small!.zoom).toBeGreaterThanOrEqual(base.soloMinPx);
    // `toBeCloseTo` rather than `toBeGreaterThanOrEqual`: the share is what the
    // zoom was *asked* for and float division can land a hundredth under it.
    expect(14 * small!.zoom).toBeCloseTo(244 * base.soloShare, 5);
    // And the ceiling, not the arithmetic, is what bounds it.
    expect(small!.zoom).toBeLessThan(base.maxZoom);
  });

  it('takes the share when it asks for more than the floor allows', () => {
    // A 40px node in an 800x600 canvas: 28% of the short side is 152px, which is
    // more than the 48px floor. The share is the binding constraint here.
    const frame = frameDrawing(base);
    expect(frame).not.toBeNull();
    expect(40 * frame!.zoom).toBeCloseTo(544 * base.soloShare, 5);
    expect(40 * frame!.zoom).toBeGreaterThan(base.soloMinPx);
  });

  it('lets maxZoom win when the share asks for more than it allows', () => {
    // Documented rather than accidental: a 40px node in a 600px-tall canvas asks
    // for 28% of 544 = 152px, i.e. a zoom of 3.8. At a ceiling of 3 that is
    // clamped to 120px, which is what this test's sibling asserts is too small;
    // the ceiling was raised to 6 so the answer is the share instead. Asserted
    // here so a future lowering of `maxZoom` cannot reintroduce the speck
    // silently.
    const clamped = frameDrawing({ ...base, maxZoom: 3 });
    expect(40 * clamped!.zoom).toBe(120);
    expect(frameDrawing(base)!.zoom).toBeCloseTo(544 * base.soloShare / 40, 5);
  });

  it('still grows the node past the floor when the canvas is large', () => {
    // The share, not the floor, is what a wide stage is given: a bigger panel
    // gets a bigger node rather than the same 48px circle in more background.
    const frame = frameDrawing({ ...base, viewport: { w: 2000, h: 1400 } });
    const floorOnly = GRAPH_METRIC_FALLBACK_PX.soloMinPx / base.bbox.w;
    expect(frame!.zoom).toBeGreaterThan(floorOnly);
  });

  it('scales a lone node with the panel rather than leaving it the same speck', () => {
    // Promoted from a ~420px rail to the whole stage: the node should get bigger,
    // because the share of the canvas it occupies grew.
    const small = frameDrawing({ ...base, viewport: { w: 400, h: 300 } });
    const large = frameDrawing({ ...base, viewport: { w: 1200, h: 900 } });
    expect(small).not.toBeNull();
    expect(large).not.toBeNull();
    expect(large!.zoom).toBeGreaterThan(small!.zoom);
  });

  it('never inflates a lone node past the panel it is in', () => {
    // A tiny canvas is the ceiling on the floor: the node fits, it does not
    // overflow.
    const frame = frameDrawing({ ...base, viewport: { w: 120, h: 120 } });
    expect(frame).not.toBeNull();
    expect(frame!.zoom * base.bbox.w).toBeLessThanOrEqual(120 - base.padding * 2);
  });

  it('centres the drawing rather than framing on its corner', () => {
    const frame = frameDrawing({ ...base, bbox: { x: 100, y: 40, w: 40, h: 40 } });
    // 100 + 40/2: the middle of the box, which is where `cy.center` puts it.
    expect(frame!.centre).toEqual({ x: 120, y: 60 });
  });

  it('leaves a node that is already legible at its natural size', () => {
    // The floor is a floor, not a target: a 400px node is not shrunk to 48px.
    const frame = frameDrawing({ ...base, bbox: { x: 0, y: 0, w: 400, h: 400 } });
    expect(frame!.zoom).toBe(1);
  });

  it('frames a two-node drawing on the same floor as a lone one', () => {
    // `SOLO_DRAWING_NODES` is 2, not 1: a node and its single neighbour is still
    // "the whole thing", and at a fit zoom it is two circles at the far corners
    // of an otherwise empty canvas.
    const pair = frameDrawing({ ...base, nodeCount: SOLO_DRAWING_NODES, bbox: { x: 0, y: 0, w: 90, h: 40 } });
    expect(pair!.zoom).toBeGreaterThan(1);
    expect(90 * pair!.zoom).toBeGreaterThanOrEqual(base.soloMinPx);
  });

  it('frames a real graph by fitting it, which is the ordinary answer', () => {
    // Above `SOLO_DRAWING_NODES` the floor does not apply at all: the drawing
    // uses the canvas.
    const count = SOLO_DRAWING_NODES + 1;
    const frame = frameDrawing({ ...base, nodeCount: count, bbox: { x: 0, y: 0, w: 300, h: 200 } });
    expect(frame).not.toBeNull();
    // min(744/300, 544/200) = 2.48 — the width binds.
    expect(frame!.zoom).toBeCloseTo(744 / 300, 5);
    // And never below the floor, which a very spread-out drawing would otherwise
    // fall under.
    expect(frame!.zoom).toBeGreaterThanOrEqual(base.minZoom);
  });

  it('clamps both branches to the zoom bounds it was given', () => {
    // A drawing wider than the canvas by a factor of 100 would ask for 0.0074,
    // which is below `minZoom`; a 1px drawing would ask for 744, above `maxZoom`.
    const tooSmall = frameDrawing({ ...base, nodeCount: 50, bbox: { x: 0, y: 0, w: 100_000, h: 100_000 } });
    const tooBig = frameDrawing({ ...base, bbox: { x: 0, y: 0, w: 1, h: 1 } });
    expect(tooSmall!.zoom).toBe(base.minZoom);
    expect(tooBig!.zoom).toBe(base.maxZoom);
  });
});

describe('graph legend', () => {
  it('lists the languages actually on screen and a cycle entry when one exists', () => {
    const palette = resolvePalette();
    const entries = buildLegend(
      [node('a', { file: 'a.rs' }), node('b', { file: 'b.rs' }), node('c', { file: 'c.py' }), node('d', { metadata: { in_cycle: true } })],
      palette,
    );
    expect(entries.map((e) => e.id)).toContain('rust');
    expect(entries.map((e) => e.id)).toContain('python');
    expect(entries.find((e) => e.id === 'rust')?.label).toContain('2');
    expect(entries.map((e) => e.id)).toContain('cycle');
  });

  it('does not invent languages that are not loaded', () => {
    const palette = resolvePalette();
    const entries = buildLegend([node('a', { file: 'a.rs' })], palette);
    expect(entries.map((e) => e.id)).not.toContain('go');
  });
});
