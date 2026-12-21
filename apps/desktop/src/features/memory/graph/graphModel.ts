/**
 * GraphJson -> cytoscape elements, the class vocabulary, and the stylesheet.
 *
 * Two rules shape this file.
 *
 * 1. **Class-based styling, never per-element `style()`.** A `style()` call
 *    re-runs the style cascade for that element, so styling 300 nodes one at a
 *    time during a drill-down is 300 recalcs in one frame. Everything is
 *    expressed as a class plus (at most) a *mapped* data property, which
 *    cytoscape resolves from a single `mapData` on the node.
 * 2. **The canvas renderer cannot resolve `var()`.** `ctx.fillStyle = 'var(--accent)'`
 *    is silently ignored, so the theme tokens are resolved through a hidden
 *    probe element in the live cascade and handed to cytoscape as concrete
 *    colours. Every value below is still written as a token expression, so a
 *    theme switch re-resolves the whole palette (see `cytoscapeSetup.ts`).
 */
import type { GraphEdge, GraphJson, GraphNode } from '../../../lib/api/memory';

// -- identity -----------------------------------------------------------------

/** `kind|source|target` - readable in a test and stable across responses. */
export const edgeKey = (e: GraphEdge): string => `${e.kind}|${e.source}|${e.target}`;

/** Element keys are namespaced so a node and an edge can never collide. */
export const edgeRef = (key: string): string => `edge:${key}`;

// -- class vocabulary ---------------------------------------------------------
// Every class is a `haru-` name (house rule) and every one of them has a rule
// in `buildStylesheet`, so a class that styles nothing is a test failure rather
// than an invisible no-op.

export const CLS_CYCLE = 'haru-cycle';
export const CLS_MATCH = 'haru-match';
export const CLS_FOCUS = 'haru-focus';
export const CLS_DIM = 'haru-dim';
export const CLS_LEAF = 'haru-leaf';
export const CLS_EXPANDED = 'haru-expanded';
export const CLS_PENDING = 'haru-pending';
export const CLS_CYCLE_EDGE = 'haru-cycle-edge';
/** The label is drawn. The one class that decides whether a node has a name. */
export const CLS_LABEL = 'haru-label';
/** The pointer is over this node: its label appears without a click. */
export const CLS_HOVER = 'haru-hover';
/** Applied to every element when the edge count makes the canvas a scribble. */
export const CLS_DENSE = 'haru-dense';
/** A module/language super-node from the client-side aggregation. */
export const CLS_CLUSTER = 'haru-cluster';
/** The node has an open graph note. Applied and removed by the panel. */
export const CLS_NOTED = 'haru-noted';
/** Applied to neighbors + connecting edges of the hovered node (Obsidian highlight). */
export const CLS_NEIGHBOR = 'haru-neighbor';
/** Dimmed elements outside the hovered neighborhood. */
export const CLS_HOVER_DIM = 'haru-hover-dim';

export interface GraphDisplayOptions {
  showArrows?: boolean;
  edgeOpacity?: number;
  textFadeZoom?: number;
}

const KIND_CLASS_PREFIX = 'haru-kind-';
const LANG_CLASS_PREFIX = 'haru-lang-';
const EDGE_KIND_CLASS_PREFIX = 'haru-edge-';

export const kindClass = (nodeType: string): string =>
  `${KIND_CLASS_PREFIX}${slug(nodeType) || 'other'}`;
export const langClass = (language: string): string =>
  `${LANG_CLASS_PREFIX}${slug(language) || 'other'}`;
export const edgeKindClass = (kind: string): string =>
  `${EDGE_KIND_CLASS_PREFIX}${slug(kind) || 'other'}`;

/** Class names are CSS-ish tokens: lowercase, alphanumeric + dash only. */
export const slug = (raw: string): string =>
  String(raw ?? '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');

// -- node attributes ----------------------------------------------------------

/** 30k nodes are 30k SQLite rows; `dir:` and `community:` are aggregates. */
export function idKind(id: string): 'community' | 'dir' | 'node' {
  if (id.startsWith('community:')) return 'community';
  if (id.startsWith('dir:')) return 'dir';
  return 'node';
}

const EXT_LANGUAGES: Record<string, string> = {
  rs: 'rust',
  ts: 'typescript',
  tsx: 'typescript',
  js: 'javascript',
  jsx: 'javascript',
  mjs: 'javascript',
  cjs: 'javascript',
  py: 'python',
  go: 'go',
  rb: 'ruby',
  java: 'java',
  kt: 'kotlin',
  cs: 'csharp',
  c: 'c',
  h: 'c',
  cc: 'cpp',
  cpp: 'cpp',
  hpp: 'cpp',
  php: 'php',
  swift: 'swift',
  sh: 'shell',
  sql: 'sql',
  json: 'json',
  toml: 'toml',
  yml: 'yaml',
  yaml: 'yaml',
  md: 'markdown',
  css: 'css',
  scss: 'css',
  html: 'html',
  svelte: 'svelte',
  vue: 'vue',
};


/**
 * "Dominant language" is whatever the indexer already knows: an explicit
 * `metadata.language`, else a `language` on the file, else the extension. The
 * community aggregate is the case that matters - a community node has no file
 * of its own, so the backend is expected to put its dominant language there.
 */
export function languageOf(node: GraphNode): string {
  const meta = (node.metadata ?? {}) as Record<string, unknown>;
  const direct = meta.language ?? meta.lang ?? meta.dominant_language;
  if (typeof direct === 'string' && direct.trim()) return slug(direct);
  const file = node.file ?? (typeof meta.path === 'string' ? (meta.path as string) : '');
  const ext = file.includes('.') ? file.split('.').pop() ?? '' : '';
  return EXT_LANGUAGES[ext.toLowerCase()] ?? 'other';
}

/** Community size / file length. Present on aggregates, absent on symbols. */
export function memberCountOf(node: GraphNode): number {
  const meta = (node.metadata ?? {}) as Record<string, unknown>;
  const raw = meta.member_count ?? meta.members ?? meta.size ?? meta.file_count ?? meta.symbol_count;
  return typeof raw === 'number' && Number.isFinite(raw) ? raw : 0;
}

export function isInCycle(node: GraphNode): boolean {
  const meta = (node.metadata ?? {}) as Record<string, unknown>;
  return meta.in_cycle === true || (typeof meta.in_cycle_count === 'number' && meta.in_cycle_count > 0);
}

/** Smallest and largest diameter the stylesheet will ever map to, in px. */
export const NODE_MIN_PX = 14;
export const NODE_MAX_PX = 40;

/** Longest label drawn on the canvas before it is cut. */
export const LABEL_MAX_CHARS = 26;

/**
 * The label as it is *drawn*, which is not the label as it is stored.
 *
 * Two rules, both about overlap: a path becomes its last two segments (a
 * reader recognises `memory/graph` and not `frontend/src/features/memory/graph`),
 * and the result is capped at `LABEL_MAX_CHARS` with an ellipsis so a long
 * symbol name can never grow a text box wider than the node under it. The full
 * label is untouched and still reaches the inspector and the node list.
 */
export function shortLabelOf(node: GraphNode, maxChars = LABEL_MAX_CHARS): string {
  const raw = String(node.label ?? node.id ?? '').trim();
  if (!raw) return node.id;
  const slashed = raw.includes('/') || raw.includes('\\');
  const parts = raw.split(/[\\/]+/).filter(Boolean);
  const shortened = slashed && parts.length > 2 ? parts.slice(-2).join('/') : raw;
  return shortened.length > maxChars ? `${shortened.slice(0, Math.max(1, maxChars - 1))}…` : shortened;
}

/**
 * How many nodes keep a permanent label.
 *
 * The main defect in the old canvas was not node size, it was that *every*
 * node drew its name at every zoom: 150 labels in a 300px panel is a wall of
 * overlapping text. Names are now earned - the focused and hovered nodes
 * always have one (see `CLS_FOCUS` / `CLS_HOVER`), and everything else has to
 * be a hub. The budget scales with the size of the set and is capped hard,
 * because a label costs a text box, a hit test and a z-order.
 */
export const hubLabelLimit = (nodeCount: number): number =>
  Math.min(12, Math.max(4, Math.round(nodeCount * 0.08)));

/** The `limit` highest-degree node ids, ties broken by id so it is stable. */
export function hubLabelIds(nodes: GraphNode[], degree: Map<string, number>, limit?: number): string[] {
  const budget = limit ?? hubLabelLimit(nodes.length);
  if (nodes.length <= budget) return nodes.map((n) => n.id);
  // A node with one relationship is not a hub - naming it would spend the whole
  // budget on a ring. Candidates have to be worth a name, and if nothing in the
  // drawing is (a long cycle, a flat fan-out) the best of a bad lot is still
  // better than silence.
  //
  // Bounded selection, not two full sorts: this runs twice per paint (elements
  // and view classes) over every loaded node, and only `budget` (<= 12) is kept.
  const connected = nodes.filter((n) => (degree.get(n.id) ?? 0) >= 2);
  return topKByDegree(connected.length ? connected : nodes, degree, budget).map((n) => n.id);
}

/**
 * Radius is computed once, at insert time, and handed to the stylesheet as a
 * mapped data property. Degree dominates for hubs; member count dominates for
 * communities, which is what makes the root view legible before a single
 * expansion has run.
 *
 * The floor is the minimum a node may be and still be clickable and visible
 * when 150 of them are fitted into a side panel; the old floor of 10 made the
 * leaf nodes a grey dust the pointer could not land on.
 */
export function sizeOf(node: GraphNode, degree: number): number {
  const members = memberCountOf(node);
  const weight = Math.max(members, degree);
  return Math.round(NODE_MIN_PX + Math.min(NODE_MAX_PX - NODE_MIN_PX, Math.sqrt(weight) * 2.4));
}

// -- element construction -----------------------------------------------------

/**
 * Cytoscape's `ElementDefinition`, narrowed to what this view actually emits.
 * `classes` is the only per-element styling surface by design.
 */
export interface GraphElement {
  group: 'nodes' | 'edges';
  data: Record<string, string | number | boolean | null>;
  classes: string[];
}

export interface BuildOptions {
  /** nodeId -> degree, from the whole loaded edge set. */
  degree?: Map<string, number>;
  /** nodeId -> the edges its expansion brought in, so leaves are marked. */
  expandable?: Set<string>;
  /** nodeIds the last search matched. */
  matches?: string[];
  expanded?: Set<string>;
  /**
   * How many nodes may carry a permanent label. Omitted means "let
   * `hubLabelLimit` decide from the size of this batch" - the batch is what is
   * being drawn, and a five-node drill-down should still name all five.
   */
  hubLimit?: number;
}

/** Element keys the graph currently holds, for diffing. */
export function toElements(graph: GraphJson, opts: BuildOptions = {}): GraphElement[] {
  const degree = opts.degree ?? degreesOf(graph.edges);
  const matches = new Set(opts.matches ?? []);
  const expanded = opts.expanded ?? new Set<string>();
  const expandable = opts.expandable ?? new Set<string>();
  const hubs = new Set(hubLabelIds(graph.nodes, degree, opts.hubLimit));

  const out: GraphElement[] = [];
  for (const n of graph.nodes) {
    const deg = degree.get(n.id) ?? 0;
    const clustered = n.node_type === 'cluster';
    // Resolved once and reused for the class and the mapped data: the language
    // is derived from metadata and the file extension, and reading it twice per
    // node is the sort of cost that only shows up at 30k nodes.
    const language = languageOf(n);
    const classes = [kindClass(n.node_type), langClass(language)];
    // A module super-node paints itself rather than wearing its dominant
    // language's colour, so the language legend stays true about real files.
    if (clustered) classes.push(CLS_CLUSTER);
    if (hubs.has(n.id)) classes.push(CLS_LABEL);
    if (isInCycle(n)) classes.push(CLS_CYCLE);
    if (matches.has(n.id)) classes.push(CLS_MATCH);
    if (expanded.has(n.id)) classes.push(CLS_EXPANDED);
    // A node whose expansion returned nothing new is a leaf: marking it stops
    // the user from drilling into a dead end for the third time.
    if (!expandable.has(n.id) && deg === 0) classes.push(CLS_LEAF);
    out.push({
      group: 'nodes',
      data: {
        id: n.id,
        label: n.label,
        // What the canvas draws. `label` above is the truth, and it is what the
        // inspector and the node list read.
        shortLabel: shortLabelOf(n),
        kind: n.node_type,
        idKind: idKind(n.id),
        file: n.file ?? '',
        line: n.line ?? null,
        language,
        members: memberCountOf(n),
        degree: deg,
        size: sizeOf(n, deg),
        inCycle: isInCycle(n),
      },
      classes,
    });
  }
  for (const e of graph.edges) {
    const classes = [edgeKindClass(e.kind)];
    if (e.in_cycle) classes.push(CLS_CYCLE_EDGE);
    out.push({
      group: 'edges',
      data: {
        id: edgeRef(edgeKey(e)),
        source: e.source,
        target: e.target,
        kind: e.kind,
        inCycle: e.in_cycle === true,
        // Only a client-side collapsed edge carries this; a backend edge is 1.
        weight: edgeWeight(e),
      },
      classes,
    });
  }
  return out;
}

/**
 * `GraphEdge` has no `weight`: a real relationship counts 1, and only a
 * collapsed one carries how many relationships it stands for. Canonical here
 * (not in `graphCluster`) because the element builder and the projection both
 * need it, and `graphCluster` already depends on this module - the reverse
 * would be a cycle.
 */
export function edgeWeight(edge: GraphEdge): number {
  const raw = (edge as { weight?: unknown }).weight;
  return typeof raw === 'number' && Number.isFinite(raw) && raw > 0 ? raw : 1;
}

export function degreesOf(edges: GraphEdge[]): Map<string, number> {
  const out = new Map<string, number>();
  for (const e of edges) {
    out.set(e.source, (out.get(e.source) ?? 0) + 1);
    out.set(e.target, (out.get(e.target) ?? 0) + 1);
  }
  return out;
}

/**
 * The `k` best items by a strict `better` predicate, best first.
 *
 * This is the bounded form of `[...items].sort(cmp).slice(0, k)`: callers rank
 * sets that can hold tens of thousands of entries to keep a couple of hundred,
 * so paying `O(n log n)` and a full copy on every paint was waste. Insertion
 * into a fixed-size array is `O(n)` comparisons in the common case (a candidate
 * is rejected by the current worst before any move) and allocates at most `k`.
 *
 * Ties are stable: `better` must be strict, and an item that is not strictly
 * better than the current worst is dropped, so earlier items keep their place.
 */
export function topKBy<T>(items: readonly T[], better: (a: T, b: T) => boolean, k: number): T[] {
  if (k <= 0 || items.length === 0) return [];
  const out: T[] = [];
  for (const item of items) {
    if (out.length === k && !better(item, out[k - 1])) continue;
    let lo = 0;
    let hi = out.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (better(item, out[mid])) hi = mid;
      else lo = mid + 1;
    }
    out.splice(lo, 0, item);
    if (out.length > k) out.pop();
  }
  return out;
}

/**
 * The `k` highest-degree nodes, best first, ties broken by id.
 *
 * Used by the lazy draw cap and the node list: the graph can hold tens of
 * thousands of nodes while only a couple of hundred are ever drawn.
 */
export function topKByDegree(nodes: readonly GraphNode[], degree: Map<string, number>, k: number): GraphNode[] {
  const rank = (n: GraphNode) => degree.get(n.id) ?? 0;
  return topKBy(
    nodes,
    (a, b) => {
      const da = rank(a);
      const db = rank(b);
      return da !== db ? da > db : a.id.localeCompare(b.id) < 0;
    },
    k,
  );
}

/** Keys present in `next` but not in `before` - what a drill-down adds. */
export function addedKeys(
  before: { nodes: GraphNode[]; edges: GraphEdge[] },
  next: { nodes: GraphNode[]; edges: GraphEdge[] },
): { nodes: string[]; edges: string[] } {
  const hadNodes = new Set(before.nodes.map((n) => n.id));
  const hadEdges = new Set(before.edges.map(edgeKey));
  return {
    nodes: next.nodes.filter((n) => !hadNodes.has(n.id)).map((n) => n.id),
    edges: next.edges.filter((e) => !hadEdges.has(edgeKey(e))).map(edgeKey),
  };
}

// -- palette ------------------------------------------------------------------
// Every entry is a token expression. `resolvePalette` turns them into concrete
// colours through the live cascade; the stylesheet then only ever sees literals
// because canvas cannot do better.

export const GRAPH_COLOR_EXPRESSIONS = {
  background: 'var(--bg-deep)',
  surface: 'var(--bg-surface)',
  nodeFill: 'color-mix(in srgb, var(--bg-panel) 70%, var(--bg-deep))',
  nodeBorder: 'var(--text-faint)',
  label: 'var(--text-muted)',
  labelStrong: 'var(--text-main)',
  labelBackground: 'var(--bg-surface)',
  edge: 'color-mix(in srgb, var(--text-main) 22%, transparent)',
  edgeArrow: 'var(--text-dim)',
  cycle: 'var(--error)',
  selection: 'var(--accent)',
  focus: 'var(--warning)',
  dim: 'color-mix(in srgb, var(--bg-deep) 72%, transparent)',
  cluster: 'color-mix(in oklch, var(--accent) 40%, var(--bg-panel))',
} as const;

/**
 * Canvas sets `ctx.font` from these verbatim, so `var(--font-sans)` would be
 * dropped the same way a colour would be. They go through the same probe.
 */
export const GRAPH_FONT_EXPRESSIONS = {
  sans: 'var(--font-sans)',
  mono: 'var(--font-mono)',
} as const;

/** The categorical palette, mixed off `--accent` in oklch like the rest of the app. */
export const KIND_COLOR_EXPRESSIONS: Record<string, string> = {
  community: 'var(--accent)',
  dir: 'color-mix(in oklch, var(--accent) 55%, var(--info))',
  file: 'color-mix(in oklch, var(--accent) 55%, var(--info))',
  symbol: 'color-mix(in oklch, var(--accent) 25%, var(--success))',
  knowledge: 'color-mix(in oklch, var(--accent) 45%, var(--warning))',
  plan: 'var(--accent)',
  constraint: 'color-mix(in oklch, var(--info) 60%, var(--accent))',
  decision: 'color-mix(in oklch, var(--accent) 30%, var(--error))',
  pattern: 'color-mix(in oklch, var(--accent) 60%, var(--warning))',
  other: 'var(--text-muted)',
};

export const LANGUAGE_COLOR_EXPRESSIONS: Record<string, string> = {
  rust: 'color-mix(in oklch, var(--accent) 30%, var(--error))',
  typescript: 'color-mix(in oklch, var(--accent) 40%, var(--info))',
  javascript: 'var(--warning)',
  python: 'color-mix(in oklch, var(--accent) 25%, var(--success))',
  go: 'color-mix(in oklch, var(--info) 65%, var(--accent))',
  c: 'var(--info)',
  cpp: 'color-mix(in oklch, var(--info) 55%, var(--error))',
  java: 'color-mix(in oklch, var(--error) 45%, var(--accent))',
  ruby: 'var(--error)',
  php: 'color-mix(in oklch, var(--info) 40%, var(--accent-2))',
  shell: 'var(--success)',
  sql: 'color-mix(in oklch, var(--warning) 50%, var(--accent))',
  json: 'var(--text-muted)',
  yaml: 'var(--text-muted)',
  toml: 'var(--text-muted)',
  markdown: 'var(--text-muted)',
  css: 'color-mix(in oklch, var(--accent-2) 60%, var(--info))',
  html: 'color-mix(in oklch, var(--warning) 60%, var(--error))',
  svelte: 'var(--error)',
  vue: 'var(--success)',
  other: 'var(--text-faint)',
};

export const EDGE_COLOR_EXPRESSIONS: Record<string, string> = {
  imports: 'color-mix(in oklch, var(--accent) 55%, var(--info))',
  uses: 'color-mix(in oklch, var(--accent) 25%, var(--success))',
  contains: 'var(--text-faint)',
  references: 'color-mix(in oklch, var(--accent) 45%, var(--warning))',
  targets: 'var(--accent)',
  imported_by: 'var(--text-muted)',
  depends_on: 'color-mix(in oklch, var(--info) 60%, var(--accent))',
  other: 'var(--text-muted)',
};

export interface GraphPalette {
  background: string;
  surface: string;
  nodeFill: string;
  nodeBorder: string;
  label: string;
  labelStrong: string;
  labelBackground: string;
  edge: string;
  edgeArrow: string;
  cycle: string;
  selection: string;
  focus: string;
  dim: string;
  cluster: string;
  fontSans: string;
  fontMono: string;
  kinds: Record<string, string>;
  langs: Record<string, string>;
  edgeKinds: Record<string, string>;
}

/**
 * How many nodes still count as "the whole drawing" for framing purposes.
 *
 * `cy.fit` divides the viewport by the drawing's bounding box, so a box that is
 * one node wide asks for a zoom of `viewport / nodeWidth` - a 40px node in a
 * 700px canvas is a zoom of 17, which `maxZoom` clamps to 3 and the node is
 * then a 120px circle marooned in the middle of 700px of empty background. A
 * drawing this small is not being *fitted*, it is being *shown*: the framing
 * pass below gives it a floor instead.
 */
export const SOLO_DRAWING_NODES = 2;

let probe: HTMLElement | null = null;

/**
 * Resolve a token expression against the live cascade. `transparent` is the
 * only literal and is the documented "token missing" value.
 */
export function resolveCssColor(expression: string): string {
  return resolveCssProperty('color', expression) || 'transparent';
}

/**
 * The canvas metrics that cannot be expressed in a cytoscape stylesheet: the
 * framing clearance and the smallest a lone node may be drawn. Same token
 * discipline as the palette - the expression lives in tokens.css and is
 * resolved through the live cascade here, so the numbers cytoscape is handed
 * are the declared ones and a user-changed root font size moves them.
 */
export const GRAPH_METRIC_EXPRESSIONS = {
  fitPad: 'var(--graph-fit-pad)',
  soloMinPx: 'var(--graph-solo-min-px)',
  soloShare: 'var(--graph-solo-share)',
} as const;

/**
 * A declared fallback for each metric, and the reason it is not `0`. jsdom
 * resolves no custom property at all, so without these the framing pass would
 * frame against a zero-width drawing in every test - which is exactly the
 * "speck in an empty canvas" bug, reproduced rather than caught.
 */
export const GRAPH_METRIC_FALLBACK_PX = {
  fitPad: 28,
  soloMinPx: 48,
} as const;

/**
 * The fraction of the canvas a lone drawing is allowed to occupy, as a plain
 * ratio rather than a length: the floor is a share of whatever box the panel was
 * given, so promoting the panel from a 420px rail to the whole stage scales the
 * framing with it instead of leaving a 48px node in a 900px panel.
 */
export const GRAPH_METRIC_FALLBACK_SOLO_SHARE = 0.25;

/**
 * A length token in px, or the documented fallback.
 *
 * `padding-left` and not `width`: the probe is an inline `<span>`, and `width`
 * does not apply to one, so it would compute to `auto` in every browser. A
 * padding edge is a length on any display and resolves the same `var()` the
 * real cascade would.
 */
export function resolveCssLength(expression: string, fallback: number): number {
  const px = Number.parseFloat(resolveCssProperty('padding-left', expression));
  return Number.isFinite(px) && px > 0 ? px : fallback;
}

export function resolveCssProperty(
  property: 'color' | 'font-family' | 'padding-left',
  expression: string,
): string {
  if (typeof document === 'undefined' || !expression) return '';
  if (!probe) {
    probe = document.createElement('span');
    probe.setAttribute('aria-hidden', 'true');
    probe.style.cssText = 'position:absolute;width:0;height:0;overflow:hidden;pointer-events:none';
    document.body.appendChild(probe);
  }
  probe.style.setProperty(property, '');
  probe.style.setProperty(property, expression);
  const resolved = getComputedStyle(probe).getPropertyValue(property);
  probe.style.setProperty(property, '');
  // jsdom does not resolve `var()`; the unresolved echo means "not resolvable
  // here", which the caller turns into a documented fallback.
  return resolved && resolved !== expression ? resolved.trim() : '';
}

function resolveMap(source: Record<string, string>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(source)) out[k] = resolveCssColor(v);
  return out;
}

/** The framing metrics, resolved from tokens.css through the probe. */
export function resolveGraphMetrics(): { fitPad: number; soloMinPx: number; soloShare: number } {
  return {
    fitPad: resolveCssLength(GRAPH_METRIC_EXPRESSIONS.fitPad, GRAPH_METRIC_FALLBACK_PX.fitPad),
    soloMinPx: resolveCssLength(GRAPH_METRIC_EXPRESSIONS.soloMinPx, GRAPH_METRIC_FALLBACK_PX.soloMinPx),
    soloShare: resolveCssRatio(GRAPH_METRIC_EXPRESSIONS.soloShare, GRAPH_METRIC_FALLBACK_SOLO_SHARE),
  };
}

/**
 * A unitless ratio token. `padding-left` again: it is the one property the probe
 * can read that accepts a bare number, so the same declaration resolves whether
 * the token is `0.25` or `25%`.
 */
export function resolveCssRatio(expression: string, fallback: number): number {
  const raw = resolveCssProperty('padding-left', expression);
  const ratio = raw.endsWith('%') ? Number.parseFloat(raw) / 100 : Number.parseFloat(raw);
  return Number.isFinite(ratio) && ratio > 0 && ratio <= 1 ? ratio : fallback;
}

/**
 * The viewport a finished drawing should be framed at.
 *
 * The ordinary answer is cytoscape's own `fit`: divide the canvas by the
 * drawing's bounding box, and every node gets as much of the panel as it can
 * use. That is right for a graph and wrong for the two degenerate shapes,
 * which are the ones a reader meets first:
 *
 *  - **A lone node.** Its box is ~40px, so fit asks for a zoom of 17 and gets
 *    `maxZoom`. The node ends up a small circle adrift in the middle of an
 *    empty canvas with its label printed across it - the picture this function
 *    exists to replace. Below `SOLO_DRAWING_NODES` the drawing is framed to a
 *    floor instead: big enough to read, centred, and never so big that it
 *    overflows the panel it was given.
 *  - **Nothing at all.** fit against an empty box divides by zero. Nothing is
 *    returned and the caller leaves the viewport alone.
 *
 * `padding` is the clearance the caller asked `fit` for; it is folded into the
 * box so the two paths frame identically at the edges.
 */
export interface FrameRequest {
  /** Drawn node count. */
  nodeCount: number;
  /** The drawing's bounding box in model units. `x`/`y` are optional because a
   *  caller that only knows the extent can frame on the centre without them. */
  bbox: { x?: number; y?: number; w: number; h: number };
  /** The canvas box in rendered px. */
  viewport: { w: number; h: number };
  padding: number;
  /** Smallest apparent diameter a lone node may be drawn at, in px. */
  soloMinPx: number;
  /** Share of the canvas a lone drawing is allowed to occupy (0-1). */
  soloShare: number;
  minZoom: number;
  maxZoom: number;
}

export interface FrameResult {
  zoom: number;
  /** The model point to put at the centre of the canvas. */
  centre: { x: number; y: number };
}

/**
 * Pure on purpose: the framing decision is the whole of the bug this replaces,
 * and it has to be assertable without a canvas. The host calls it and hands the
 * answer to `cy.viewport`.
 */
export function frameDrawing(req: FrameRequest): FrameResult | null {
  const { nodeCount, bbox, viewport, padding, soloMinPx, soloShare, minZoom, maxZoom } = req;
  if (nodeCount <= 0) return null;
  const canvasW = viewport.w - padding * 2;
  const canvasH = viewport.h - padding * 2;
  if (canvasW <= 0 || canvasH <= 0) return null;
  const centre = { x: bbox.x !== undefined ? bbox.x + bbox.w / 2 : 0, y: bbox.y !== undefined ? bbox.y + bbox.h / 2 : 0 };

  if (nodeCount <= SOLO_DRAWING_NODES) {
    // A lone node has no shape to preserve, so the only question is how big it
    // is, and there are two answers worth having:
    //
    //  - an absolute floor (`soloMinPx`), because a 14px node is a speck at any
    //    size of panel;
    //  - a share of the canvas (`soloShare`), because promoting the panel from a
    //    420px rail to the whole stage should make the node bigger rather than
    //    leaving it the same 14px circle in a much larger box.
    //
    // The canvas is the ceiling on both, so widening the panel can never inflate
    // the node past the panel it is in. `max(1, ...)` keeps a node that is already
    // bigger than both floors at its natural size rather than shrinking it.
    const widest = Math.max(bbox.w, 1);
    const wanted = Math.max(soloMinPx, Math.min(canvasW, canvasH) * soloShare) / widest;
    const allowed = Math.min(canvasW / widest, canvasH / widest);
    const zoom = clamp(Math.min(Math.max(1, wanted), allowed), minZoom, maxZoom);
    return { zoom, centre };
  }

  const fit = Math.min(canvasW / Math.max(bbox.w, 1), canvasH / Math.max(bbox.h, 1));
  return { zoom: clamp(fit, minZoom, maxZoom), centre };
}

function clamp(value: number, lo: number, hi: number): number {
  return Math.min(Math.max(value, lo), hi);
}

export function resolvePalette(): GraphPalette {
  return {
    background: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.background),
    surface: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.surface),
    nodeFill: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.nodeFill),
    nodeBorder: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.nodeBorder),
    label: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.label),
    labelStrong: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.labelStrong),
    labelBackground: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.labelBackground),
    edge: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.edge),
    edgeArrow: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.edgeArrow),
    cycle: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.cycle),
    selection: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.selection),
    focus: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.focus),
    dim: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.dim),
    cluster: resolveCssColor(GRAPH_COLOR_EXPRESSIONS.cluster),
    fontSans: resolveCssProperty('font-family', GRAPH_FONT_EXPRESSIONS.sans) || 'sans-serif',
    fontMono: resolveCssProperty('font-family', GRAPH_FONT_EXPRESSIONS.mono) || 'monospace',
    kinds: resolveMap(KIND_COLOR_EXPRESSIONS),
    langs: resolveMap(LANGUAGE_COLOR_EXPRESSIONS),
    edgeKinds: resolveMap(EDGE_COLOR_EXPRESSIONS),
  };
}

// -- stylesheet ---------------------------------------------------------------

type StyleProps = Record<string, string | number>;

export interface GraphStyleRule {
  selector: string;
  style: StyleProps;
}

/**
 * Class-keyed rules only. There is deliberately no `[id = "..."]` selector: a
 * per-id rule would make the cascade depend on the data, and `cy.style()` is
 * re-run on every theme change.
 *
 * The load-bearing decision in this function is that the base `node` rule sets
 * `'text-opacity': 0`. A label is then something a node has to *earn* —
 * `haru-label` for a hub, `haru-focus`/`haru-hover` for what the user is
 * pointing at — instead of 150 overlapping text boxes that were drawn for
 * every node at every zoom. The second load-bearing one is that the label
 * carries `'text-wrap': 'ellipsis'` against a `text-max-width` mapped from the
 * node's own size, so a name can never be drawn wider than the thing it names.
 */
export function buildStylesheet(p: GraphPalette, display: GraphDisplayOptions = {}): GraphStyleRule[] {
  const nodeMin = NODE_MIN_PX;
  const nodeMax = NODE_MAX_PX;
  const showArrows = display.showArrows ?? true;
  const baseEdgeOpacity = Math.max(0.08, Math.min(1, display.edgeOpacity ?? 0.36));
  const denseEdgeOpacity = Math.max(0.04, Math.min(0.6, baseEdgeOpacity * 0.32));
  const textFadeZoom = Math.max(0, Math.min(24, display.textFadeZoom ?? 8));
  const rules: GraphStyleRule[] = [
    {
      // The dot grid is a CSS layer under the canvas. Cytoscape's default core
      // background is opaque, which would paint over it; transparency is what
      // lets the grid track pan and zoom behind the drawing.
      selector: 'core',
      style: { 'background-color': 'transparent' },
    },
    {
      selector: 'node',
      style: {
        // One mapped property instead of a per-node `style()`: cytoscape
        // resolves the whole graph from this one declaration. The mapping is
        // identity inside the bounds cytoscape already clamps to, so the floor
        // and the ceiling are declared once and read as numbers.
        width: `mapData(size, ${nodeMin}, ${nodeMax}, ${nodeMin}, ${nodeMax})`,
        height: `mapData(size, ${nodeMin}, ${nodeMax}, ${nodeMin}, ${nodeMax})`,
        'background-color': p.nodeFill,
        'background-opacity': 0.94,
        'border-width': 1,
        'border-color': p.nodeBorder,
        'border-opacity': 0.72,
        // The drawn label is the shortened one; `data(label)` keeps the truth.
        label: 'data(shortLabel)',
        color: p.labelStrong,
        'font-size': 10,
        'font-family': p.fontSans,
        'text-valign': 'bottom',
        'text-margin-y': 5,
        'text-background-color': p.surface,
        'text-background-opacity': 0,
        'text-background-padding': 3,
        'text-background-shape': 'roundrectangle',
        'text-outline-color': p.background,
        'text-outline-width': 2.2,
        'text-outline-opacity': 0.88,
        'text-wrap': 'ellipsis',
        'text-max-width': `mapData(size, ${nodeMin}, ${nodeMax}, 84, 200)`,
        'min-zoomed-font-size': 0,
        // Silent by default. See the note above.
        'text-opacity': 0,
        'overlay-opacity': 0,
      },
    },
    {
      selector: 'edge',
      style: {
        // `weight` is 1 for a real relationship and the number of collapsed
        // relationships for a module-to-module one, so a collapsed edge reads
        // as the bundle it is instead of looking identical to a single import.
        width: 'mapData(weight, 1, 12, 0.75, 2.4)',
        'line-color': p.edge,
        'line-opacity': baseEdgeOpacity,
        'target-arrow-color': p.edgeArrow,
        'target-arrow-shape': showArrows ? 'triangle' : 'none',
        'arrow-scale': 0.45,
        // Labels on every edge are the single most expensive thing you can ask
        // canvas to draw, so the kind only appears when one end is focused.
        'text-opacity': 0,
        'font-size': 8,
        'font-family': p.fontMono,
        color: p.label,
        'curve-style': 'bezier',
      },
    },
    { selector: 'edge:selected, node:selected', style: { 'overlay-opacity': 0 } },
    {
      /**
       * Past this many edges the picture stops being information and becomes a
       * grey scribble, so the canvas spends fewer pixels per relationship and
       * drops the arrows that 1,100 of them would otherwise draw. Selection and
       * hover bring a single relationship back (see the rules at the end).
       */
      selector: `edge.${CLS_DENSE}`,
      style: {
        width: 'mapData(weight, 1, 12, 0.35, 1.3)',
        'line-opacity': denseEdgeOpacity,
        'target-arrow-shape': 'none',
        'curve-style': 'straight',
      },
    },
    {
      // A hub keeps a name. Zoomed far out even that is noise, so it is gated
      // on the font being readable rather than on the node being big.
      selector: `node.${CLS_LABEL}`,
      style: { 'text-opacity': 1, 'min-zoomed-font-size': textFadeZoom, 'z-index': 10 },
    },
    {
      // A module super-node wears its own colour rather than a language's, and
      // it keeps its name at a lower zoom than a file does: a dozen module
      // names *is* the navigation of the grouped view, and losing them to the
      // zoom gate would leave a dozen anonymous bubbles in a 300px panel.
      selector: `node.${CLS_CLUSTER}`,
      style: {
        'background-color': p.cluster,
        'border-color': p.cluster,
        'border-width': 2,
        'min-zoomed-font-size': 5,
      },
    },
  ];

  for (const [kind, color] of Object.entries(p.kinds)) {
    rules.push({ selector: `.${KIND_CLASS_PREFIX}${kind}`, style: { 'border-color': color } });
  }
  for (const [lang, color] of Object.entries(p.langs)) {
    rules.push({ selector: `.${LANG_CLASS_PREFIX}${lang}`, style: { 'background-color': color } });
  }
  for (const [kind, color] of Object.entries(p.edgeKinds)) {
    rules.push({ selector: `.${EDGE_KIND_CLASS_PREFIX}${kind}`, style: { 'line-color': color } });
  }

  rules.push(
    {
      // A cycle is the one structural defect worth shouting about.
      selector: `.${CLS_CYCLE}`,
      style: { 'border-width': 3, 'border-color': p.cycle, 'border-style': 'double' },
    },
    {
      selector: `.${CLS_CYCLE_EDGE}`,
      style: { 'line-color': p.cycle, 'line-style': 'dashed', width: 1.6 },
    },
    {
      selector: `.${CLS_MATCH}`,
      style: { 'border-width': 3, 'overlay-color': p.selection, 'overlay-opacity': 0.18 },
    },
    {
      selector: `.${CLS_EXPANDED}`,
      style: { 'underlay-color': p.selection, 'underlay-opacity': 0.12, 'underlay-padding': 6 },
    },
    {
      // An open note is a decision someone is waiting on, so it earns a ring
      // that survives zoom and selection without competing with the focus ring.
      selector: `node.${CLS_NOTED}`,
      style: {
        'underlay-color': p.focus,
        'underlay-opacity': 0.34,
        'underlay-padding': 4,
        'border-style': 'dashed',
      },
    },
    {
      selector: `.${CLS_LEAF}`,
      style: { 'border-style': 'dotted' },
    },
    {
      selector: `.${CLS_PENDING}`,
      style: {
        'underlay-color': p.focus,
        'underlay-opacity': 0.22,
        'underlay-padding': 8,
        'border-style': 'dashed',
      },
    },
    {
      selector: `.${CLS_DIM}`,
      style: { opacity: 0.14, 'text-opacity': 0 },
    },
    {
      selector: `node.${CLS_HOVER_DIM}`,
      style: { opacity: 0.16, 'text-opacity': 0 },
    },
    {
      selector: `edge.${CLS_HOVER_DIM}`,
      style: { 'line-opacity': 0.06, opacity: 0.14 },
    },
    {
      selector: `node.${CLS_NEIGHBOR}`,
      style: {
        opacity: 1,
        'text-opacity': 1,
        'min-zoomed-font-size': 0,
        'border-color': p.selection,
        'border-width': 1.5,
        'z-index': 25,
      },
    },
    {
      selector: `edge.${CLS_NEIGHBOR}`,
      style: {
        'line-opacity': 0.9,
        'line-color': p.selection,
        'target-arrow-color': p.selection,
        'target-arrow-shape': showArrows ? 'triangle' : 'none',
        width: 1.5,
        'curve-style': 'bezier',
        'z-index': 25,
      },
    },
    {
      selector: 'node:selected',
      style: { 'border-color': p.selection, 'border-width': 2.5 },
    },
    {
      selector: `.${CLS_FOCUS}`,
      style: { 'overlay-color': p.selection, 'overlay-opacity': 0.18, 'overlay-padding': 4, color: p.labelStrong },
    },
    {
      selector: `node.${CLS_FOCUS}`,
      style: { 'font-size': 12, 'font-weight': 600 },
    },
    {
      // The last word on labels: focus and hover always have one, at any zoom,
      // over any density filter, above everything else on the canvas. These
      // rules come after `haru-dim` and `haru-dense` on purpose - equal
      // specificity, so the later rule wins.
      selector: `node.${CLS_FOCUS}, node.${CLS_HOVER}`,
      style: {
        opacity: 1,
        'text-opacity': 1,
        'min-zoomed-font-size': 0,
        'text-background-color': p.surface,
        'text-background-opacity': 0.92,
        'text-outline-opacity': 0,
        'z-index': 35,
      },
    },
    {
      selector: `node.${CLS_FOCUS}, edge.${CLS_FOCUS}`,
      style: { 'z-index': 30, 'text-opacity': 1 },
    },
    {
      // Hovering a relationship brings it back out of the dense treatment, so
      // the dense rules cost nothing when someone is actually reading.
      selector: `edge.${CLS_FOCUS}, edge:selected`,
      style: { 'line-opacity': 1, 'target-arrow-shape': 'triangle', 'curve-style': 'bezier', 'z-index': 30 },
    },
    {
      selector: `node.${CLS_HOVER}`,
      style: {
        'underlay-color': p.selection,
        'underlay-opacity': 0.22,
        'underlay-padding': 5,
        'border-color': p.selection,
        'border-width': 2,
      },
    },
  );

  return rules;
}

// -- legend -------------------------------------------------------------------

export interface LegendEntry {
  id: string;
  label: string;
  color: string;
  shape: 'node' | 'edge';
}

const LANGUAGE_LABELS: Record<string, string> = {
  rust: 'Rust',
  typescript: 'TypeScript',
  javascript: 'JavaScript',
  python: 'Python',
  go: 'Go',
  c: 'C',
  cpp: 'C++',
  java: 'Java',
  ruby: 'Ruby',
  php: 'PHP',
  shell: 'Shell',
  sql: 'SQL',
  json: 'JSON',
  yaml: 'YAML',
  toml: 'TOML',
  markdown: 'Markdown',
  css: 'CSS',
  html: 'HTML',
  svelte: 'Svelte',
  vue: 'Vue',
  other: 'other',
};

/**
 * The legend is derived from the nodes actually on screen, so a project that is
 * 90% Rust does not get a 20-swatch legend it never uses.
 */
export function buildLegend(nodes: GraphNode[], palette: GraphPalette, limit = 8): LegendEntry[] {
  const counts = new Map<string, { count: number; nodes: GraphNode[] }>();
  for (const n of nodes) {
    const key = languageOf(n);
    const hit = counts.get(key) ?? { count: 0, nodes: [] };
    hit.count += 1;
    hit.nodes.push(n);
    counts.set(key, hit);
  }
  const ranked = [...counts.entries()]
    .filter(([lang]) => lang !== 'other' && counts.get(lang)!.nodes.length > 0)
    .sort((a, b) => b[1].count - a[1].count)
    .slice(0, limit);

  const entries: LegendEntry[] = ranked.map(([lang, { count }]) => ({
    id: lang,
    label: `${LANGUAGE_LABELS[lang] ?? lang} (${count})`,
    color: palette.langs[lang] ?? palette.langs.other,
    shape: 'node' as const,
  }));

  if (nodes.some((n) => isInCycle(n))) {
    entries.push({ id: 'cycle', label: 'in a cycle', color: palette.cycle, shape: 'node' });
  }
  if (nodes.some((n) => n.node_type === 'community' || idKind(n.id) === 'community')) {
    entries.push({ id: 'community', label: 'community', color: palette.kinds.community, shape: 'node' });
  }
  return entries;
}
