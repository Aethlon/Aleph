import { create } from 'zustand';
import {
  analyzeUniverseImpact,
  deleteUniverseBookmark,
  fetchUniverseInspector,
  fetchUniverseRepoGraph,
  fetchUniverseSnapshot,
  saveUniverseBookmark,
  saveUniverseLayout,
  searchUniverse,
  traceUniversePath,
  triggerUniverseRepoIndex,
  type CameraBookmark,
  type SaveBookmarkInput,
  type UniverseEdge,
  type UniverseImpactResult,
  type UniverseInspectorDetail,
  type UniverseNode,
  type UniversePathTrace,
  type UniverseRepo,
  type UniverseSearchHit,
  type UniverseSnapshot,
} from '../../lib/api/vantaUniverse';
import type { VantaLayoutMode } from './forceAtlas2';
import { useAgentWindowStore } from '../agentStore';

export type VantaMainView = 'graph' | 'insights' | 'impact' | 'dependencies' | 'architecture';
export type VantaColorMode = 'repository' | 'module' | 'symbol';
export type VantaInspectorTab = 'overview' | 'structure' | 'activity';

export interface VantaCamera {
  x: number;
  y: number;
  zoom: number;
}

export interface VantaSelectionTarget {
  kind: 'repo' | 'module' | 'file' | 'symbol';
  repoId: string;
  repoPath: string;
  id: string;
  uid: string;
  label?: string;
}

export interface VantaEdgeFilters {
  calls: boolean;
  imports: boolean;
  references: boolean;
  uses: boolean;
  crossRepo: boolean;
}

interface VantaUniverseState {
  snapshot: UniverseSnapshot | null;
  repositories: UniverseRepo[];
  nodes: UniverseNode[];
  edges: UniverseEdge[];
  loading: boolean;
  refreshing: boolean;
  error: string | null;

  activeView: VantaMainView;
  layoutMode: VantaLayoutMode;
  colorMode: VantaColorMode;
  scopeRepoId: string | null;
  visibleRepoIds: Record<string, boolean>;
  expandedRepoIds: Record<string, boolean>;

  selectedTarget: VantaSelectionTarget | null;
  multiSelectedRepoIds: string[];
  hoveredNodeUid: string | null;
  inspectorDetail: UniverseInspectorDetail | null;
  inspectorLoading: boolean;
  inspectorTab: VantaInspectorTab;

  showEdges: boolean;
  curvedEdges: boolean;
  showModuleHulls: boolean;
  nodeDensity: number;
  edgeOpacity: number;
  edgeFilters: VantaEdgeFilters;

  searchOpen: boolean;
  searchQuery: string;
  searchHits: UniverseSearchHit[];
  searchLoading: boolean;

  pathSource: VantaSelectionTarget | null;
  pathTrace: UniversePathTrace | null;
  impactResult: UniverseImpactResult | null;

  camera: VantaCamera;
  cameraHistory: VantaCamera[];
  cameraHistoryIdx: number;
  bookmarks: CameraBookmark[];
  sidebarOpen: boolean;
  fullscreen: boolean;
  fpsEstimate: number;
  detailedReposLoaded: Record<string, boolean>;

  // Actions
  loadUniverse: (opts?: { refresh?: boolean; autoIndex?: boolean }) => Promise<void>;
  loadRepoHighDensity: (repoPath: string, moduleId?: string | null) => Promise<void>;
  triggerIndexRepo: (repoPath: string) => Promise<void>;
  setActiveView: (view: VantaMainView) => void;
  setLayoutMode: (mode: VantaLayoutMode) => void;
  setColorMode: (mode: VantaColorMode) => void;
  setScopeRepoId: (repoId: string | null) => void;
  toggleRepoVisibility: (repoId: string) => void;
  soloRepo: (repoId: string) => void;
  setAllReposVisible: (visible: boolean) => void;
  toggleRepoExpanded: (repoId: string) => void;
  setMultiSelectedRepoIds: (ids: string[]) => void;

  selectTarget: (target: VantaSelectionTarget | null) => Promise<void>;
  clearSelection: () => void;
  setHoveredNodeUid: (uid: string | null) => void;
  setInspectorTab: (tab: VantaInspectorTab) => void;

  setShowEdges: (show: boolean) => void;
  setCurvedEdges: (curved: boolean) => void;
  setShowModuleHulls: (show: boolean) => void;
  setNodeDensity: (density: number) => void;
  setEdgeOpacity: (opacity: number) => void;
  toggleEdgeFilter: (key: keyof VantaEdgeFilters) => void;

  setSearchOpen: (open: boolean) => void;
  runSearch: (query: string) => Promise<void>;

  setPathSource: (target: VantaSelectionTarget | null) => void;
  tracePathTo: (target: VantaSelectionTarget) => Promise<void>;
  clearPathTrace: () => void;
  runImpactAnalysis: (target: VantaSelectionTarget) => Promise<void>;
  clearImpactResult: () => void;

  setCamera: (camera: VantaCamera, recordHistory?: boolean) => void;
  goBackCamera: () => VantaCamera | null;
  goForwardCamera: () => VantaCamera | null;
  saveCurrentBookmark: (input: SaveBookmarkInput) => Promise<void>;
  removeBookmark: (id: string) => Promise<void>;
  persistRepoCenters: (centers: Array<{ repoId: string; x: number; y: number }>) => Promise<void>;

  setSidebarOpen: (open: boolean) => void;
  setFullscreen: (fs: boolean) => void;
  setFpsEstimate: (fps: number) => void;
}

/**
 * How long the universe survives after the window navigates away from Vanta.
 * Long enough that back/forward and an accidental click do not refetch a
 * multi-repo graph, short enough that a window left on another view does not
 * hold tens of thousands of nodes for the rest of its life.
 */
export const VANTA_RELEASE_GRACE_MS = 30_000;

/**
 * Drop the heavy graph data but keep the user's view preferences (camera,
 * filters, visibility, bookmarks). The next Vanta mount calls `loadUniverse`
 * and rebuilds the graph; nothing reads nodes/edges while the view is closed.
 */
export function releaseVantaGraphData(): void {
  const state = useVantaUniverseStore.getState();
  if (!state.snapshot && state.nodes.length === 0 && state.edges.length === 0) return;
  loadSeq += 1;
  useVantaUniverseStore.setState({
    snapshot: null,
    nodes: [],
    edges: [],
    inspectorDetail: null,
    inspectorLoading: false,
    pathTrace: null,
    impactResult: null,
    detailedReposLoaded: {},
    loading: false,
    refreshing: false,
  });
}

const DEFAULT_CAMERA: VantaCamera = { x: 0, y: 0, zoom: 0.42 };

/** Monotonic token for graph loads: a release or newer load wins over a slow response. */
let loadSeq = 0;

export const useVantaUniverseStore = create<VantaUniverseState>((set, get) => ({
  snapshot: null,
  repositories: [],
  nodes: [],
  edges: [],
  loading: false,
  refreshing: false,
  error: null,

  activeView: 'graph',
  layoutMode: 'organic',
  colorMode: 'repository',
  scopeRepoId: null,
  visibleRepoIds: {},
  expandedRepoIds: {},

  selectedTarget: null,
  multiSelectedRepoIds: [],
  hoveredNodeUid: null,
  inspectorDetail: null,
  inspectorLoading: false,
  inspectorTab: 'overview',

  showEdges: true,
  curvedEdges: true,
  showModuleHulls: true,
  nodeDensity: 1.0,
  edgeOpacity: 0.78,
  edgeFilters: {
    calls: true,
    imports: true,
    references: true,
    uses: true,
    crossRepo: true,
  },

  searchOpen: false,
  searchQuery: '',
  searchHits: [],
  searchLoading: false,

  pathSource: null,
  pathTrace: null,
  impactResult: null,

  camera: DEFAULT_CAMERA,
  cameraHistory: [DEFAULT_CAMERA],
  cameraHistoryIdx: 0,
  bookmarks: [],
  sidebarOpen: true,
  fullscreen: false,
  fpsEstimate: 60,
  detailedReposLoaded: {},

  loadUniverse: async (opts) => {
    const seq = ++loadSeq;
    const firstLoad = get().snapshot === null;
    set({ loading: firstLoad, refreshing: !firstLoad, error: null });
    try {
      const snap = await fetchUniverseSnapshot({
        autoIndex: opts?.autoIndex ?? true,
        refresh: opts?.refresh ?? false,
      });
      // A newer load (or a release after leaving the view) supersedes this one.
      if (seq !== loadSeq) return;
      const prevVis = get().visibleRepoIds;
      const nextVis: Record<string, boolean> = {};
      for (const r of snap.repositories) {
        nextVis[r.id] = prevVis[r.id] ?? true;
      }
      set({
        // Keep the light half of the snapshot (stats, cross-repo links, agent
        // activity, bookmarks) but not its copy of the graph arrays: nodes and
        // edges already live in their own state fields, and a high-density
        // drill replaces those - the snapshot would otherwise pin the original
        // arrays for the life of the window.
        snapshot: { ...snap, nodes: [], edges: [] },
        repositories: snap.repositories,
        nodes: snap.nodes,
        edges: snap.edges,
        bookmarks: snap.bookmarks,
        visibleRepoIds: nextVis,
        loading: false,
        refreshing: false,
        detailedReposLoaded: {},
      });
    } catch (err) {
      if (seq !== loadSeq) return;
      set({
        loading: false,
        refreshing: false,
        error: err instanceof Error ? err.message : String(err),
      });
    }
  },

  loadRepoHighDensity: async (repoPath, moduleId) => {
    const seq = loadSeq;
    try {
      const detail = await fetchUniverseRepoGraph({
        repoPath,
        moduleId: moduleId ?? null,
        maxNodes: 15000,
        maxEdges: 48000,
      });
      if (seq !== loadSeq) return;
      set((state) => {
        const otherNodes = state.nodes.filter((n) => n.repoId !== detail.repoId);
        const otherEdges = state.edges.filter(
          (e) => e.repoId !== detail.repoId || e.crossRepo,
        );
        return {
          nodes: [...otherNodes, ...detail.nodes],
          edges: [...otherEdges, ...detail.edges],
          detailedReposLoaded: { ...state.detailedReposLoaded, [detail.repoId]: true },
        };
      });
    } catch {
      // Non-fatal: keep base sampled graph if high-density drill fails
    }
  },

  triggerIndexRepo: async (repoPath) => {
    try {
      await triggerUniverseRepoIndex(repoPath);
      set((state) => ({
        repositories: state.repositories.map((r) =>
          r.path === repoPath ? { ...r, indexingStatus: 'indexing' } : r,
        ),
      }));
    } catch (err) {
      set({ error: err instanceof Error ? err.message : String(err) });
    }
  },

  setActiveView: (activeView) => set({ activeView }),
  setLayoutMode: (layoutMode) => set({ layoutMode }),
  setColorMode: (colorMode) => set({ colorMode }),
  setScopeRepoId: (scopeRepoId) => set({ scopeRepoId }),

  toggleRepoVisibility: (repoId) =>
    set((state) => ({
      visibleRepoIds: {
        ...state.visibleRepoIds,
        [repoId]: !(state.visibleRepoIds[repoId] ?? true),
      },
    })),

  soloRepo: (repoId) =>
    set((state) => {
      const nextVis: Record<string, boolean> = {};
      for (const r of state.repositories) {
        nextVis[r.id] = r.id === repoId;
      }
      return {
        scopeRepoId: null,
        visibleRepoIds: nextVis,
      };
    }),

  setAllReposVisible: (visible) =>
    set((state) => {
      const nextVis: Record<string, boolean> = {};
      for (const r of state.repositories) {
        nextVis[r.id] = visible;
      }
      return {
        scopeRepoId: null,
        visibleRepoIds: nextVis,
      };
    }),

  toggleRepoExpanded: (repoId) =>
    set((state) => ({
      expandedRepoIds: {
        ...state.expandedRepoIds,
        [repoId]: !state.expandedRepoIds[repoId],
      },
    })),

  setMultiSelectedRepoIds: (multiSelectedRepoIds) => set({ multiSelectedRepoIds }),

  selectTarget: async (target) => {
    if (!target) {
      set({ selectedTarget: null, inspectorDetail: null, inspectorLoading: false });
      return;
    }
    set({
      selectedTarget: target,
      inspectorLoading: true,
      inspectorTab: 'overview',
    });
    try {
      const detail = await fetchUniverseInspector({
        repoPath: target.repoPath,
        targetKind: target.kind,
        targetId: target.id,
      });
      if (get().selectedTarget?.uid === target.uid) {
        set({ inspectorDetail: detail, inspectorLoading: false });
      }
    } catch {
      if (get().selectedTarget?.uid === target.uid) {
        set({ inspectorLoading: false });
      }
    }
  },

  clearSelection: () =>
    set({
      selectedTarget: null,
      inspectorDetail: null,
      inspectorLoading: false,
      pathTrace: null,
      impactResult: null,
    }),

  setHoveredNodeUid: (hoveredNodeUid) => set({ hoveredNodeUid }),
  setInspectorTab: (inspectorTab) => set({ inspectorTab }),

  setShowEdges: (showEdges) => set({ showEdges }),
  setCurvedEdges: (curvedEdges) => set({ curvedEdges }),
  setShowModuleHulls: (showModuleHulls) => set({ showModuleHulls }),
  setNodeDensity: (nodeDensity) => set({ nodeDensity: Math.max(0.15, Math.min(1, nodeDensity)) }),
  setEdgeOpacity: (edgeOpacity) => set({ edgeOpacity: Math.max(0.1, Math.min(1, edgeOpacity)) }),
  toggleEdgeFilter: (key) =>
    set((state) => ({
      edgeFilters: { ...state.edgeFilters, [key]: !state.edgeFilters[key] },
    })),

  setSearchOpen: (searchOpen) => set({ searchOpen }),

  runSearch: async (query) => {
    set({ searchQuery: query });
    if (!query.trim()) {
      set({ searchHits: [], searchLoading: false });
      return;
    }
    set({ searchLoading: true });
    try {
      const scopeId = get().scopeRepoId;
      const scopeRepo = scopeId
        ? get().repositories.find((r) => r.id === scopeId)?.path ?? null
        : null;
      const hits = await searchUniverse({ query, repoPath: scopeRepo, limit: 35 });
      if (get().searchQuery === query) {
        set({ searchHits: hits, searchLoading: false });
      }
    } catch {
      set({ searchLoading: false });
    }
  },

  setPathSource: (pathSource) => set({ pathSource }),

  tracePathTo: async (target) => {
    const source = get().pathSource ?? get().selectedTarget;
    if (!source) {
      set({ pathSource: target });
      return;
    }
    try {
      const trace = await traceUniversePath({
        fromRepoId: source.repoId,
        fromId: source.id,
        toRepoId: target.repoId,
        toId: target.id,
      });
      set({ pathTrace: trace, pathSource: null });
    } catch (err) {
      set({
        pathSource: null,
        pathTrace: {
          found: false,
          crossRepo: source.repoId !== target.repoId,
          nodeUids: [],
          edges: [],
          summary: err instanceof Error ? err.message : String(err),
        },
      });
    }
  },

  clearPathTrace: () => set({ pathSource: null, pathTrace: null }),

  runImpactAnalysis: async (target) => {
    try {
      const impact = await analyzeUniverseImpact({
        repoPath: target.repoPath,
        targetId: target.id,
        depth: 2,
      });
      set({ impactResult: impact, activeView: 'impact' });
    } catch {
      // keep existing view state
    }
  },

  clearImpactResult: () => set({ impactResult: null }),

  setCamera: (camera, recordHistory = false) =>
    set((state) => {
      if (!recordHistory) return { camera };
      const trimmed = state.cameraHistory.slice(0, state.cameraHistoryIdx + 1);
      const last = trimmed[trimmed.length - 1];
      if (
        last &&
        Math.hypot(last.x - camera.x, last.y - camera.y) < 12 &&
        Math.abs(last.zoom - camera.zoom) < 0.04
      ) {
        return { camera };
      }
      const next = [...trimmed.slice(-24), camera];
      return {
        camera,
        cameraHistory: next,
        cameraHistoryIdx: next.length - 1,
      };
    }),

  goBackCamera: () => {
    const { cameraHistory, cameraHistoryIdx } = get();
    if (cameraHistoryIdx <= 0) return null;
    const nextIdx = cameraHistoryIdx - 1;
    const cam = cameraHistory[nextIdx];
    set({ camera: cam, cameraHistoryIdx: nextIdx });
    return cam;
  },

  goForwardCamera: () => {
    const { cameraHistory, cameraHistoryIdx } = get();
    if (cameraHistoryIdx >= cameraHistory.length - 1) return null;
    const nextIdx = cameraHistoryIdx + 1;
    const cam = cameraHistory[nextIdx];
    set({ camera: cam, cameraHistoryIdx: nextIdx });
    return cam;
  },

  saveCurrentBookmark: async (input) => {
    try {
      const list = await saveUniverseBookmark(input);
      set({ bookmarks: list });
    } catch {
      // ignore offline bookmark write failures
    }
  },

  removeBookmark: async (id) => {
    try {
      const list = await deleteUniverseBookmark(id);
      set({ bookmarks: list });
    } catch {
      // ignore
    }
  },

  persistRepoCenters: async (centers) => {
    if (centers.length === 0) return;
    try {
      await saveUniverseLayout(
        centers.map((c) => ({ repoId: c.repoId, x: c.x, y: c.y, pinned: false })),
      );
    } catch {
      // non-fatal persistence
    }
  },

  setSidebarOpen: (sidebarOpen) => set({ sidebarOpen }),
  setFullscreen: (fullscreen) => set({ fullscreen }),
  setFpsEstimate: (fpsEstimate) => set({ fpsEstimate }),
}));

// -- Surface-scoped retention ------------------------------------------------
// The universe is only rendered while the Vanta view is open. Once the window
// navigates somewhere else, keep it through a short grace period (back/forward
// must stay instant) and then drop the graph arrays. The view preferences stay,
// and VantaView reloads the graph on its next mount.
let releaseTimer: ReturnType<typeof setTimeout> | null = null;

if (typeof window !== 'undefined') {
  useAgentWindowStore.subscribe((state, previous) => {
    if (state.view === previous.view) return;
    if (state.view === 'vanta') {
      if (releaseTimer !== null) {
        clearTimeout(releaseTimer);
        releaseTimer = null;
      }
      return;
    }
    if (previous.view !== 'vanta' || releaseTimer !== null) return;
    releaseTimer = setTimeout(() => {
      releaseTimer = null;
      if (useAgentWindowStore.getState().view !== 'vanta') releaseVantaGraphData();
    }, VANTA_RELEASE_GRACE_MS);
  });
}
