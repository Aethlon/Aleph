import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  WarningCircleIcon as Alert02Icon,
  WarningCircleIcon as AlertCircleIcon,
  ArrowLeftIcon as ArrowLeft01Icon,
  XIcon as Cancel01Icon,
  CheckCircleIcon as CheckmarkCircle02Icon,
  CodeIcon,
  CursorClickIcon as CursorPointer01Icon,
  TrashIcon as Delete02Icon,
  CornersOutIcon as FullScreenIcon,
  TreeStructureIcon as HierarchyIcon,
  ArrowsOutIcon as Maximize01Icon,
  ListIcon as Menu01Icon,
  ChatCircleDotsIcon as MessageAdd01Icon,
  ArrowsInSimpleIcon as MinimizeScreenIcon,
  MinusIcon as MinusSignIcon,
  PlusIcon as Add01Icon,
  PlusCircleIcon as NodeAddIcon,
  MinusCircleIcon as NodeRemoveIcon,
  ArrowClockwiseIcon as RefreshIcon,
  MagnifyingGlassIcon as Search01Icon,
  MagnifyingGlassPlusIcon as SearchFocusIcon,
  PaperPlaneTiltIcon as SentIcon,
  SlidersHorizontalIcon,
  LinkBreakIcon as Unlink01Icon,
  EyeIcon as ViewIcon,
} from '@phosphor-icons/react';

import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { Loader } from '../../packages/motion';
import { memoryApi } from '../../lib/api/memory';
import type { GraphEdge, GraphNode } from '../../lib/api/memory';
import {
  GRAPH_NOTE_KINDS,
  type GraphNote,
  type GraphNoteDraft,
  type GraphNoteKind,
  type GraphNoteStatus,
} from '../../lib/api/graphNotes';
import './memory.css';
import './graphNotes.css';

import {
  GraphController,
  deriveEmptyState,
  type GraphEmptyState,
  type GraphFetch,
  type GraphHost,
  type GraphIsolate,
} from './graph/graphController';
import { CLUSTER_MODE_LABELS, isClusterId, projectGraph, type ClusterMode } from './graph/graphCluster';
import { buildLegend, degreesOf, edgeKey, isInCycle, memberCountOf, topKBy, topKByDegree, CLS_NOTED, type GraphPalette, type LegendEntry } from './graph/graphModel';
import { initialGraphState, type GraphState } from './graph/graphTypes';
import { isIndexingStatus } from './memoryStatus';
import {
  DEFAULT_LAYOUT,
  GRAPH_LAYOUTS,
  createGraph,
  createGraphHost,
  isLayoutAvailable,
  observeResize,
  rafThrottle,
  runLayout,
  type CytoscapeHandle,
} from './graph/cytoscapeSetup';

/**
 * Below this the node list cannot sit beside the canvas, so it becomes a drawer
 * the user opens over it. This is a *layout* threshold, not a capability one:
 * the graph is fully interactive at every width, and nothing at any width asks
 * the user to leave their workspace to use it.
 */
const TWO_PANE_PX = 620;
/**
 * Below this a 300px side-by-side inspector would leave a 100px canvas. The
 * agent window's right dock runs 500-640px, so the sheet has to cover more of
 * that range than the old 520px threshold did; between 600 and 640 the split
 * still leaves a usable canvas.
 */
const INSPECTOR_SHEET_PX = 600;
const LIST_PANE_PX = 268;
const SEARCH_DEBOUNCE_MS = 240;
/** Rows the node list will render at once. Past this the canvas is the map. */
const LIST_ROW_LIMIT = 200;
/** Relationships the inspector lists before asking to show the rest. */
const INSPECTOR_EDGE_LIMIT = 100;

async function boundedGraphRead<T>(request: Promise<T>): Promise<T> {
  let timer = 0;
  try {
    return await Promise.race([request, new Promise<never>((_, reject) => {
      timer = window.setTimeout(() => reject(new Error('Graph data took too long to load.')), 12_000);
    })]);
  } finally {
    window.clearTimeout(timer);
  }
}

const apiFetch: GraphFetch = {
  overview: (dir) => boundedGraphRead(memoryApi.graphOverview(dir)),
  expand: (dir, nodeId) => boundedGraphRead(memoryApi.graphExpand(dir, nodeId)),
  search: (dir, query) => boundedGraphRead(memoryApi.graphSearch(dir, query)),
};

/**
 * Toolbar metrics are not declared here. They are `.haru-memory-tool-btn`,
 * `.haru-memory-icon-btn` and `.haru-memory-select` in `memory.css`, all sized
 * from `--badge-h` / `--row-radius` / `--badge-px` so a graph control is the
 * same control as the panel header's. What is left in this file is behaviour:
 * the icon, whether it is disabled, and which tone it is in.
 */
const toolBtn: React.CSSProperties = {
  background: 'var(--overlay-hover)',
  color: 'var(--text-dim)',
};

/* `data-tone="error"` reads its colour from the class; the inline value is the
   same declaration for the first paint, before the stylesheet has loaded. */
const errorTone: React.CSSProperties = { color: 'var(--error)' };

const selectStyle: React.CSSProperties = {
  // Overridden per-select by the class; nothing layout-related lives here.
  background: 'var(--overlay-hover)',
  color: 'var(--text-main)',
};

const accentBtn: React.CSSProperties = {
  background: 'color-mix(in srgb, var(--accent) 18%, transparent)',
  color: 'var(--text-main)',
};

const clusterModes: ClusterMode[] = ['auto', 'off', 'module', 'language'];

export interface GraphViewProps {
  dir?: string;
  mode?: 'vanta' | 'code';
  /**
   * A control the host wants at the head of the toolbar. The agent window's
   * Graph panel puts its Code/Vanta switch here so the panel keeps one control
   * strip instead of stacking a second header above the graph.
   */
  modeSwitcher?: ReactNode;
  searchTarget?: { query: string };
  /**
   * Every note for this project. The panel owns the store so the canvas marker
   * and the inspector read one array; GraphView never fetches notes itself, so
   * the same component stays usable in the memory panel with no note surface.
   */
  notes?: GraphNote[];
  onAddNote?: (draft: GraphNoteDraft) => Promise<GraphNote>;
  onSetNoteStatus?: (id: number, status: GraphNoteStatus) => Promise<void>;
  onDeleteNote?: (id: number) => Promise<void>;
  onAskAgent?: (note: GraphNote) => void;
  onOpenFile?: (path: string, line?: number) => void;
  /** Build the graph index. The panel routes this to `vanta_reindex`. */
  onReindex?: () => void | Promise<void>;
  /**
   * The host's view of the background graph build. The agent window does not
   * initialise `haruStore`'s indexing listeners, so the store's status is not
   * evidence here; the panel listens to `indexing-stage` itself and hands the
   * graph stage's state down. `running` keeps an empty canvas in the honest
   * "indexing" state instead of claiming the project was never indexed.
   */
  buildState?: { running: boolean; phase?: string; error?: string | null } | null;
}

export default function GraphView({
  dir,
  mode = 'vanta',
  modeSwitcher,
  searchTarget,
  notes,
  onAddNote,
  onSetNoteStatus,
  onDeleteNote,
  onAskAgent,
  onOpenFile,
  onReindex,
  buildState,
}: GraphViewProps = {}) {
  const storeDir = useStore((s) => s.currentDir);
  const cdir = dir ?? storeDir;
  const indexVersion = useHaruStore((s) => buildState === undefined ? s.indexVersion : 0);
  const indexingStatus = useHaruStore((s) => s.indexingStatus);
  const indexPhase = useHaruStore((s) => s.indexPhase);
  const fetchForMode: GraphFetch = useMemo(
    () =>
      mode === 'code'
        ? {
            ...apiFetch,
            overview: (root: string) => boundedGraphRead(memoryApi.graphSymbols(root)),
          }
        : apiFetch,
    [mode],
  );

  const rootRef = useRef<HTMLDivElement | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const gridRef = useRef<HTMLDivElement | null>(null);
  const zoomLabelRef = useRef<HTMLSpanElement | null>(null);
  const cyRef = useRef<import('cytoscape').Core | null>(null);
  const handleRef = useRef<CytoscapeHandle | null>(null);
  const hostApiRef = useRef<(GraphHost & { setLayout: (id: string) => void; select: (id: string | null) => void; zoomBy: (f: number) => void; setHover: (id: string | null) => void }) | null>(null);
  const controllerRef = useRef<GraphController | null>(null);

  const [graph, setGraph] = useState<GraphState>(() => initialGraphState(cdir));
  // Kept in state, not read from the controller during render: `loadMore` and
  // `showAll` change only the controller's draw limit (not the reducer state),
  // so a render-time read would be stale after them. The subscription below
  // refreshes this on every controller notification.
  const [drawStats, setDrawStats] = useState<{ shown: number; total: number; hasMore: boolean }>({
    shown: 0,
    total: 0,
    hasMore: false,
  });
  const [palette, setPalette] = useState<GraphPalette | null>(null);
  const [layoutId, setLayoutId] = useState<string>(DEFAULT_LAYOUT);
  const [query, setQuery] = useState('');
  // Obsidian-style live graph display & physics controls.
  const [displayOpen, setDisplayOpen] = useState(false);
  const [showArrows, setShowArrows] = useState(true);
  const [edgeOpacity, setEdgeOpacity] = useState(0.36);
  const [textFadeZoom, setTextFadeZoom] = useState(8);
  const [repulsionScale, setRepulsionScale] = useState(1);
  // `0` means "not measured yet", which renders as wide: `ResizeObserver` fires
  // on `observe()`, so the first real measurement lands before anything is drawn.
  const [width, setWidth] = useState(0);
  const [listOpen, setListOpen] = useState(false);
  const [filled, setFilled] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  /** The relationship the inspector is showing, as an `edgeKey`. */
  const [edgeFocus, setEdgeFocus] = useState<string | null>(null);
  const [isolate, setIsolate] = useState<GraphIsolate>(null);
  const [cyclesOnly, setCyclesOnly] = useState(false);
  // The mount effect runs once per project, so anything the resize callback
  // needs to read has to come from a ref rather than from this render's props.
  const layoutRef = useRef(DEFAULT_LAYOUT);

  // -- graph notes -----------------------------------------------------------
  // The store lives in the host (`GraphPanel`), not here: the canvas marker and
  // the inspector must read the same rows, and a note added by the agent while
  // the panel is open has to appear without a remount.
  const [noteDraftOpen, setNoteDraftOpen] = useState(false);
  const [noteKind, setNoteKind] = useState<GraphNoteKind>('note');
  const [noteBody, setNoteBody] = useState('');
  const [noteSaving, setNoteSaving] = useState(false);
  const [noteError, setNoteError] = useState<string | null>(null);


  // -- mount: one cytoscape core, one controller, one ResizeObserver ----------
  useEffect(() => {
    const container = hostRef.current;
    if (!container) return;
    const handle = createGraph(container, { onPalette: setPalette });
    const host = createGraphHost(handle.cy);
    const controller = new GraphController(fetchForMode, host, cdir);
    if (mode === 'code') controller.setClusterMode('off');
    handleRef.current = handle;
    cyRef.current = handle.cy;
    hostApiRef.current = host;
    controllerRef.current = controller;
    handle.cy.resize();
    runLayout(handle.cy, DEFAULT_LAYOUT, { fit: true });
    const unsubscribe = controller.subscribe((next) => {
      setGraph(next);
      // One summary per notification: the paint may have changed the draw
      // limit without changing `next`.
      setDrawStats(controller.drawnSummary());
    });

    // One observer for both jobs: the canvas has to be told its box changed,
    // and the panel has to be told how much room it has - the layout below is a
    // function of that width. The redraw is throttled to one per frame because
    // a drag-resize reports every intermediate width; the *layout* is not
    // re-run at all, which is what made dragging the panel edge stutter.
    const refit = rafThrottle(() => {
      handle.cy.resize();
      // Through the host, not straight to `cy.fit`: the host owns the framing
      // policy, and a panel resized down to a two-node drawing needs the same
      // legible frame a fresh load gives it.
      host.fit();
    });
    const stopObserving = observeResize(container, (measured) => {
      setWidth(measured);
      refit();
    });

    // The dot grid is the canvas's sense of place: it moves and scales with the
    // graph, but it is a CSS background, so the work is two custom properties
    // and the label text - one write per animation frame, never a layout. The
    // readout is updated through a ref rather than React state because a pan is
    // continuous; re-rendering this component sixty times a second for a number
    // would cost more than the canvas it describes.
    const syncViewport = rafThrottle(() => {
      const viewport = host.viewport();
      const grid = gridRef.current;
      if (grid) {
        // Clamp the pitch so a fully zoomed-out drawing does not turn the
        // background into a solid wash and a zoomed-in one does not leave a
        // single dot on screen.
        const size = Math.max(12, Math.min(42, 18 * viewport.zoom));
        grid.style.setProperty('--graph-dot-size', `${size.toFixed(1)}px`);
        grid.style.setProperty('--graph-dot-x', `${viewport.pan.x.toFixed(1)}px`);
        grid.style.setProperty('--graph-dot-y', `${viewport.pan.y.toFixed(1)}px`);
      }
      if (zoomLabelRef.current) {
        zoomLabelRef.current.textContent = `${Math.round(viewport.zoom * 100)}%`;
      }
    });
    handle.cy.on('viewport', syncViewport);
    syncViewport();

    // A tap is a drill-in: focus, then load one hop. The controller owns the
    // ordering and the stale guard; this only translates the event. A tap on a
    // module bubble is the other drill-in - it opens the module rather than
    // fetching it, which is the whole point of having grouped it.
    const onNodeTap = (event: { target: { id: () => string } }) => {
      const id = event.target.id();
      setEdgeFocus(null);
      if (controller.isClusterElement(id)) {
        controller.drill(controller.clusterKeyOf(id));
        return;
      }
      controller.focus(id);
      host.select(id);
      void controller.expand(id);
    };
    // A relationship is selectable too: the inspector answers "which kind, how
    // strong, between what" without expanding anything.
    const onEdgeTap = (event: { target: { id: () => string } }) => {
      const id = event.target.id();
      setEdgeFocus(id.startsWith('edge:') ? id.slice('edge:'.length) : id);
      controller.focus(null);
      host.select(id);
    };
    const onCanvasTap = () => {
      setEdgeFocus(null);
      host.select(null);
      controller.focus(null);
    };
    // Hover earns a label without a click, at any zoom and with no layout
    // work: one class on the node under the pointer.
    const onHoverIn = (event: { target: { id: () => string } }) => host.setHover(event.target.id());
    const onHoverOut = () => host.setHover(null);
    const onCoreTap = (evt: { target: unknown }) => {
      if (evt.target === handle.cy) onCanvasTap();
    };
    handle.cy.on('tap', 'node', onNodeTap);
    handle.cy.on('tap', 'edge', onEdgeTap);
    handle.cy.on('mouseover', 'node', onHoverIn);
    handle.cy.on('mouseout', 'node', onHoverOut);
    handle.cy.on('tap', onCoreTap);

    void controller.load(cdir);

    return () => {
      unsubscribe();
      refit.cancel();
      syncViewport.cancel();
      stopObserving();
      handle.cy.off('tap', 'node', onNodeTap);
      handle.cy.off('tap', 'edge', onEdgeTap);
      handle.cy.off('mouseover', 'node', onHoverIn);
      handle.cy.off('mouseout', 'node', onHoverOut);
      handle.cy.off('tap', onCoreTap);
      handle.cy.off('viewport', syncViewport);
      controller.dispose();
      handle.destroy();
      handleRef.current = null;
      cyRef.current = null;
      hostApiRef.current = null;
      controllerRef.current = null;
    };
    // Re-mounting on `cdir` is deliberate: the core is bound to a container and
    // the state to a project, and a half-migrated graph is worse than a redraw.
    // `mode` switches the root fetch between the Vanta community map and the
    // raw symbol dependency graph.
  }, [cdir, fetchForMode, mode]);


  // A finished re-index changes the graph underneath us; the root load is the
  // only thing that can see it, and it is bounded.
  useEffect(() => {
    if (indexVersion > 0) void controllerRef.current?.refresh();
  }, [indexVersion]);

  // -- search, debounced; the controller owns the generation guard ------------
  const searchTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => {
    if (searchTimer.current) clearTimeout(searchTimer.current);
  }, []);

  const onQueryChange = useCallback((next: string) => {
    setQuery(next);
    if (searchTimer.current) clearTimeout(searchTimer.current);
    searchTimer.current = setTimeout(() => {
      void controllerRef.current?.search(next);
    }, SEARCH_DEBOUNCE_MS);
  }, []);

  useEffect(() => {
    if (searchTarget && mode === 'code') onQueryChange(searchTarget.query);
  }, [searchTarget, mode, onQueryChange]);

  const clearQuery = useCallback(() => {
    if (searchTimer.current) clearTimeout(searchTimer.current);
    setQuery('');
    controllerRef.current?.clearSearch();
  }, []);

  const pickLayout = useCallback((id: string) => {
    layoutRef.current = id;
    setLayoutId(id);
    hostApiRef.current?.setLayout(id);
    const cy = cyRef.current;
    if (cy) runLayout(cy, id, { fit: true, repulsionScale });
  }, [repulsionScale]);

  const updateDisplay = useCallback(
    (patch: { showArrows?: boolean; edgeOpacity?: number; textFadeZoom?: number }) => {
      const next = {
        showArrows: patch.showArrows ?? showArrows,
        edgeOpacity: patch.edgeOpacity ?? edgeOpacity,
        textFadeZoom: patch.textFadeZoom ?? textFadeZoom,
      };
      if (patch.showArrows !== undefined) setShowArrows(patch.showArrows);
      if (patch.edgeOpacity !== undefined) setEdgeOpacity(patch.edgeOpacity);
      if (patch.textFadeZoom !== undefined) setTextFadeZoom(patch.textFadeZoom);
      handleRef.current?.setDisplayOptions(next);
    },
    [edgeOpacity, showArrows, textFadeZoom],
  );

  const updateRepulsion = useCallback(
    (nextScale: number) => {
      setRepulsionScale(nextScale);
      const cy = cyRef.current;
      if (cy) runLayout(cy, layoutRef.current, { fit: false, repulsionScale: nextScale });
    },
    [],
  );

  const resetDisplay = useCallback(() => {
    setShowArrows(true);
    setEdgeOpacity(0.36);
    setTextFadeZoom(8);
    setRepulsionScale(1);
    handleRef.current?.setDisplayOptions({ showArrows: true, edgeOpacity: 0.36, textFadeZoom: 8 });
    const cy = cyRef.current;
    if (cy) runLayout(cy, layoutRef.current, { fit: true, repulsionScale: 1 });
  }, []);

  const pickClusterMode = useCallback((mode: ClusterMode) => {
    controllerRef.current?.setClusterMode(mode);
  }, []);

  // The updater must stay pure - it can run twice - so the side effect rides on
  // a ref that is the single source of truth for "is the filter on".
  const cyclesRef = useRef(false);
  const toggleCycles = useCallback(() => {
    cyclesRef.current = !cyclesRef.current;
    setCyclesOnly(cyclesRef.current);
    controllerRef.current?.setCyclesOnly(cyclesRef.current);
  }, []);

  // A legend swatch isolates its language; the active one clears the filter.
  const toggleLanguage = useCallback((language: string) => {
    const next: GraphIsolate = isolate?.kind === 'language' && isolate.language === language ? null : { kind: 'language', language };
    setIsolate(next);
    controllerRef.current?.setIsolate(next);
  }, [isolate]);

  const twoPane = width === 0 || width >= TWO_PANE_PX;
  const sheetInspector = width > 0 && width < INSPECTOR_SHEET_PX;
  // The node list stays up in every state, including the orphan one: the
  // search box lives in it, and searching the whole project is the fastest way
  // out of an index that came back with nodes but no relationships.
  const showList = !filled && (twoPane || listOpen);

  // Escape backs out of whatever this surface added, in the order the user
  // most likely entered it. The panel never navigates anywhere to do this.
  useEffect(() => {
    if (!filled && !listOpen && !isolate && !cyclesOnly && !displayOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (displayOpen) setDisplayOpen(false);
      else if (filled) setFilled(false);
      else if (listOpen) setListOpen(false);
      else if (isolate) {
        setIsolate(null);
        controllerRef.current?.setIsolate(null);
      } else if (cyclesRef.current) toggleCycles();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [filled, listOpen, isolate, cyclesOnly, displayOpen, toggleCycles]);

  useEffect(() => {
    const onChange = () => setFullscreen(Boolean(document.fullscreenElement));
    document.addEventListener('fullscreenchange', onChange);
    return () => document.removeEventListener('fullscreenchange', onChange);
  }, []);

  // Fullscreen is the panel's, not the window's: the same graph, the same
  // controls and the same Escape contract, with the dock out of the way. A
  // WebView that refuses the request falls back to the in-panel fill rather
  // than pretending nothing happened.
  const toggleFullscreen = useCallback(async () => {
    const root = rootRef.current;
    if (document.fullscreenElement) {
      try {
        await document.exitFullscreen?.();
      } catch {
        setFullscreen(false);
      }
      return;
    }
    try {
      if (root?.requestFullscreen) {
        await root.requestFullscreen();
        return;
      }
    } catch {
      // Fall through to the in-panel fill.
    }
    setFilled(true);
  }, []);

  const indexing = buildState === undefined ? isIndexingStatus(indexingStatus) : Boolean(buildState?.running);
  const empty: GraphEmptyState =
    buildState?.error && graph.nodes.length === 0
      ? { kind: 'error', error: buildState.error }
      : deriveEmptyState(graph, { indexing });
  const indexPhaseText = buildState?.running ? buildState.phase ?? 'building the graph' : indexPhase;
  const degree = useMemo(() => degreesOf(graph.edges), [graph.edges]);
  const legend: LegendEntry[] = useMemo(() => (palette ? buildLegend(graph.nodes, palette) : []), [graph.nodes, palette]);
  const cycleCount = useMemo(() => graph.nodes.filter(isInCycle).length, [graph.nodes]);
  const focused = useMemo(() => graph.nodes.find((n) => n.id === graph.focus) ?? null, [graph.nodes, graph.focus]);
  const nodeById = useMemo(() => new Map(graph.nodes.map((n) => [n.id, n])), [graph.nodes]);
  /**
   * A relationship can be synthetic: the grouped view draws one edge per
   * module pair, and that edge is not in `graph.edges`. Read it back from the
   * canvas so selecting a module connection still has a subject.
   */
  const focusedEdge: GraphEdge | null = useMemo(() => {
    if (!edgeFocus) return null;
    const stored = graph.edges.find((e) => edgeKey(e) === edgeFocus);
    if (stored) return stored;
    const ele = cyRef.current?.getElementById(`edge:${edgeFocus}`);
    if (!ele || ele.empty()) return null;
    const data = ele.data() as Record<string, unknown>;
    return {
      source: String(data.source ?? ''),
      target: String(data.target ?? ''),
      kind: String(data.kind ?? ''),
      in_cycle: data.inCycle === true,
      weight: typeof data.weight === 'number' ? data.weight : undefined,
    } as GraphEdge;
  }, [edgeFocus, graph]);
  const labelOfNode = useCallback(
    (id: string): string => {
      const known = nodeById.get(id);
      if (known) return known.label;
      const ele = cyRef.current?.getElementById(id);
      if (ele && ele.nonempty()) return String(ele.data('label') ?? id);
      return id;
    },
    [nodeById],
  );
  const focusedEdgeWeight = useMemo(() => {
    const raw = (focusedEdge as unknown as { weight?: unknown } | null)?.weight;
    return typeof raw === 'number' && Number.isFinite(raw) ? raw : null;
  }, [focusedEdge]);
  const focusedEdges = useMemo(() => {
    if (!focused) return [];
    return graph.edges
      .filter((e) => e.source === focused.id || e.target === focused.id)
      .map((e) => ({
        edge: e,
        outgoing: e.source === focused.id,
        otherId: e.source === focused.id ? e.target : e.source,
      }))
      .map((r) => ({ ...r, other: nodeById.get(r.otherId) ?? null }));
  }, [focused, graph.edges, nodeById]);
  // A hub can have thousands of relationships; the inspector lists a bounded
  // page of them and offers the rest, rather than mounting every row.
  const [edgesExpanded, setEdgesExpanded] = useState(false);
  useEffect(() => {
    setEdgesExpanded(false);
  }, [focused?.id]);
  const shownFocusedEdges = edgesExpanded ? focusedEdges : focusedEdges.slice(0, INSPECTOR_EDGE_LIMIT);

  // A relationship that a re-index removed must not keep the inspector open on
  // a row no reader can point at.
  useEffect(() => {
    if (edgeFocus && !focusedEdge) setEdgeFocus(null);
  }, [edgeFocus, focusedEdge]);

  const notesEnabled = Boolean(onAddNote);
  const focusedNotes = useMemo(() => {
    if (!focused) return [];
    return [...(notes ?? [])]
      .filter((note) => note.node_id === focused.id)
      .sort((a, b) =>
        a.status === b.status ? b.updated_ms - a.updated_ms : a.status === 'open' ? -1 : 1,
      );
  }, [notes, focused]);
  const openNoteNodes = useMemo(() => {
    const ids = new Set<string>();
    for (const note of notes ?? []) if (note.status === 'open') ids.add(note.node_id);
    return ids;
  }, [notes]);

  // A pin belongs to the node that was focused when it was written, so the
  // composer never carries half a draft onto the next node.
  useEffect(() => {
    setNoteDraftOpen(false);
    setNoteBody('');
    setNoteError(null);
  }, [focused?.id]);

  // Selection is a description of the state, like the focus ring: a rebuild
  // replaces the elements and cytoscape's own `:selected` flag goes with them.
  useEffect(() => {
    if (focused) hostApiRef.current?.select(focused.id);
    else if (focusedEdge) hostApiRef.current?.select(`edge:${edgeKey(focusedEdge)}`);
  }, [focused, focusedEdge, graph]);

  // The canvas is rebuilt wholesale by the controller (elements replaced, not
  // patched), so the marker is re-applied after every emitted state change -
  // a rebuild from grouping or search would otherwise drop it.
  useEffect(() => {
    const cy = cyRef.current;
    if (!cy) return;
    // One batch for the whole marker pass: outside it every addClass is its own
    // style recalculation, and a node with notes is the common case after a load.
    cy.batch(() => {
      cy.nodes().removeClass(CLS_NOTED);
      for (const id of openNoteNodes) {
        const node = cy.getElementById(id);
        if (node.nonempty()) node.addClass(CLS_NOTED);
      }
    });
  }, [openNoteNodes, graph]);

  const submitNote = useCallback(async () => {
    const body = noteBody.trim();
    if (!focused || !onAddNote || !body || noteSaving) return;
    setNoteSaving(true);
    setNoteError(null);
    try {
      await onAddNote({
        nodeId: focused.id,
        label: focused.label,
        file: focused.file,
        line: focused.line,
        kind: noteKind,
        body,
      });
      setNoteBody('');
      setNoteDraftOpen(false);
    } catch (e) {
      setNoteError(String(e));
    } finally {
      setNoteSaving(false);
    }
  }, [focused, noteBody, noteKind, noteSaving, onAddNote]);

  const changeNoteStatus = useCallback(
    async (note: GraphNote, status: GraphNoteStatus) => {
      if (!onSetNoteStatus) return;
      setNoteError(null);
      try {
        await onSetNoteStatus(note.id, status);
      } catch (e) {
        setNoteError(String(e));
      }
    },
    [onSetNoteStatus],
  );

  const removeNote = useCallback(
    async (note: GraphNote) => {
      if (!onDeleteNote) return;
      setNoteError(null);
      try {
        await onDeleteNote(note.id);
      } catch (e) {
        setNoteError(String(e));
      }
    },
    [onDeleteNote],
  );
  const ranked = useMemo(
    () => topKByDegree(graph.nodes, degree, LIST_ROW_LIMIT),
    [graph.nodes, degree],
  );
  // A search replaces the list rather than filtering it: the sidebar shows what
  // the query matched, everything else is still on the canvas behind it.
  const searchMatches = useMemo(() => {
    const wanted = new Set(graph.search.matches);
    return graph.nodes.filter((n) => wanted.has(n.id));
  }, [graph.nodes, graph.search.matches]);
  const searchingSearch = query.trim() !== '' && graph.search.status !== 'idle';
  /**
   * The list is built from what the canvas is drawing, not from what the index
   * holds. While the canvas shows twelve module bubbles, a list of 150 files is
   * a list of things the user cannot point at - and it is the list, not a tap
   * on a 14px bubble, that has to be the way into a module.
   */
  const drawn = useMemo(
    () => projectGraph(graph.nodes, graph.edges, { ...graph.view, searching: searchingSearch }),
    [graph, searchingSearch],
  );
  const rows = useMemo(() => {
    if (!drawn) return searchMatches.length ? searchMatches.slice(0, LIST_ROW_LIMIT) : ranked;
    // Bubbles first: they are the top level of the thing being explored. The
    // ranking is bounded - sorting the whole drawn set to keep 200 rows was the
    // same full-sort cost the canvas already avoids.
    const weight = (n: GraphNode) => (isClusterId(n.id) ? 1_000_000 + memberCountOf(n) : degree.get(n.id) ?? 0);
    return topKBy(drawn.nodes, (a, b) => weight(a) > weight(b), LIST_ROW_LIMIT);
  }, [drawn, searchMatches, ranked, degree]);
  // What the list is not showing: the row cap is a render bound, not a data
  // one, and a silent cap reads as "that is everything".
  const hiddenRows = useMemo(() => {
    const total = drawn ? drawn.nodes.length : searchMatches.length || ranked.length;
    return Math.max(0, total - rows.length);
  }, [drawn, searchMatches, ranked, rows]);
  const rowDegree = useMemo(() => (drawn ? degreesOf(drawn.edges) : degree), [drawn, degree]);
  const drawnCounts = drawn
    ? `${drawn.nodes.length} ${graph.view.drilled ? 'modules in view' : 'modules'} · ${drawn.edges.length} links`
    : null;

  /** One row's action: open a module, or drill into a real node. */
  const pickRow = useCallback((id: string) => {
    const controller = controllerRef.current;
    if (!controller) return;
    setEdgeFocus(null);
    if (controller.isClusterElement(id)) {
      controller.drill(controller.clusterKeyOf(id));
      return;
    }
    controller.focusAndReveal(id);
    hostApiRef.current?.select(id);
    void controller.expand(id);
  }, []);

  /** Jump from a relationship to one of its ends, without loading a hop. */
  const focusEdgeEndpoint = useCallback((id: string) => {
    setEdgeFocus(null);
    controllerRef.current?.focus(id);
    hostApiRef.current?.select(id);
  }, []);

  const counts = (
    <span className="haru-badge" style={{ width: 'fit-content' }}>
      {graph.nodes.length} loaded · {graph.edges.length} edges
      {graph.trail.length > 0 ? ` · ${graph.trail.length} level${graph.trail.length === 1 ? '' : 's'} deep` : ''}
    </span>
  );

  return (
    <div
      ref={rootRef}
      className="haru-graph-root"
      style={{ flex: 1, width: '100%', minWidth: 0, height: '100%', display: 'flex', flexDirection: 'column', position: 'relative', background: 'var(--bg-deep)', overflow: 'hidden' }}
      data-haru-graph-fill={filled ? 'true' : undefined}
      data-haru-graph-fullscreen={fullscreen ? 'true' : undefined}
    >
      {graph.overview.status === 'loading' && (
        <div className="haru-graph-loadbar" aria-hidden>
          <div />
        </div>
      )}
      {/* -- toolbar -------------------------------------------------------- */}
      {/* Hidden in the filled mode, where the canvas has the panel and the
          controls that would be lost with it ride on the canvas edge. */}
      {!filled && (
      /* `--memory-bar-h`, the same height the panel header reads: the toolbar is
         the panel's second control strip, and switching to a table view does not
         change how much of the panel is chrome. */
      <div className="haru-memory-bar" style={{ flexWrap: 'wrap', rowGap: 'var(--row-gap)' }}>
        <button
          onClick={() => controllerRef.current?.back()}
          disabled={graph.trail.length === 0}
          className="haru-memory-icon-btn"
          title="Back out of this node"
          aria-label="Back out of this node"
        >
          <PhosphorIcon icon={ArrowLeft01Icon} size={13} />
        </button>

        {modeSwitcher}

        <div style={{ display: 'flex', alignItems: 'center', gap: 'var(--row-gap)', minWidth: 0, fontSize: 'var(--font-xs)', fontFamily: 'var(--font-sans)', color: 'var(--text-dim)' }}>
          <span style={{ color: 'var(--text-muted)' }}>graph</span>
          {graph.trail.map((frame) => (
            <span key={frame.nodeId} style={{ display: 'flex', alignItems: 'center', gap: 4, minWidth: 0 }}>
              <span style={{ color: 'var(--text-faint)' }}>/</span>
              <button
                onClick={() => controllerRef.current?.focus(frame.nodeId)}
                style={{ background: 'transparent', border: 'none', color: 'var(--text-main)', cursor: 'pointer', font: 'inherit', padding: 0, maxWidth: 140, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}
              >
                {frame.label}
              </button>
            </span>
          ))}
          {/* The grouping breadcrumb. Drilling in is one level deep and always
              reversible, and this is the way out of it. */}
          {graph.view.drilled && (
            <span style={{ display: 'flex', alignItems: 'center', gap: 'var(--row-gap)', minWidth: 0 }}>
              <span style={{ color: 'var(--text-faint)' }}>/</span>
              <button
                onClick={() => controllerRef.current?.drill(null)}
                title="Back to every module"
                aria-label={`Back to every module — ${graph.view.drilled}`}
                className="haru-memory-accent-btn"
                style={{ ...accentBtn, maxWidth: 160, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}
              >
                {graph.view.drilled}
              </button>
            </span>
          )}
        </div>

        <div className="haru-memory-bar-spacer" style={{ display: 'flex', alignItems: 'center', gap: 'var(--row-gap)' }}>
          {!twoPane && (
            <button
              onClick={() => setListOpen((open) => !open)}
              title="Show the nodes that are loaded"
              aria-label={listOpen ? 'Hide the node list' : 'Show the node list'}
              aria-expanded={listOpen}
              className="haru-memory-tool-btn"
              data-active={listOpen}
              style={toolBtn}
            >
              <PhosphorIcon icon={Menu01Icon} size={13} />
              <span>{graph.nodes.length}</span>
            </button>
          )}

          <select
            value={layoutId}
            onChange={(e) => pickLayout(e.target.value)}
            title="Layout"
            aria-label="Layout"
            className="haru-memory-select"
            style={selectStyle}
          >
            {GRAPH_LAYOUTS.map((l) => (
              <option key={l.id} value={l.id} disabled={Boolean(l.requires) && !isLayoutAvailable(l.id)}>
                {l.label}
                {l.requires && !isLayoutAvailable(l.id) ? ` (needs ${l.requires})` : ''}
              </option>
            ))}
          </select>

          <select
            value={graph.view.cluster}
            onChange={(e) => pickClusterMode(e.target.value as ClusterMode)}
            title="Grouping"
            aria-label="Group the nodes"
            className="haru-memory-select"
            style={selectStyle}
          >
            {clusterModes.map((mode) => (
              <option key={mode} value={mode}>{CLUSTER_MODE_LABELS[mode]}</option>
            ))}
          </select>

          {cycleCount > 0 && (
            <button
              onClick={toggleCycles}
              title="Show only nodes in a cycle"
              aria-label={`Show only nodes in a cycle (${cycleCount})`}
              className="haru-memory-tool-btn"
              data-tone={cyclesOnly ? 'error' : undefined}
              data-active={cyclesOnly}
              style={{ ...toolBtn, ...(cyclesOnly ? errorTone : null) }}
            >
              <PhosphorIcon icon={Alert02Icon} size={13} />
              <span>{cycleCount}</span>
            </button>
          )}

          <button
            type="button"
            onClick={() => setDisplayOpen((open) => !open)}
            className="haru-memory-icon-btn"
            data-active={displayOpen}
            data-tone={displayOpen ? 'accent' : undefined}
            style={toolBtn}
            title="Graph display & forces"
            aria-label="Graph display settings"
            aria-expanded={displayOpen}
          >
            <PhosphorIcon icon={SlidersHorizontalIcon} size={13} />
          </button>
          <button onClick={() => void controllerRef.current?.refresh()} className="haru-memory-icon-btn" style={toolBtn} title="Reload the root graph" aria-label="Reload the root graph">
            <PhosphorIcon icon={RefreshIcon} size={13} />
          </button>
          <button
            onClick={() => setFilled((on) => !on)}
            title={filled ? 'Put the controls back' : 'Give the whole panel to the graph'}
            aria-label={filled ? 'Put the graph controls back' : 'Give the whole panel to the graph'}
            aria-pressed={filled}
            className="haru-memory-icon-btn"
            data-active={filled}
            data-tone={filled ? 'accent' : undefined}
            style={toolBtn}
          >
            <PhosphorIcon icon={ViewIcon} size={13} />
          </button>
          <button
            onClick={() => void toggleFullscreen()}
            title={fullscreen ? 'Leave fullscreen' : 'Fullscreen'}
            aria-label={fullscreen ? 'Leave fullscreen' : 'Fullscreen'}
            aria-pressed={fullscreen}
            className="haru-memory-icon-btn"
            data-active={fullscreen}
            data-tone={fullscreen ? 'accent' : undefined}
            style={toolBtn}
          >
            <PhosphorIcon icon={fullscreen ? MinimizeScreenIcon : FullScreenIcon} size={13} />
          </button>
        </div>
      </div>
      )}

      <div style={{ flex: 1, display: 'flex', minHeight: 0, position: 'relative' }}>
        {/* -- sidebar: search + what is loaded right now ------------------- */}
        {twoPane && !filled && showList && (
              <div className="haru-memory-graph-pane" style={{ width: LIST_PANE_PX }}>
                <NodeList
                  query={query}
                  onQueryChange={onQueryChange}
                  searching={graph.search.status === 'loading'}
                  onClearSearch={clearQuery}
                  nodeCount={graph.nodes.length}
                  edgeCount={graph.edges.length}
                  groupNote={drawnCounts}
                  rows={rows}
                  degree={rowDegree}
                  focus={graph.focus}
                  trail={graph.trail}
                  expands={graph.expands}
                  hasMore={drawStats.hasMore}
                  shownCount={drawStats.shown}
                  hiddenRows={hiddenRows}
                  onLoadMore={() => controllerRef.current?.loadMore()}
                  onShowAll={() => controllerRef.current?.showAll()}
                  onSelect={pickRow}
                  onCollapse={(id) => controllerRef.current?.collapse(id)}
                  onExpand={(id) => void controllerRef.current?.expand(id)}
                />
              </div>
        )}

        {/* -- canvas -------------------------------------------------------- */}
        <div className="haru-graph-canvas-wrap" style={{ flex: 1, position: 'relative', minWidth: 0 }}>
          {/* The dot grid is a CSS layer under a transparent cytoscape canvas:
              it gives pan and zoom a fixed reference without a node or an edge
              being drawn twice. Its pitch and offset are CSS variables written
              once per animation frame by the viewport handler. */}
          <div ref={gridRef} className="haru-graph-dots" aria-hidden />
          <div ref={hostRef} style={{ position: 'absolute', inset: 0, zIndex: 1 }} data-testid="haru-graph-canvas" />
          <div className="haru-graph-zoom-dock" aria-label="Canvas zoom controls">
            <button onClick={() => hostApiRef.current?.zoomBy(0.8)} className="haru-memory-icon-btn" title="Zoom out" aria-label="Zoom out">
              <PhosphorIcon icon={MinusSignIcon} size={12} />
            </button>
            <span ref={zoomLabelRef} className="haru-graph-zoom" title="Zoom level" aria-hidden>100%</span>
            <button onClick={() => hostApiRef.current?.zoomBy(1.25)} className="haru-memory-icon-btn" title="Zoom in" aria-label="Zoom in">
              <PhosphorIcon icon={Add01Icon} size={12} />
            </button>
            <span className="haru-graph-dock-sep" aria-hidden />
            <button onClick={() => hostApiRef.current?.fit()} className="haru-memory-icon-btn" title="Fit to screen" aria-label="Fit to screen">
              <PhosphorIcon icon={Maximize01Icon} size={12} />
            </button>
          </div>

          <AnimatePresence>
            {displayOpen && !filled && (
              <motion.div
                initial={{ opacity: 0, y: -6, scale: 0.98 }}
                animate={{ opacity: 1, y: 0, scale: 1 }}
                exit={{ opacity: 0, y: -4, scale: 0.98 }}
                transition={{ duration: 0.14 }}
                className="haru-graph-display-card"
                role="dialog"
                aria-label="Graph display settings"
              >
                <div className="haru-graph-display-head">
                  <span>Display &amp; Forces</span>
                  <button type="button" className="haru-graph-display-reset" onClick={resetDisplay}>
                    Reset
                  </button>
                </div>
                <label className="haru-graph-display-toggle">
                  <span>Directional arrows</span>
                  <input
                    type="checkbox"
                    checked={showArrows}
                    onChange={(e) => updateDisplay({ showArrows: e.target.checked })}
                  />
                </label>
                <label className="haru-graph-display-range">
                  <div>
                    <span>Link fade</span>
                    <span>{Math.round(edgeOpacity * 100)}%</span>
                  </div>
                  <input
                    type="range"
                    min={0.12}
                    max={0.95}
                    step={0.04}
                    value={edgeOpacity}
                    onChange={(e) => updateDisplay({ edgeOpacity: Number(e.target.value) })}
                  />
                </label>
                <label className="haru-graph-display-range">
                  <div>
                    <span>Label threshold</span>
                    <span>{textFadeZoom}</span>
                  </div>
                  <input
                    type="range"
                    min={0}
                    max={16}
                    step={1}
                    value={textFadeZoom}
                    onChange={(e) => updateDisplay({ textFadeZoom: Number(e.target.value) })}
                  />
                </label>
                <label className="haru-graph-display-range">
                  <div>
                    <span>Repel force</span>
                    <span>{repulsionScale.toFixed(1)}x</span>
                  </div>
                  <input
                    type="range"
                    min={0.5}
                    max={2.2}
                    step={0.1}
                    value={repulsionScale}
                    onChange={(e) => updateRepulsion(Number(e.target.value))}
                  />
                </label>
              </motion.div>
            )}
          </AnimatePresence>

          {/* Narrow panels get the node list as a drawer over the canvas rather
              than beside it: the canvas keeps its width, so opening the list
              costs no re-layout and no re-fit. */}
          {!twoPane && !filled && listOpen && (
            <>
              <button
                onClick={() => setListOpen(false)}
                aria-label="Close the node list"
                style={{ position: 'absolute', inset: 0, zIndex: 7, background: 'color-mix(in srgb, var(--bg-deep) 62%, transparent)', border: 'none', cursor: 'pointer' }}
              />
              <div
                className="haru-memory-graph-pane"
                style={{
                  position: 'absolute', left: 0, top: 0, bottom: 0,
                  width: Math.min(LIST_PANE_PX, width || LIST_PANE_PX),
                  zIndex: 8,
                  boxShadow: 'var(--dock-shadow)',
                }}
              >
                <NodeList
                  query={query}
                  onQueryChange={onQueryChange}
                  searching={graph.search.status === 'loading'}
                  onClearSearch={clearQuery}
                  nodeCount={graph.nodes.length}
                  edgeCount={graph.edges.length}
                  groupNote={drawnCounts}
                  rows={rows}
                  degree={rowDegree}
                  focus={graph.focus}
                  trail={graph.trail}
                  expands={graph.expands}
                  onSelect={(id) => {
                    setListOpen(false);
                    pickRow(id);
                  }}
                  hasMore={drawStats.hasMore}
                  shownCount={drawStats.shown}
                  hiddenRows={hiddenRows}
                  onLoadMore={() => controllerRef.current?.loadMore()}
                  onShowAll={() => controllerRef.current?.showAll()}
                  onCollapse={(id) => controllerRef.current?.collapse(id)}
                  onExpand={(id) => void controllerRef.current?.expand(id)}
                />
              </div>
            </>
          )}

          {/* Filled: the canvas takes the panel, and the controls that would be
              lost with the toolbar ride on the canvas edge instead. Nothing
              navigates away and nothing is dismissed - this is still the same
              panel, at the same size, with the same graph. */}
          {filled && (
            /* Compact filled-mode corner exit pill; zoom & fit remain on the bottom-right dock. */
            <div
              className="haru-graph-filled-dock"
            >
              <button
                onClick={() => void toggleFullscreen()}
                className="haru-memory-icon-btn"
                data-active={fullscreen}
                data-tone={fullscreen ? 'accent' : undefined}
                title={fullscreen ? 'Leave fullscreen' : 'Fullscreen'}
                aria-label={fullscreen ? 'Leave fullscreen' : 'Fullscreen'}
              >
                <PhosphorIcon icon={fullscreen ? MinimizeScreenIcon : FullScreenIcon} size={13} />
              </button>
              <button
                onClick={() => {
                  if (fullscreen) void toggleFullscreen();
                  else setFilled(false);
                }}
                className="haru-memory-icon-btn"
                data-tone="accent"
                title={fullscreen ? 'Leave fullscreen' : 'Put the graph controls back'}
                aria-label={fullscreen ? 'Leave fullscreen' : 'Put the graph controls back'}
              >
                <PhosphorIcon icon={Cancel01Icon} size={13} />
              </button>
            </div>
          )}

          <EmptyOverlay
            state={empty}
            indexing={indexing}
            indexPhase={indexPhaseText}
            orphans={empty.kind === 'no-connections' && !showList ? ranked : []}
            onReindex={() => {
              if (onReindex) {
                void Promise.resolve(onReindex()).then(() => controllerRef.current?.refresh());
              } else {
                void useHaruStore.getState().startIndexing();
              }
            }}
            onRetry={() => void controllerRef.current?.refresh()}
            onClearSearch={clearQuery}
            onPick={(id) => {
              setEdgeFocus(null);
              controllerRef.current?.focus(id);
              void controllerRef.current?.expand(id);
            }}
          />

          {/* legend + counts */}
          {empty.kind === 'content' && (
            <div
              className="haru-memory-section"
              style={{
                position: 'absolute', left: 'var(--panel-pad)', bottom: 'var(--panel-pad)',
                right: 'var(--panel-pad)', zIndex: 5, pointerEvents: 'none',
              }}
            >
              <div className="haru-memory-legend">
                {legend.map((entry) => {
                  const active = entry.id === 'cycle' ? cyclesOnly : isolate?.kind === 'language' && isolate.language === entry.id;
                  const onClick = entry.id === 'cycle' ? toggleCycles : () => toggleLanguage(entry.id);
                  return (
                    <button
                      key={entry.id}
                      onClick={onClick}
                      title={entry.id === 'cycle' ? 'Show only what takes part in a cycle' : `Show only ${entry.label.replace(/\s*\(\d+\)$/, '')}`}
                      aria-pressed={active}
                      className="haru-memory-legend-btn"
                    >
                      <span
                        className="haru-memory-legend-swatch"
                        style={{
                          width: entry.shape === 'edge' ? 12 : 7, height: entry.shape === 'edge' ? 2 : 7, borderRadius: entry.shape === 'edge' ? 1 : '50%',
                          background: entry.color,
                        }}
                      />
                      {entry.label}
                    </button>
                  );
                })}
              </div>
              {counts}
            </div>
          )}
        </div>

        {/* -- inspector ------------------------------------------------------- */}
        <AnimatePresence>
          {focused && (
            <motion.div
              key="inspector"
              initial={sheetInspector ? { y: 260, opacity: 0 } : { x: 300, opacity: 0 }}
              animate={sheetInspector ? { y: 0, opacity: 1 } : { x: 0, opacity: 1 }}
              exit={sheetInspector ? { y: 260, opacity: 0 } : { x: 300, opacity: 0 }}
              transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
              className="haru-memory-inspector"
              style={{
                ...(sheetInspector
                  ? {
                      position: 'absolute' as const,
                      left: 0,
                      right: 0,
                      bottom: 0,
                      height: '52%',
                      zIndex: 12,
                      borderRadius: 'var(--row-radius) var(--row-radius) 0 0',
                    }
                  : { width: 300, flexShrink: 0, alignSelf: 'stretch' }),
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                <span className="haru-section" style={{ padding: 0, height: 'auto', minHeight: 0 }}>
                  <span className="haru-section-title" style={{ display: 'flex', alignItems: 'center', gap: 'var(--row-gap)' }}>
                    <PhosphorIcon icon={CodeIcon} size={12} />
                    {focused.node_type}
                  </span>
                </span>
                <button onClick={() => controllerRef.current?.focus(null)} aria-label="Close inspector" className="haru-memory-icon-btn">
                  <PhosphorIcon icon={Cancel01Icon} size={13} />
                </button>
              </div>

              <div className="haru-memory-heading-title">{focused.label}</div>
              {focused.file && (
                <div className="haru-memory-card-meta" style={{ wordBreak: 'break-all', whiteSpace: 'normal' }}>
                  {focused.file}
                </div>
              )}

              <div className="haru-memory-facts">
                <Fact label="degree" value={String(degree.get(focused.id) ?? 0)} />
                {isInCycle(focused) && <Fact label="in a cycle" value="yes" tone="var(--error)" />}
                <Fact label="id" value={focused.id} />
              </div>

              {notesEnabled && (
                <section className="haru-gn" aria-label="Graph notes">
                  <div className="haru-gn-head">
                    <span className="haru-gn-title">
                      <PhosphorIcon icon={MessageAdd01Icon} size={11} strokeWidth={1.8} />
                      notes
                      {focusedNotes.length > 0 && <span className="haru-gn-count">{focusedNotes.length}</span>}
                    </span>
                    {focused.file && onOpenFile && (
                      <button
                        type="button"
                        className="haru-gn-link"
                        title={`Open ${focused.file} in the IDE`}
                        onClick={() => onOpenFile(focused.file!, focused.line)}
                      >
                        open file
                      </button>
                    )}
                    <button
                      type="button"
                      className="haru-gn-add"
                      aria-expanded={noteDraftOpen}
                      onClick={() => {
                        setNoteDraftOpen((open) => !open);
                        setNoteError(null);
                      }}
                    >
                      {noteDraftOpen ? 'Close' : 'Add'}
                    </button>
                  </div>

                  {noteDraftOpen && (
                    <div className="haru-gn-compose">
                      <div className="haru-gn-kinds" role="group" aria-label="Note kind">
                        {GRAPH_NOTE_KINDS.map((kind) => (
                          <button
                            key={kind.id}
                            type="button"
                            data-active={noteKind === kind.id}
                            data-kind={kind.id}
                            onClick={() => setNoteKind(kind.id)}
                          >
                            {kind.label}
                          </button>
                        ))}
                      </div>
                      <textarea
                        className="haru-gn-input"
                        value={noteBody}
                        onChange={(event) => setNoteBody(event.target.value)}
                        onKeyDown={(event) => {
                          if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
                            event.preventDefault();
                            void submitNote();
                          }
                        }}
                        placeholder="What breaks here? What are we planning?"
                        rows={3}
                        maxLength={4000}
                        aria-label="Graph note"
                      />
                      <div className="haru-gn-compose-actions">
                        <span className="haru-gn-hint">The agent reads these with vanta graph_notes</span>
                        <button
                          type="button"
                          className="haru-gn-send"
                          disabled={!noteBody.trim() || noteSaving}
                          onClick={() => void submitNote()}
                        >
                          {noteSaving ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={MessageAdd01Icon} size={11} />}
                          Pin
                        </button>
                      </div>
                    </div>
                  )}

                  {noteError && <div className="haru-gn-error">{noteError}</div>}

                  {focusedNotes.length === 0 && !noteDraftOpen ? (
                    <p className="haru-gn-empty">No notes on this node yet.</p>
                  ) : (
                    <ul className="haru-gn-list">
                      {focusedNotes.map((note) => (
                        <li key={note.id} className="haru-gn-note" data-status={note.status} data-kind={note.kind}>
                          <div className="haru-gn-note-head">
                            <span className="haru-gn-author" data-author={note.author}>
                              {note.author === 'agent' ? 'Agent' : 'You'}
                            </span>
                            <span className="haru-gn-kind">{note.kind}</span>
                            {note.status === 'resolved' && <span className="haru-gn-resolved">resolved</span>}
                            <span className="haru-gn-spacer" />
                            {onAskAgent && (
                              <button
                                type="button"
                                className="haru-gn-icon"
                                title="Send this note to the agent"
                                aria-label={`Send note ${note.id} to the agent`}
                                onClick={() => onAskAgent(note)}
                              >
                                <PhosphorIcon icon={SentIcon} size={11} />
                              </button>
                            )}
                          </div>
                          <p className="haru-gn-body">{note.body}</p>
                          <div className="haru-gn-note-actions">
                            <span className="haru-gn-age" title={new Date(note.updated_ms).toLocaleString()}>
                              {new Date(note.updated_ms).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })}
                            </span>
                            {onSetNoteStatus && (
                              <button
                                type="button"
                                onClick={() => void changeNoteStatus(note, note.status === 'open' ? 'resolved' : 'open')}
                              >
                                <PhosphorIcon
                                  icon={note.status === 'open' ? CheckmarkCircle02Icon : RefreshIcon}
                                  size={10}
                                />
                                {note.status === 'open' ? 'Resolve' : 'Reopen'}
                              </button>
                            )}
                            {onDeleteNote && (
                              <button
                                type="button"
                                className="haru-gn-danger"
                                aria-label={`Delete note ${note.id}`}
                                title="Delete this note"
                                onClick={() => void removeNote(note)}
                              >
                                <PhosphorIcon icon={Delete02Icon} size={10} />
                              </button>
                            )}
                          </div>
                        </li>
                      ))}
                    </ul>
                  )}
                </section>
              )}

              <div className="haru-section" style={{ padding: 0 }}>
                <span className="haru-section-title">connections ({focusedEdges.length})</span>
              </div>
              <div className="haru-memory-scroll-list" style={{ paddingLeft: 0, paddingRight: 0 }}>
                {focusedEdges.length === 0 ? (
                  <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-faint)', fontFamily: 'var(--font-sans)' }}>No indexed direct relationships.</span>
                ) : (
                  shownFocusedEdges.map(({ edge, outgoing, other }) => (
                    /* A connection is a row: `--row-h`, the shared hover wash, and a
                       pointer when there is something to focus. The direction is
                       spelled rather than arrowed - the glyphs this used were lost
                       to an encoding round-trip and rendered as two identical
                       question marks, which is worse than no direction at all. */
                    <div
                      key={edgeKey(edge)}
                      onClick={() => {
                        if (!other) return;
                        setEdgeFocus(null);
                        controllerRef.current?.focus(other.id);
                      }}
                      role={other ? 'button' : undefined}
                      className="haru-memory-conn"
                      data-clickable={Boolean(other)}
                      title={other?.label ?? 'This end is not loaded'}
                    >
                      <span>{outgoing ? 'out' : 'in'}</span>
                      <span>{edge.kind}</span>
                      <span className="haru-row-label" style={{ fontFamily: 'var(--font-sans)', fontSize: 'var(--font-2xs)', color: 'var(--text-main)' }}>
                        {other?.label ?? 'not loaded'}
                      </span>
                      {edge.in_cycle && <PhosphorIcon icon={Alert02Icon} size={11} color="var(--error)" />}
                    </div>
                  ))
                )}
                {shownFocusedEdges.length < focusedEdges.length ? (
                  <button
                    type="button"
                    className="haru-memory-tool-btn"
                    onClick={() => setEdgesExpanded(true)}
                  >
                    Show all {focusedEdges.length} relationships
                  </button>
                ) : null}
              </div>

              {/* A top highlight, not a border: §1 keeps the shell borderless and this is the
                  inspector's only divider. */}
              <div
                className="haru-memory-chips"
                style={{
                  paddingTop: 'var(--row-gap)',
                  boxShadow: '0 -0.5px 0 color-mix(in srgb, var(--text-main) 7%, transparent)',
                }}
              >
                <button
                  onClick={() => void controllerRef.current?.expand(focused.id)}
                  disabled={graph.expands[focused.id]?.status === 'loading'}
                  className="haru-memory-tool-btn"
                  style={{ flex: 1, color: 'var(--text-main)' }}
                >
                  {graph.expands[focused.id]?.status === 'loading' ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={NodeAddIcon} size={12} />}
                  Load neighbours
                </button>
                <button onClick={() => controllerRef.current?.collapse(focused.id)} className="haru-memory-tool-btn" style={{ color: 'var(--text-main)' }} title="Remove what this node brought in">
                  <PhosphorIcon icon={Unlink01Icon} size={12} />
                  Collapse
                </button>
              </div>
            </motion.div>
          )}
        </AnimatePresence>

        {/* A relationship's inspector. It is deliberately the same card as a
            node's, on the same side or sheet: selecting an edge is a change of
            subject, not a different surface. */}
        <AnimatePresence>
          {focusedEdge && !focused && (
            <motion.div
              key="edge-inspector"
              initial={sheetInspector ? { y: 260, opacity: 0 } : { x: 300, opacity: 0 }}
              animate={sheetInspector ? { y: 0, opacity: 1 } : { x: 0, opacity: 1 }}
              exit={sheetInspector ? { y: 260, opacity: 0 } : { x: 300, opacity: 0 }}
              transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
              className="haru-memory-inspector"
              data-testid="haru-graph-edge-inspector"
              style={{
                ...(sheetInspector
                  ? {
                      position: 'absolute' as const,
                      left: 0,
                      right: 0,
                      bottom: 0,
                      height: '52%',
                      zIndex: 12,
                      borderRadius: 'var(--row-radius) var(--row-radius) 0 0',
                    }
                  : { width: 300, flexShrink: 0, alignSelf: 'stretch' }),
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                <span className="haru-section" style={{ padding: 0, height: 'auto', minHeight: 0 }}>
                  <span className="haru-section-title" style={{ display: 'flex', alignItems: 'center', gap: 'var(--row-gap)' }}>
                    <PhosphorIcon icon={HierarchyIcon} size={12} />
                    relationship
                  </span>
                </span>
                <button onClick={() => setEdgeFocus(null)} aria-label="Close relationship inspector" className="haru-memory-icon-btn">
                  <PhosphorIcon icon={Cancel01Icon} size={13} />
                </button>
              </div>

              <div className="haru-memory-heading-title" style={{ lineHeight: 1.4 }}>
                {labelOfNode(focusedEdge.source)}
                <span style={{ color: 'var(--text-faint)', fontFamily: 'var(--font-mono)', fontSize: 'var(--font-2xs)', padding: '0 var(--row-gap)' }}>to</span>
                {labelOfNode(focusedEdge.target)}
              </div>

              <div className="haru-memory-facts">
                <Fact label="kind" value={focusedEdge.kind} />
                {focusedEdgeWeight !== null && <Fact label="weight" value={String(focusedEdgeWeight)} />}
                {focusedEdge.in_cycle && <Fact label="in a cycle" value="yes" tone="var(--error)" />}
                <Fact label="id" value={edgeFocus ?? ''} />
              </div>

              <div className="haru-memory-chips" style={{ paddingTop: 'var(--row-gap)' }}>
                <button
                  type="button"
                  className="haru-memory-tool-btn"
                  style={{ flex: 1, color: 'var(--text-main)' }}
                  onClick={() => focusEdgeEndpoint(focusedEdge.source)}
                >
                  <PhosphorIcon icon={CursorPointer01Icon} size={12} />
                  Source
                </button>
                <button
                  type="button"
                  className="haru-memory-tool-btn"
                  style={{ flex: 1, color: 'var(--text-main)' }}
                  onClick={() => focusEdgeEndpoint(focusedEdge.target)}
                >
                  <PhosphorIcon icon={CursorPointer01Icon} size={12} />
                  Target
                </button>
              </div>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </div>
  );
}

/**
 * The loaded nodes, by degree, with search on top.
 *
 * Rendered in one place in the component and *moved* between a fixed pane and
 * a drawer by the layout above, rather than rendered twice: two copies of the
 * same list would mean two sets of expand buttons with the same labels.
 */
function NodeList({
  query,
  onQueryChange,
  searching,
  onClearSearch,
  nodeCount,
  edgeCount,
  groupNote,
  rows,
  degree,
  focus,
  trail,
  expands,
  hasMore,
  shownCount,
  hiddenRows = 0,
  onLoadMore,
  onShowAll,
  onSelect,
  onCollapse,
  onExpand,
}: {
  query: string;
  onQueryChange: (next: string) => void;
  searching: boolean;
  onClearSearch: () => void;
  nodeCount: number;
  edgeCount: number;
  /** What the canvas is showing when it is not showing the loaded set. */
  groupNote: string | null;
  rows: GraphNode[];
  degree: Map<string, number>;
  focus: string | null;
  trail: { nodeId: string }[];
  expands: Record<string, { status: string }>;
  hasMore?: boolean;
  shownCount?: number;
  /** Rows the cap kept out of the list; rendered as a footer, never silently. */
  hiddenRows?: number;
  onLoadMore?: () => void;
  onShowAll?: () => void;
  onSelect: (id: string) => void;
  onCollapse: (id: string) => void;
  onExpand: (id: string) => void;
}) {
  return (
    <>
      <div className="haru-memory-graph-pane-head">
        <div className="haru-memory-search">
          <span className="haru-memory-search-icon">
            <PhosphorIcon icon={Search01Icon} size={12} />
          </span>
          <input
            type="text"
            value={query}
            onChange={(e) => onQueryChange(e.target.value)}
            placeholder="find files & symbols"
            aria-label="Search the project graph"
            className="haru-memory-search-input"
          />
          {searching && <Loader variant="dots" size={3} gap={2} />}
          {query && !searching && (
            <button onClick={onClearSearch} aria-label="Clear search" className="haru-memory-icon-btn">
              <PhosphorIcon icon={Cancel01Icon} size={12} />
            </button>
          )}
        </div>
        <div className="haru-memory-graph-counts">
          <span>{hasMore && typeof shownCount === 'number' ? `${shownCount}/${nodeCount} shown` : `${nodeCount} loaded`}</span>
          <span>{edgeCount} edges</span>
          {groupNote && <span data-tone="note">{groupNote}</span>}
        </div>
        {hasMore && onLoadMore && (
          <div className="haru-graph-lazy-bar">
            <button type="button" className="haru-memory-tool-btn" onClick={onLoadMore}>
              Load more
            </button>
            {onShowAll && (
              <button type="button" className="haru-memory-tool-btn" onClick={onShowAll}>
                Show all ({nodeCount})
              </button>
            )}
          </div>
        )}
      </div>

      <div className="haru-memory-scroll-list" style={{ paddingLeft: 'var(--row-pad-x)', paddingRight: 'var(--row-pad-x)', paddingBottom: 'var(--panel-pad)' }}>
        {rows.map((node) => {
          const isFocus = focus === node.id;
          const cluster = isClusterId(node.id);
          const members = memberCountOf(node);

          const pending = expands[node.id]?.status === 'loading';
          const cycle = isInCycle(node);
          return (
            /* `.haru-row` and `.haru-badge`: this is the same row a file in the
               file tree is, with the same height, the same hover wash and the same
               selection fill, and the edge/member count is the same count chip the
               folder badge is. Before this it was a hand-sized 6px-radius box with
               its own padding, which is why this list read as a different
               application from the tree two panels to its left. */
            <div
              key={node.id}
              onClick={() => onSelect(node.id)}
              onDoubleClick={() => (cluster ? undefined : onCollapse(node.id))}
              title={cluster ? `${node.label} — ${members} node${members === 1 ? '' : 's'}` : `${node.label} — double-click to collapse`}
              className={`haru-row${isFocus ? ' selected' : ''}`}
              role="button"
              tabIndex={0}
            >
              <span
                className="haru-row-icon"
                style={{
                  width: 6, height: 6, borderRadius: cluster ? 2 : '50%',
                  background: cluster ? 'var(--accent)' : cycle ? 'var(--error)' : 'var(--text-faint)',
                }}
              />
              <span className="haru-row-label" style={{ color: 'var(--text-main)' }}>
                {node.label}
              </span>
              {pending && <Loader variant="dots" size={3} gap={2} />}
              <span className="haru-badge">
                {cluster ? members : degree.get(node.id) ?? 0}
              </span>
              {cluster ? (
                <span className="haru-row-icon">
                  <PhosphorIcon icon={ViewIcon} size={12} />
                </span>
              ) : trail.some((f) => f.nodeId === node.id) ? (
                <button
                  onClick={(e) => {
                    e.stopPropagation();
                    onCollapse(node.id);
                  }}
                  aria-label={`Collapse ${node.label}`}
                  title="Collapse"
                  className="haru-memory-icon-btn"
                >
                  <PhosphorIcon icon={NodeRemoveIcon} size={12} />
                </button>
              ) : (
                <button
                  onClick={(e) => {
                    e.stopPropagation();
                    onExpand(node.id);
                  }}
                  aria-label={`Expand ${node.label}`}
                  title="Load its neighbours"
                  className="haru-memory-icon-btn"
                >
                  <PhosphorIcon icon={NodeAddIcon} size={12} />
                </button>
              )}
            </div>
          );
        })}
        {hiddenRows > 0 ? (
          <div className="haru-memory-card-meta" style={{ padding: 'var(--row-gap) var(--row-pad-x)' }}>
            {hiddenRows} more not listed - refine the search or use the canvas
          </div>
        ) : null}
      </div>
    </>
  );
}

/** A key/value chip. `.haru-memory-fact` is `--badge-h` on `--row-radius`, the
 *  shell's one chip size, so the three facts above a relationship list sit on
 *  the same rhythm as the badges in the node list beside them. */
function Fact({ label, value, tone }: { label: string; value: string; tone?: string }) {
  return (
    <span className="haru-memory-fact">
      {label}
      <span style={{ color: tone ?? 'var(--text-main)' }}>{value}</span>
    </span>
  );
}

/**
 * Three empty states that mean three different things, each with its own
 * sentence and its own single action. Rendering them all as "no data" is what
 * made the previous failure impossible to see.
 */
function EmptyOverlay({
  state,
  indexing,
  indexPhase,
  orphans,
  onReindex,
  onRetry,
  onClearSearch,
  onPick,
}: {
  state: GraphEmptyState;
  indexing: boolean;
  indexPhase: string;
  /**
   * The isolated nodes, listed by name so the canvas has nothing to draw.
   * Empty whenever the node list is already showing them: two lists of the same
   * four names is one more way to be unsure which one a tap will hit.
   */
  orphans: { id: string; label: string }[];
  onReindex: () => void;
  onRetry: () => void;
  onClearSearch: () => void;
  onPick: (id: string) => void;
}) {
  if (state.kind === 'content') return null;

  const body: { icon: typeof HierarchyIcon; title: string; detail: string; action: string; run: () => void } | null =
    state.kind === 'loading' || state.kind === 'indexing'
      ? null
      : state.kind === 'error'
        ? { icon: AlertCircleIcon, title: 'the graph could not be read', detail: state.error, action: 'Try again', run: onRetry }
        : state.kind === 'not-indexed'
          ? {
              icon: HierarchyIcon,
              title: "this project isn't indexed yet",
              detail: 'Run the indexer to build the file, symbol and community graph.',
              action: indexing ? 'Indexing…' : 'Re-index now',
              run: onReindex,
            }
          : state.kind === 'no-connections'
            ? {
                icon: Unlink01Icon,
                title: 'no connections found',
                detail: `${state.nodeCount} node${state.nodeCount === 1 ? '' : 's'} came back with no edges between them. The index has the nodes but no relationships — open one to load its neighbours, or rebuild the index.`,
                action: 'Re-index now',
                run: onReindex,
              }
            : {
                icon: SearchFocusIcon,
                title: `nothing matches “${state.query}”`,
                detail: 'The search runs against the whole project graph, so an empty result means no node, file or symbol carries that text.',
                action: 'Clear the search',
                run: onClearSearch,
              };

  return (
    /* `.haru-empty` is the shell's icon + sentence + action block (§5); a graph
       empty state only has to choose which sentence, not re-derive the geometry. */
    <div className="haru-empty" style={{ position: 'absolute', inset: 0, zIndex: 4, maxWidth: 340, margin: 'auto' }}>
        {body ? (
          <>
            <span className="haru-empty-icon">
              <PhosphorIcon icon={body.icon} size={20} strokeWidth={1.4} />
            </span>
            <span className="haru-memory-empty-lede">{body.title}</span>
            <span className="haru-empty-hint">{body.detail}</span>
            {/* The orphans, by name. Drawing them on the canvas would put them all
                at the origin with their labels on top of one another, which is
                the picture this state used to show. They are `.haru-row`s, so
                this list and the node list are one vocabulary. */}
            {orphans.length > 0 && (
              <div className="haru-memory-list" style={{ width: '100%', maxHeight: 148, overflowY: 'auto' }}>
                {orphans.map((node) => (
                  <div
                    key={node.id}
                    onClick={() => onPick(node.id)}
                    title={`${node.label} — load its neighbours`}
                    className="haru-row"
                    role="button"
                    tabIndex={0}
                  >
                    <span className="haru-row-icon">
                      <PhosphorIcon icon={NodeAddIcon} size={12} />
                    </span>
                    <span className="haru-row-label" style={{ color: 'var(--text-main)' }}>{node.label}</span>
                  </div>
                ))}
              </div>
            )}
            <button
              onClick={body.run}
              disabled={state.kind === 'not-indexed' && indexing}
              className="haru-memory-accent-btn"
              style={accentBtn}
            >
              {body.action}
            </button>
          </>
        ) : (
          <>
            <span style={{ display: 'flex', alignItems: 'center', gap: 'var(--row-gap)', fontSize: 'var(--font-md)', color: 'var(--text-muted)', fontFamily: 'var(--font-sans)' }}>
              <Loader variant="dots" size={3} gap={3} />
              {state.kind === 'indexing' ? 'indexing in progress' : 'loading the graph'}
            </span>
            <span className="haru-empty-hint">
              {state.kind === 'indexing'
                ? `the graph appears once symbols are indexed${indexPhase && indexPhase.toLowerCase() !== 'idle' ? ` — ${indexPhase.toLowerCase()}` : ''}`
                : 'asking for the top communities'}
            </span>
          </>
        )}
    </div>
  );
}
