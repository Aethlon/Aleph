import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type WheelEvent as ReactWheelEvent,
} from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  ArrowLeftIcon as ArrowLeft01Icon,
  ArrowRightIcon as ArrowRight01Icon,
  BookmarkSimpleIcon as Bookmark02Icon,
  CompassIcon as Compass01Icon,
  StackIcon as Layers01Icon,
} from '@phosphor-icons/react';
import type { UniverseRepo } from '../../lib/api/vantaUniverse';
import { getActiveSurface } from '../../lib/surface';
import {
  TwoLevelForceSimulation,
  type VantaLayoutMode,
} from './forceAtlas2';
import type { WorkerFrameMessage } from './layoutWorker';
import { SpatialQuadtree } from './quadtree';
import VantaMinimap from './VantaMinimap';
import { formatModuleLabel } from './grouping';
import {
  useVantaUniverseStore,
  type VantaCamera,
  type VantaColorMode,
  type VantaEdgeFilters,
} from './vantaStore';
import {
  VantaDualRenderer,
  type OverlayClusterInfo,
  type OverlayModuleInfo,
} from './webglRenderer';

export interface VantaCanvasProps {
  onCenterModuleRequest?: (repoId: string, moduleId: string) => void;
}

const MIN_ZOOM = 0.08;
const MAX_ZOOM = 6.0;

export default function VantaCanvas({ onCenterModuleRequest }: VantaCanvasProps) {
  const repositories = useVantaUniverseStore((s) => s.repositories);
  const snapshot = useVantaUniverseStore((s) => s.snapshot);
  const nodes = useVantaUniverseStore((s) => s.nodes);
  const edges = useVantaUniverseStore((s) => s.edges);
  const layoutMode = useVantaUniverseStore((s) => s.layoutMode);
  const colorMode = useVantaUniverseStore((s) => s.colorMode);
  const scopeRepoId = useVantaUniverseStore((s) => s.scopeRepoId);
  const visibleRepoIds = useVantaUniverseStore((s) => s.visibleRepoIds);
  const selectedTarget = useVantaUniverseStore((s) => s.selectedTarget);
  const multiSelectedRepoIds = useVantaUniverseStore((s) => s.multiSelectedRepoIds);
  const hoveredNodeUid = useVantaUniverseStore((s) => s.hoveredNodeUid);
  const showEdges = useVantaUniverseStore((s) => s.showEdges);
  const curvedEdges = useVantaUniverseStore((s) => s.curvedEdges);
  const showModuleHulls = useVantaUniverseStore((s) => s.showModuleHulls);
  const nodeDensity = useVantaUniverseStore((s) => s.nodeDensity);
  const edgeOpacity = useVantaUniverseStore((s) => s.edgeOpacity);
  const edgeFilters = useVantaUniverseStore((s) => s.edgeFilters);
  const pathTrace = useVantaUniverseStore((s) => s.pathTrace);
  const impactResult = useVantaUniverseStore((s) => s.impactResult);
  const storeCamera = useVantaUniverseStore((s) => s.camera);
  const cameraHistoryIdx = useVantaUniverseStore((s) => s.cameraHistoryIdx);
  const cameraHistory = useVantaUniverseStore((s) => s.cameraHistory);
  const bookmarks = useVantaUniverseStore((s) => s.bookmarks);
  const detailedReposLoaded = useVantaUniverseStore((s) => s.detailedReposLoaded);

  const selectTarget = useVantaUniverseStore((s) => s.selectTarget);
  const clearSelection = useVantaUniverseStore((s) => s.clearSelection);
  const setHoveredNodeUid = useVantaUniverseStore((s) => s.setHoveredNodeUid);
  const setCamera = useVantaUniverseStore((s) => s.setCamera);
  const goBackCamera = useVantaUniverseStore((s) => s.goBackCamera);
  const goForwardCamera = useVantaUniverseStore((s) => s.goForwardCamera);
  const persistRepoCenters = useVantaUniverseStore((s) => s.persistRepoCenters);
  const loadRepoHighDensity = useVantaUniverseStore((s) => s.loadRepoHighDensity);
  const setMultiSelectedRepoIds = useVantaUniverseStore((s) => s.setMultiSelectedRepoIds);
  const setLayoutMode = useVantaUniverseStore((s) => s.setLayoutMode);
  const setColorMode = useVantaUniverseStore((s) => s.setColorMode);
  const setShowEdges = useVantaUniverseStore((s) => s.setShowEdges);
  const setCurvedEdges = useVantaUniverseStore((s) => s.setCurvedEdges);
  const setShowModuleHulls = useVantaUniverseStore((s) => s.setShowModuleHulls);
  const setNodeDensity = useVantaUniverseStore((s) => s.setNodeDensity);
  const setEdgeOpacity = useVantaUniverseStore((s) => s.setEdgeOpacity);
  const toggleEdgeFilter = useVantaUniverseStore((s) => s.toggleEdgeFilter);
  const saveCurrentBookmark = useVantaUniverseStore((s) => s.saveCurrentBookmark);
  const removeBookmark = useVantaUniverseStore((s) => s.removeBookmark);
  const setFpsEstimate = useVantaUniverseStore((s) => s.setFpsEstimate);

  const containerRef = useRef<HTMLDivElement | null>(null);
  const glCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const hudCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const rendererRef = useRef<VantaDualRenderer | null>(null);

  const [viewport, setViewport] = useState({ width: 960, height: 640 });
  const [displayPopoverOpen, setDisplayPopoverOpen] = useState(false);
  const [bookmarkTitle, setBookmarkTitle] = useState('');
  const [minimapRevision, setMinimapRevision] = useState(0);

  // Simulation state in typed refs so frames render at 60 FPS without React churn
  const xsRef = useRef<Float32Array>(new Float32Array(0));
  const ysRef = useRef<Float32Array>(new Float32Array(0));
  const pickQuadtreeRef = useRef(new SpatialQuadtree());
  const clustersRef = useRef<OverlayClusterInfo[]>([]);
  const modulesRef = useRef<OverlayModuleInfo[]>([]);
  const generationRef = useRef(0);
  const workerRef = useRef<Worker | null>(null);
  const layoutPersistedGenRef = useRef(-1);

  const liveCameraRef = useRef<VantaCamera>({ ...storeCamera });
  const targetCameraRef = useRef<VantaCamera | null>(null);
  const dirtyRenderRef = useRef(true);
  const camCommitTimerRef = useRef<number | null>(null);
  const fittedOnceRef = useRef(false);

  // Vanta's WebGL palette is sampled from CSS variables, so a theme switch has
  // to refresh it explicitly; otherwise the canvas keeps the previous theme's
  // background and label colours until it is recreated.
  useEffect(() => {
    const refresh = () => {
      rendererRef.current?.refreshPalette();
      dirtyRenderRef.current = true;
    };
    const observer = new MutationObserver(refresh);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['class', 'style'],
    });
    window.addEventListener('haru-xw:theme-changed', refresh);
    return () => {
      observer.disconnect();
      window.removeEventListener('haru-xw:theme-changed', refresh);
    };
  }, []);

  const dragRef = useRef<{
    active: boolean;
    mode: 'pan' | 'marquee';
    startX: number;
    startY: number;
    camStartX: number;
    camStartY: number;
    moved: boolean;
    rect: { x0: number; y0: number; x1: number; y1: number } | null;
  }>({
    active: false,
    mode: 'pan',
    startX: 0,
    startY: 0,
    camStartX: 0,
    camStartY: 0,
    moved: false,
    rect: null,
  });

  const repoMap = useMemo(() => {
    const map = new Map<string, UniverseRepo>();
    for (const r of repositories) map.set(r.id, r);
    return map;
  }, [repositories]);

  const nodeIndexByUid = useMemo(() => {
    const map = new Map<string, number>();
    for (let i = 0; i < nodes.length; i++) map.set(nodes[i].uid, i);
    return map;
  }, [nodes]);

  const neighborIndices = useMemo(() => {
    const activeUid = hoveredNodeUid ?? (selectedTarget?.kind === 'symbol' ? selectedTarget.uid : null);
    const set = new Set<number>();
    if (!activeUid) return set;
    for (const e of edges) {
      if (e.source === activeUid) {
        const idx = nodeIndexByUid.get(e.target);
        if (idx !== undefined) set.add(idx);
      } else if (e.target === activeUid) {
        const idx = nodeIndexByUid.get(e.source);
        if (idx !== undefined) set.add(idx);
      }
    }
    return set;
  }, [edges, hoveredNodeUid, selectedTarget, nodeIndexByUid]);

  const pathUids = useMemo(
    () => new Set(pathTrace?.found ? pathTrace.nodeUids : []),
    [pathTrace],
  );
  const impactUids = useMemo(
    () => new Set(impactResult?.affectedNodeUids ?? []),
    [impactResult],
  );

  // Build tight Fit-All bounding box over visible nodes (fallback to clusters)
  const fitAllRepositories = useCallback(
    (specificRepoId?: string | null) => {
      const targetRepoSet = new Set<string>();
      for (const c of clustersRef.current) {
        if (specificRepoId) {
          if (c.repo.id === specificRepoId) targetRepoSet.add(c.repo.id);
        } else if (scopeRepoId) {
          if (c.repo.id === scopeRepoId) targetRepoSet.add(c.repo.id);
        } else if (visibleRepoIds[c.repo.id] !== false) {
          targetRepoSet.add(c.repo.id);
        }
      }
      if (targetRepoSet.size === 0) return;

      let minX = Infinity;
      let minY = Infinity;
      let maxX = -Infinity;
      let maxY = -Infinity;
      let nodeHits = 0;

      const xs = xsRef.current;
      const ys = ysRef.current;
      for (let i = 0; i < nodes.length && i < xs.length; i++) {
        const n = nodes[i];
        if (!targetRepoSet.has(n.repoId)) continue;
        const wx = xs[i];
        const wy = ys[i];
        if (!Number.isFinite(wx) || !Number.isFinite(wy)) continue;
        if (wx < minX) minX = wx;
        if (wx > maxX) maxX = wx;
        if (wy < minY) minY = wy;
        if (wy > maxY) maxY = wy;
        nodeHits++;
      }

      if (nodeHits < 2) {
        const clusters = clustersRef.current.filter((c) => targetRepoSet.has(c.repo.id));
        const populated =
          specificRepoId || scopeRepoId
            ? clusters
            : clusters.filter((c) => c.repo.totalNodes > 0);
        const list = populated.length > 0 ? populated : clusters;
        for (const c of list) {
          minX = Math.min(minX, c.x - c.radius);
          maxX = Math.max(maxX, c.x + c.radius);
          minY = Math.min(minY, c.y - c.radius);
          maxY = Math.max(maxY, c.y + c.radius);
        }
      } else {
        const pad = targetRepoSet.size === 1 ? 85 : 140;
        minX -= pad;
        maxX += pad;
        minY -= pad;
        maxY += pad;
      }

      if (!Number.isFinite(minX)) return;
      const cx = (minX + maxX) * 0.5;
      const cy = (minY + maxY) * 0.5;
      const spanW = Math.max(200, maxX - minX);
      const spanH = Math.max(200, maxY - minY);
      const maxZoom = targetRepoSet.size === 1 ? 2.1 : 1.6;
      const zoom = Math.max(
        MIN_ZOOM,
        Math.min(maxZoom, Math.min((viewport.width - 80) / spanW, (viewport.height - 80) / spanH)),
      );
      const next = { x: cx, y: cy, zoom };
      targetCameraRef.current = next;
      setCamera(next, true);
      dirtyRenderRef.current = true;
    },
    [nodes, scopeRepoId, visibleRepoIds, viewport.width, viewport.height, setCamera],
  );

  // Listen to explicit focus events dispatched by sidebar / search / inspector
  useEffect(() => {
    const handler = (event: Event) => {
      const detail = (event as CustomEvent<{
        type: 'fit' | 'repo' | 'module' | 'node';
        repoId?: string;
        moduleId?: string;
        uid?: string;
      }>).detail;
      if (!detail) return;
      if (detail.type === 'fit') {
        fitAllRepositories(null);
      } else if (detail.type === 'repo' && detail.repoId) {
        fitAllRepositories(detail.repoId);
      } else if (detail.type === 'module' && detail.repoId && detail.moduleId) {
        const mod = modulesRef.current.find(
          (m) => m.repoId === detail.repoId && m.moduleId === detail.moduleId,
        );
        if (mod) {
          const next = { x: mod.x, y: mod.y, zoom: 1.45 };
          targetCameraRef.current = next;
          setCamera(next, true);
          dirtyRenderRef.current = true;
        }
      } else if (detail.type === 'node' && detail.uid) {
        const idx = nodeIndexByUid.get(detail.uid);
        if (idx !== undefined && idx < xsRef.current.length) {
          const next = { x: xsRef.current[idx], y: ysRef.current[idx], zoom: 2.35 };
          targetCameraRef.current = next;
          setCamera(next, true);
          dirtyRenderRef.current = true;
        }
      }
    };
    window.addEventListener('vanta:camera-focus', handler);
    return () => window.removeEventListener('vanta:camera-focus', handler);
  }, [fitAllRepositories, nodeIndexByUid, setCamera]);

  // Keep renderer initialized & resize observer active
  useEffect(() => {
    const el = containerRef.current;
    const glCanvas = glCanvasRef.current;
    const hudCanvas = hudCanvasRef.current;
    if (!el || !glCanvas || !hudCanvas) return;

    if (!rendererRef.current) {
      rendererRef.current = new VantaDualRenderer(glCanvas, hudCanvas);
    }

    const updateSize = () => {
      const rect = el.getBoundingClientRect();
      if (rect.width <= 10 || rect.height <= 10) return;
      const width = Math.floor(rect.width);
      const height = Math.floor(rect.height);
      dirtyRenderRef.current = true;
      // Same size is the common case for a ResizeObserver tick (padding,
      // scrollbar, sibling reflow): keep the previous object so React bails
      // out instead of re-rendering the canvas in a measure/render loop.
      setViewport((previous) =>
        previous.width === width && previous.height === height ? previous : { width, height },
      );
    };
    updateSize();

    if (typeof ResizeObserver !== 'undefined') {
      const ro = new ResizeObserver(updateSize);
      ro.observe(el);
      return () => ro.disconnect();
    }
  }, []);

  // Apply worker physics frame -> update refs & quadtree
  const applyLayoutFrame = useCallback(
    (msg: WorkerFrameMessage) => {
      if (msg.generation !== generationRef.current) return;
      xsRef.current = msg.xs;
      ysRef.current = msg.ys;

      const ones = new Float32Array(msg.xs.length);
      ones.fill(1);
      pickQuadtreeRef.current.build(msg.xs, msg.ys, ones);

      const newClusters: OverlayClusterInfo[] = [];
      for (const c of msg.repoCenters) {
        const repo = repoMap.get(c.repoId);
        if (repo) {
          newClusters.push({ repo, x: c.x, y: c.y, radius: c.radius });
        }
      }
      clustersRef.current = newClusters;

      const newModules: OverlayModuleInfo[] = [];
      for (const mc of msg.moduleCentroids) {
        const repo = repoMap.get(mc.repoId);
        const mod = repo?.modules.find((m) => m.id === mc.moduleId);
        newModules.push({
          repoId: mc.repoId,
          moduleId: mc.moduleId,
          label: formatModuleLabel(mc.moduleId, mod?.label),
          x: mc.x,
          y: mc.y,
        });
      }
      modulesRef.current = newModules;
      dirtyRenderRef.current = true;
      setMinimapRevision((r) => (r + 1) % 10000);

      if (!fittedOnceRef.current && newClusters.length > 0) {
        fittedOnceRef.current = true;
        window.setTimeout(() => fitAllRepositories(null), 16);
      }

      if (msg.settled && layoutPersistedGenRef.current !== msg.generation) {
        layoutPersistedGenRef.current = msg.generation;
        const unsaved = msg.repoCenters.map((c) => ({ repoId: c.repoId, x: c.x, y: c.y }));
        void persistRepoCenters(unsaved);
      }
    },
    [repoMap, fitAllRepositories, persistRepoCenters],
  );

  const layoutModeRef = useRef(layoutMode);
  const selectedUidRef = useRef(selectedTarget?.uid ?? null);
  useEffect(() => {
    layoutModeRef.current = layoutMode;
    selectedUidRef.current = selectedTarget?.uid ?? null;
  }, [layoutMode, selectedTarget?.uid]);

  // Boot / feed physics worker whenever graph data changes
  useEffect(() => {
    if (repositories.length === 0) return;

    generationRef.current += 1;
    const gen = generationRef.current;

    // Always apply an immediate initial layout synchronously so Frame 0 never sits blank
    const fallbackSim = new TwoLevelForceSimulation();
    fallbackSim.load({
      repositories,
      nodes,
      edges,
      crossRepoDependencies: snapshot?.crossRepoDependencies ?? [],
      mode: layoutModeRef.current,
      focusNodeUid: selectedUidRef.current,
    });
    const initial = fallbackSim.step(8);
    applyLayoutFrame({
      type: 'frame',
      generation: gen,
      xs: new Float32Array(initial.xs),
      ys: new Float32Array(initial.ys),
      repoCenters: initial.repoCenters,
      moduleCentroids: initial.moduleCentroids,
      settled: initial.settled,
      iteration: initial.iteration,
    });

    if (typeof Worker !== 'undefined') {
      if (!workerRef.current) {
        try {
          workerRef.current = new Worker(new URL('./layoutWorker.ts', import.meta.url), {
            type: 'module',
          });
        } catch {
          workerRef.current = null;
        }
      }

      if (workerRef.current) {
        workerRef.current.onmessage = (event: MessageEvent<WorkerFrameMessage>) => {
          if (event.data?.type === 'frame') {
            applyLayoutFrame(event.data);
          }
        };
        workerRef.current.onerror = () => {
          workerRef.current?.terminate();
          workerRef.current = null;
        };
        workerRef.current.postMessage({
          type: 'init',
          generation: gen,
          repositories,
          nodes,
          edges,
          crossRepoDependencies: snapshot?.crossRepoDependencies ?? [],
          mode: layoutModeRef.current,
          focusNodeUid: selectedUidRef.current,
        });
      }
    }
  }, [repositories, nodes, edges, snapshot, applyLayoutFrame]);

  // Send lightweight mode change message to running worker
  const prevLayoutModeRef = useRef<VantaLayoutMode>(layoutMode);
  useEffect(() => {
    if (prevLayoutModeRef.current === layoutMode) return;
    prevLayoutModeRef.current = layoutMode;
    generationRef.current += 1;
    if (workerRef.current) {
      workerRef.current.postMessage({
        type: 'mode',
        generation: generationRef.current,
        mode: layoutMode,
        focusNodeUid: selectedTarget?.uid ?? null,
      });
    }
  }, [layoutMode, selectedTarget]);

  // Terminate worker cleanly on unmount
  useEffect(() => {
    return () => {
      if (workerRef.current) {
        workerRef.current.postMessage({ type: 'stop' });
        workerRef.current.terminate();
        workerRef.current = null;
      }
    };
  }, []);

  // Auto-refit camera & load high density when user isolates a repo or changes visible selection
  const visSig = useMemo(
    () =>
      `${scopeRepoId ?? 'all'}::${repositories
        .filter((r) => visibleRepoIds[r.id] !== false)
        .map((r) => r.id)
        .join(',')}`,
    [scopeRepoId, repositories, visibleRepoIds],
  );
  const prevVisSigRef = useRef<string>('');
  useEffect(() => {
    if (!fittedOnceRef.current || repositories.length === 0) return;
    if (prevVisSigRef.current === visSig) return;
    prevVisSigRef.current = visSig;

    const visibleList = scopeRepoId
      ? repositories.filter((r) => r.id === scopeRepoId)
      : repositories.filter((r) => visibleRepoIds[r.id] !== false);
    if (visibleList.length === 1 && !detailedReposLoaded[visibleList[0].id]) {
      void loadRepoHighDensity(visibleList[0].path);
    }
    const timer = window.setTimeout(() => fitAllRepositories(scopeRepoId), 140);
    return () => window.clearTimeout(timer);
  }, [visSig, repositories, scopeRepoId, visibleRepoIds, detailedReposLoaded, loadRepoHighDensity, fitAllRepositories]);

  // Re-render whenever UI filters/selection change
  useEffect(() => {
    dirtyRenderRef.current = true;
  }, [
    colorMode,
    scopeRepoId,
    visibleRepoIds,
    showEdges,
    curvedEdges,
    showModuleHulls,
    nodeDensity,
    edgeOpacity,
    edgeFilters,
    hoveredNodeUid,
    selectedTarget,
    multiSelectedRepoIds,
    neighborIndices,
    pathUids,
    impactUids,
    viewport,
  ]);

  // Sync programmatic storeCamera changes (bookmarks, history back/forward) to liveCameraRef
  useEffect(() => {
    const cur = liveCameraRef.current;
    if (
      Math.hypot(cur.x - storeCamera.x, cur.y - storeCamera.y) > 2 ||
      Math.abs(cur.zoom - storeCamera.zoom) > 0.01
    ) {
      if (!dragRef.current.active) {
        targetCameraRef.current = { ...storeCamera };
        dirtyRenderRef.current = true;
      }
    }
  }, [storeCamera]);

  // 60 FPS Render Loop with smooth camera easing
  useEffect(() => {
    let rafId = 0;
    let lastTime = performance.now();
    let frameCounter = 0;
    let fpsAccumulator = 0;

    const frame = (now: number) => {
      const dt = Math.min(0.05, Math.max(0.001, (now - lastTime) / 1000));
      lastTime = now;
      frameCounter += 1;
      fpsAccumulator += dt;
      if (fpsAccumulator >= 0.75) {
        setFpsEstimate(Math.min(120, Math.round(frameCounter / fpsAccumulator)));
        frameCounter = 0;
        fpsAccumulator = 0;
      }

      if (targetCameraRef.current) {
        const cur = liveCameraRef.current;
        const dst = targetCameraRef.current;
        const alpha = 1 - Math.exp(-16 * dt);
        cur.x += (dst.x - cur.x) * alpha;
        cur.y += (dst.y - cur.y) * alpha;
        cur.zoom += (dst.zoom - cur.zoom) * alpha;
        dirtyRenderRef.current = true;
        if (Math.hypot(dst.x - cur.x, dst.y - cur.y) < 0.35 && Math.abs(dst.zoom - cur.zoom) < 0.002) {
          cur.x = dst.x;
          cur.y = dst.y;
          cur.zoom = dst.zoom;
          targetCameraRef.current = null;
        }
      }

      if (dirtyRenderRef.current && rendererRef.current) {
        dirtyRenderRef.current = false;
        const dpr = Math.min(window.devicePixelRatio || 1, 2);
        const hoveredIdx = hoveredNodeUid ? (nodeIndexByUid.get(hoveredNodeUid) ?? -1) : -1;
        const selectedIdx =
          selectedTarget?.kind === 'symbol' ? (nodeIndexByUid.get(selectedTarget.uid) ?? -1) : -1;
        const selectedRepoId =
          selectedTarget?.kind === 'repo'
            ? selectedTarget.repoId
            : selectedTarget?.repoId ?? null;
        const selectedModuleUid =
          selectedTarget?.kind === 'module' ? selectedTarget.uid : null;

        rendererRef.current.render(
          {
            nodes,
            edges,
            xs: xsRef.current,
            ys: ysRef.current,
            nodeIndexByUid,
            repoMap,
            clusters: clustersRef.current,
            moduleCentroids: modulesRef.current,
            camera: liveCameraRef.current,
            colorMode,
            visibleRepoIds,
            scopeRepoId,
            showEdges,
            curvedEdges,
            showModuleHulls,
            nodeDensity,
            edgeOpacity,
            edgeFilters,
            hoveredIdx,
            selectedIdx,
            selectedRepoId,
            selectedModuleUid,
            neighborIndices,
            pathUids,
            impactUids,
            multiSelectedRepoIds: new Set(multiSelectedRepoIds),
            marqueeRect: dragRef.current.rect,
          },
          viewport.width,
          viewport.height,
          dpr,
        );
      }

      rafId = window.requestAnimationFrame(frame);
    };

    rafId = window.requestAnimationFrame(frame);
    return () => window.cancelAnimationFrame(rafId);
  }, [
    nodes,
    edges,
    nodeIndexByUid,
    repoMap,
    colorMode,
    visibleRepoIds,
    scopeRepoId,
    showEdges,
    curvedEdges,
    showModuleHulls,
    nodeDensity,
    edgeOpacity,
    edgeFilters,
    hoveredNodeUid,
    selectedTarget,
    neighborIndices,
    pathUids,
    impactUids,
    multiSelectedRepoIds,
    viewport.width,
    viewport.height,
    setFpsEstimate,
  ]);

  const scheduleCameraSync = useCallback(
    (record = false) => {
      if (camCommitTimerRef.current !== null) {
        window.clearTimeout(camCommitTimerRef.current);
      }
      camCommitTimerRef.current = window.setTimeout(() => {
        setCamera({ ...liveCameraRef.current }, record);
        setMinimapRevision((r) => (r + 1) % 10000);
      }, 80);
    },
    [setCamera],
  );

  const screenToWorld = useCallback(
    (sx: number, sy: number) => {
      const cam = liveCameraRef.current;
      return {
        x: (sx - viewport.width * 0.5) / cam.zoom + cam.x,
        y: (sy - viewport.height * 0.5) / cam.zoom + cam.y,
      };
    },
    [viewport.width, viewport.height],
  );

  const pickAtPoint = useCallback(
    (localX: number, localY: number) => {
      // 1. Check floating repository & module group pills first
      const pills = rendererRef.current?.lastClusterPills ?? [];
      for (const pill of pills) {
        if (
          localX >= pill.x &&
          localX <= pill.x + pill.w &&
          localY >= pill.y &&
          localY <= pill.y + pill.h
        ) {
          return { type: 'repo_pill' as const, repoId: pill.repoId };
        }
      }

      const modPills = rendererRef.current?.lastModulePills ?? [];
      for (const mp of modPills) {
        if (
          localX >= mp.x &&
          localX <= mp.x + mp.w &&
          localY >= mp.y &&
          localY <= mp.y + mp.h
        ) {
          return { type: 'module_pill' as const, ...mp };
        }
      }

      // 2. Spatial quadtree symbol node hit test
      const world = screenToWorld(localX, localY);
      const maxWorldRadius = Math.max(10, 18 / Math.max(0.08, liveCameraRef.current.zoom));
      const hit = pickQuadtreeRef.current.findNearest(
        world.x,
        world.y,
        maxWorldRadius,
        xsRef.current,
        ysRef.current,
        (idx) => {
          const n = nodes[idx];
          if (!n) return false;
          if (scopeRepoId && n.repoId !== scopeRepoId) return false;
          return visibleRepoIds[n.repoId] !== false;
        },
      );
      if (hit) {
        return { type: 'node' as const, node: nodes[hit.index], index: hit.index };
      }

      // 3. Nearest cluster envelope hit
      let nearestRepo: OverlayClusterInfo | null = null;
      let nearestDist = Infinity;
      for (const c of clustersRef.current) {
        if (scopeRepoId && c.repo.id !== scopeRepoId) continue;
        if (visibleRepoIds[c.repo.id] === false) continue;
        const d = Math.hypot(world.x - c.x, world.y - c.y);
        if (d <= c.radius * 1.15 && d < nearestDist) {
          nearestDist = d;
          nearestRepo = c;
        }
      }
      if (nearestRepo) {
        return { type: 'cluster_bg' as const, repo: nearestRepo.repo };
      }

      return null;
    },
    [nodes, scopeRepoId, visibleRepoIds, screenToWorld],
  );

  const handleWheel = useCallback(
    (e: ReactWheelEvent<HTMLDivElement>) => {
      e.preventDefault();
      const rect = e.currentTarget.getBoundingClientRect();
      const sx = e.clientX - rect.left;
      const sy = e.clientY - rect.top;

      targetCameraRef.current = null;
      const cam = liveCameraRef.current;
      const before = {
        x: (sx - viewport.width * 0.5) / cam.zoom + cam.x,
        y: (sy - viewport.height * 0.5) / cam.zoom + cam.y,
      };
      const factor = Math.exp(-e.deltaY * 0.0014);
      const nextZoom = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, cam.zoom * factor));
      cam.zoom = nextZoom;
      cam.x = before.x - (sx - viewport.width * 0.5) / nextZoom;
      cam.y = before.y - (sy - viewport.height * 0.5) / nextZoom;
      dirtyRenderRef.current = true;
      scheduleCameraSync(false);
    },
    [viewport.width, viewport.height, scheduleCameraSync],
  );

  const handlePointerDown = useCallback((e: ReactMouseEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const rect = e.currentTarget.getBoundingClientRect();
    const lx = e.clientX - rect.left;
    const ly = e.clientY - rect.top;
    targetCameraRef.current = null;
    dragRef.current = {
      active: true,
      mode: e.shiftKey ? 'marquee' : 'pan',
      startX: lx,
      startY: ly,
      camStartX: liveCameraRef.current.x,
      camStartY: liveCameraRef.current.y,
      moved: false,
      rect: e.shiftKey ? { x0: lx, y0: ly, x1: lx, y1: ly } : null,
    };
  }, []);

  const handlePointerMove = useCallback(
    (e: ReactMouseEvent<HTMLDivElement>) => {
      const rect = e.currentTarget.getBoundingClientRect();
      const lx = e.clientX - rect.left;
      const ly = e.clientY - rect.top;

      if (dragRef.current.active) {
        const dx = lx - dragRef.current.startX;
        const dy = ly - dragRef.current.startY;
        if (Math.hypot(dx, dy) > 3) {
          dragRef.current.moved = true;
        }
        if (dragRef.current.mode === 'marquee') {
          dragRef.current.rect = {
            x0: dragRef.current.startX,
            y0: dragRef.current.startY,
            x1: lx,
            y1: ly,
          };
          dirtyRenderRef.current = true;
        } else {
          const z = liveCameraRef.current.zoom;
          liveCameraRef.current.x = dragRef.current.camStartX - dx / z;
          liveCameraRef.current.y = dragRef.current.camStartY - dy / z;
          dirtyRenderRef.current = true;
        }
        return;
      }

      const pick = pickAtPoint(lx, ly);
      const nextHover = pick?.type === 'node' ? pick.node.uid : null;
      if (nextHover !== hoveredNodeUid) {
        setHoveredNodeUid(nextHover);
      }
    },
    [pickAtPoint, hoveredNodeUid, setHoveredNodeUid],
  );

  const handlePointerUp = useCallback(
    (e: ReactMouseEvent<HTMLDivElement>) => {
      if (!dragRef.current.active) return;
      const wasMoved = dragRef.current.moved;
      const dragMode = dragRef.current.mode;
      const mRect = dragRef.current.rect;
      dragRef.current.active = false;
      dragRef.current.rect = null;

      if (dragMode === 'marquee' && mRect && wasMoved) {
        const w0 = screenToWorld(Math.min(mRect.x0, mRect.x1), Math.min(mRect.y0, mRect.y1));
        const w1 = screenToWorld(Math.max(mRect.x0, mRect.x1), Math.max(mRect.y0, mRect.y1));
        const selectedRepos = new Set<string>();
        const hitNodes = pickQuadtreeRef.current.queryRect(w0.x, w0.y, w1.x, w1.y, xsRef.current, ysRef.current);
        for (const idx of hitNodes) {
          if (nodes[idx]) selectedRepos.add(nodes[idx].repoId);
        }
        setMultiSelectedRepoIds([...selectedRepos]);
        dirtyRenderRef.current = true;
        return;
      }

      if (wasMoved) {
        scheduleCameraSync(true);
        return;
      }

      const rect = e.currentTarget.getBoundingClientRect();
      const lx = e.clientX - rect.left;
      const ly = e.clientY - rect.top;
      const hit = pickAtPoint(lx, ly);

      if (!hit) {
        setMultiSelectedRepoIds([]);
        clearSelection();
        return;
      }

      if (hit.type === 'repo_pill') {
        const repo = repoMap.get(hit.repoId);
        if (repo) {
          void selectTarget({
            kind: 'repo',
            repoId: repo.id,
            repoPath: repo.path,
            id: repo.id,
            uid: repo.id,
            label: repo.name,
          });
        }
        return;
      }

      if (hit.type === 'module_pill') {
        const repo = repoMap.get(hit.repoId);
        if (repo) {
          void selectTarget({
            kind: 'module',
            repoId: repo.id,
            repoPath: repo.path,
            id: hit.moduleId,
            uid: hit.uid,
            label: hit.label,
          });
        }
        return;
      }

      if (hit.type === 'node') {
        void selectTarget({
          kind: 'symbol',
          repoId: hit.node.repoId,
          repoPath: hit.node.repoPath,
          id: hit.node.rawId,
          uid: hit.node.uid,
          label: hit.node.label,
        });
        return;
      }

      if (hit.type === 'cluster_bg') {
        void selectTarget({
          kind: 'repo',
          repoId: hit.repo.id,
          repoPath: hit.repo.path,
          id: hit.repo.id,
          uid: hit.repo.id,
          label: hit.repo.name,
        });
      }
    },
    [
      pickAtPoint,
      screenToWorld,
      nodes,
      repoMap,
      selectTarget,
      clearSelection,
      setMultiSelectedRepoIds,
      scheduleCameraSync,
    ],
  );

  const handleDoubleClick = useCallback(
    (e: ReactMouseEvent<HTMLDivElement>) => {
      const rect = e.currentTarget.getBoundingClientRect();
      const lx = e.clientX - rect.left;
      const ly = e.clientY - rect.top;
      const hit = pickAtPoint(lx, ly);
      if (!hit) {
        fitAllRepositories(null);
        return;
      }
      if (hit.type === 'repo_pill' || hit.type === 'cluster_bg') {
        const repoId = hit.type === 'repo_pill' ? hit.repoId : hit.repo.id;
        const repo = repoMap.get(repoId);
        fitAllRepositories(repoId);
        if (repo) {
          void loadRepoHighDensity(repo.path);
          void selectTarget({
            kind: 'repo',
            repoId: repo.id,
            repoPath: repo.path,
            id: repo.id,
            uid: repo.id,
            label: repo.name,
          });
        }
        return;
      }
      if (hit.type === 'module_pill') {
        const mod = modulesRef.current.find(
          (m) => m.repoId === hit.repoId && m.moduleId === hit.moduleId,
        );
        if (mod) {
          const next = { x: mod.x, y: mod.y, zoom: 1.35 };
          targetCameraRef.current = next;
          setCamera(next, true);
        }
        return;
      }
      if (hit.type === 'node') {
        const next = {
          x: xsRef.current[hit.index],
          y: ysRef.current[hit.index],
          zoom: Math.max(1.85, liveCameraRef.current.zoom * 1.6),
        };
        targetCameraRef.current = next;
        setCamera(next, true);
        void loadRepoHighDensity(hit.node.repoPath, hit.node.moduleId);
        onCenterModuleRequest?.(hit.node.repoId, hit.node.moduleId);
      }
    },
    [pickAtPoint, fitAllRepositories, repoMap, loadRepoHighDensity, selectTarget, setCamera, onCenterModuleRequest],
  );

  // Keyboard navigation
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      // Both surfaces stay mounted; a hidden Vanta canvas must not zoom or
      // clear selection while the IDE has the keyboard.
      if (getActiveSurface() !== 'agent') return;
      if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) return;
      if (e.key === 'Escape') {
        setDisplayPopoverOpen(false);
        clearSelection();
      } else if (e.key === '=' || e.key === '+') {
        const next = { ...liveCameraRef.current, zoom: Math.min(MAX_ZOOM, liveCameraRef.current.zoom * 1.25) };
        targetCameraRef.current = next;
        setCamera(next, true);
      } else if (e.key === '-') {
        const next = { ...liveCameraRef.current, zoom: Math.max(MIN_ZOOM, liveCameraRef.current.zoom * 0.8) };
        targetCameraRef.current = next;
        setCamera(next, true);
      } else if (e.key === '0') {
        fitAllRepositories(null);
      } else if (e.key.startsWith('Arrow')) {
        const step = 120 / liveCameraRef.current.zoom;
        const cur = liveCameraRef.current;
        const dx = e.key === 'ArrowRight' ? step : e.key === 'ArrowLeft' ? -step : 0;
        const dy = e.key === 'ArrowDown' ? step : e.key === 'ArrowUp' ? -step : 0;
        targetCameraRef.current = { ...cur, x: cur.x + dx, y: cur.y + dy };
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [clearSelection, fitAllRepositories, setCamera]);

  const zoomStep = (multiplier: number) => {
    const cur = liveCameraRef.current;
    const next = {
      x: cur.x,
      y: cur.y,
      zoom: Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, cur.zoom * multiplier)),
    };
    targetCameraRef.current = next;
    setCamera(next, true);
  };

  void minimapRevision;

  return (
    <div
      ref={containerRef}
      className="vanta-canvas-stage"
      onWheel={handleWheel}
      onMouseDown={handlePointerDown}
      onMouseMove={handlePointerMove}
      onMouseUp={handlePointerUp}
      onDoubleClick={handleDoubleClick}
      data-testid="vanta-universe-canvas"
    >
      <canvas ref={glCanvasRef} className="vanta-gl-layer" />
      <canvas ref={hudCanvasRef} className="vanta-hud-layer" />

      {/* Floating Canvas Toolbar (top-left: navigation + logical grouping modes + toggles) */}
      <div className="vanta-canvas-toolbar" onMouseDown={(e) => e.stopPropagation()}>
        <div className="vanta-history-controls" role="group" aria-label="Camera navigation">
          <button
            type="button"
            className="vanta-ctrl-btn"
            disabled={cameraHistoryIdx <= 0}
            onClick={() => {
              const prev = goBackCamera();
              if (prev) targetCameraRef.current = { ...prev };
            }}
            title="Previous camera view"
            aria-label="Previous camera view"
          >
            <PhosphorIcon icon={ArrowLeft01Icon} size={13} />
          </button>
          <button
            type="button"
            className="vanta-ctrl-btn"
            disabled={cameraHistoryIdx >= cameraHistory.length - 1}
            onClick={() => {
              const next = goForwardCamera();
              if (next) targetCameraRef.current = { ...next };
            }}
            title="Next camera view"
            aria-label="Next camera view"
          >
            <PhosphorIcon icon={ArrowRight01Icon} size={13} />
          </button>
          <button
            type="button"
            className="vanta-ctrl-btn"
            onClick={() => fitAllRepositories(null)}
            title="Fit visible graph to screen (0)"
            aria-label="Fit visible graph"
          >
            <PhosphorIcon icon={Compass01Icon} size={13} />
          </button>
        </div>

        <div className="vanta-quick-group-pills" role="group" aria-label="Logical grouping mode">
          {(
            [
              ['organic', 'Organic'],
              ['community', 'Modules'],
              ['dependency', 'Flow'],
            ] as Array<[VantaLayoutMode, string]>
          ).map(([modeKey, label]) => (
            <button
              key={modeKey}
              type="button"
              className={`vanta-quick-pill ${layoutMode === modeKey ? 'is-active' : ''}`}
              onClick={() => setLayoutMode(modeKey)}
            >
              {label}
            </button>
          ))}
        </div>

        <div className="vanta-quick-toggles" role="group" aria-label="Visual layers">
          <button
            type="button"
            className={`vanta-quick-pill ${showModuleHulls ? 'is-active' : ''}`}
            onClick={() => setShowModuleHulls(!showModuleHulls)}
            title="Toggle logical module boundary hulls"
          >
            Groups
          </button>
          <button
            type="button"
            className={`vanta-quick-pill ${showEdges ? 'is-active' : ''}`}
            onClick={() => setShowEdges(!showEdges)}
            title="Toggle dependency edges"
          >
            Edges
          </button>
        </div>
      </div>

      {/* Subtle Bottom-Left Legend / Quick Hint */}
      <div className="vanta-canvas-legend" aria-hidden="true">
        <span className="vanta-legend-dot" />
        <span>
          {colorMode === 'repository'
            ? 'Color: Repository'
            : colorMode === 'module'
              ? 'Color: Module'
              : 'Color: Symbol kind'}
        </span>
        <span className="vanta-legend-sep">·</span>
        <span>
          {repositories.filter((r) => visibleRepoIds[r.id] !== false).length} visible
        </span>
        <span className="vanta-legend-sep">·</span>
        <span>Click group or symbol to inspect</span>
      </div>

      {/* Bottom-right Floating Controls + Interactive Minimap */}
      <div className="vanta-bottom-right-dock" onMouseDown={(e) => e.stopPropagation()}>
        <div className="vanta-float-controls">
          <button
            type="button"
            className="vanta-float-btn"
            onClick={() => fitAllRepositories(null)}
            title="Fit all repositories (0)"
            aria-label="Fit all repositories"
          >
            <PhosphorIcon icon={Compass01Icon} size={14} />
          </button>
          <button
            type="button"
            className="vanta-float-btn"
            onClick={() => zoomStep(1.3)}
            title="Zoom in (+)"
            aria-label="Zoom in"
          >
            <PhosphorIcon icon={Add01Icon} size={14} />
          </button>
          <button
            type="button"
            className="vanta-float-btn"
            onClick={() => zoomStep(0.76)}
            title="Zoom out (-)"
            aria-label="Zoom out"
          >
            <span className="vanta-minus-glyph" aria-hidden="true" />
          </button>
          <button
            type="button"
            className={`vanta-float-btn ${displayPopoverOpen ? 'is-active' : ''}`}
            onClick={() => setDisplayPopoverOpen((v) => !v)}
            title="Graph layers, coloring, and bookmarks"
            aria-label="Graph display settings"
          >
            <PhosphorIcon icon={Layers01Icon} size={14} />
          </button>
        </div>

        <VantaMinimap
          nodes={nodes}
          xs={xsRef.current}
          ys={ysRef.current}
          repoMap={repoMap}
          clusters={clustersRef.current}
          visibleRepoIds={visibleRepoIds}
          scopeRepoId={scopeRepoId}
          camera={liveCameraRef.current}
          viewportWidth={viewport.width}
          viewportHeight={viewport.height}
          onNavigate={(wx, wy) => {
            const next = { x: wx, y: wy, zoom: liveCameraRef.current.zoom };
            targetCameraRef.current = next;
            dirtyRenderRef.current = true;
            scheduleCameraSync(false);
          }}
        />
      </div>

      {/* Display / Filter / Bookmarks Popover */}
      {displayPopoverOpen && (
        <div
          className="vanta-display-popover"
          onMouseDown={(e) => e.stopPropagation()}
          role="dialog"
          aria-label="Graph display controls"
        >
          <div className="vanta-pop-section">
            <span className="vanta-pop-title">Color encoding</span>
            <div className="vanta-seg-row">
              {(['repository', 'module', 'symbol'] as VantaColorMode[]).map((cm) => (
                <button
                  key={cm}
                  type="button"
                  className={`vanta-seg-btn ${colorMode === cm ? 'is-active' : ''}`}
                  onClick={() => setColorMode(cm)}
                >
                  {cm}
                </button>
              ))}
            </div>
          </div>

          <div className="vanta-pop-section">
            <span className="vanta-pop-title">Edges &amp; Density</span>
            <label className="vanta-check-row">
              <input
                type="checkbox"
                checked={showModuleHulls}
                onChange={(e) => setShowModuleHulls(e.target.checked)}
              />
              <span>Logical module hulls</span>
            </label>
            <label className="vanta-check-row">
              <input
                type="checkbox"
                checked={showEdges}
                onChange={(e) => setShowEdges(e.target.checked)}
              />
              <span>Show relationships</span>
            </label>
            <label className="vanta-check-row">
              <input
                type="checkbox"
                checked={curvedEdges}
                onChange={(e) => setCurvedEdges(e.target.checked)}
              />
              <span>Curved organic edges</span>
            </label>
            <label className="vanta-slider-row">
              <span>Node density</span>
              <input
                type="range"
                min={20}
                max={100}
                value={Math.round(nodeDensity * 100)}
                onChange={(e) => setNodeDensity(Number(e.target.value) / 100)}
              />
            </label>
            <label className="vanta-slider-row">
              <span>Edge opacity</span>
              <input
                type="range"
                min={10}
                max={100}
                value={Math.round(edgeOpacity * 100)}
                onChange={(e) => setEdgeOpacity(Number(e.target.value) / 100)}
              />
            </label>
          </div>

          <div className="vanta-pop-section">
            <span className="vanta-pop-title">Relationships</span>
            <div className="vanta-chip-grid">
              {(
                [
                  ['calls', 'Calls'],
                  ['imports', 'Imports'],
                  ['references', 'Refs'],
                  ['uses', 'Uses'],
                  ['crossRepo', 'Cross-repo'],
                ] as Array<[keyof VantaEdgeFilters, string]>
              ).map(([key, label]) => (
                <button
                  key={key}
                  type="button"
                  className={`vanta-filter-chip ${edgeFilters[key] ? 'is-active' : ''}`}
                  onClick={() => toggleEdgeFilter(key)}
                >
                  {label}
                </button>
              ))}
            </div>
          </div>

          <div className="vanta-pop-section">
            <span className="vanta-pop-title">Camera Bookmarks</span>
            <div className="vanta-bm-create">
              <input
                type="text"
                placeholder="Bookmark view name…"
                value={bookmarkTitle}
                onChange={(e) => setBookmarkTitle(e.target.value)}
              />
              <button
                type="button"
                className="vanta-bm-save-btn"
                disabled={!bookmarkTitle.trim()}
                onClick={() => {
                  const cam = liveCameraRef.current;
                  void saveCurrentBookmark({
                    label: bookmarkTitle.trim(),
                    x: cam.x,
                    y: cam.y,
                    zoom: cam.zoom,
                    scopeRepoId,
                  });
                  setBookmarkTitle('');
                }}
              >
                <PhosphorIcon icon={Bookmark02Icon} size={12} />
                Save
              </button>
            </div>
            {bookmarks.length > 0 && (
              <ul className="vanta-bm-list">
                {bookmarks.map((bm) => (
                  <li key={bm.id}>
                    <button
                      type="button"
                      className="vanta-bm-jump"
                      onClick={() => {
                        const cam = { x: bm.x, y: bm.y, zoom: bm.zoom };
                        targetCameraRef.current = cam;
                        setCamera(cam, true);
                      }}
                    >
                      {bm.label}
                    </button>
                    <button
                      type="button"
                      className="vanta-bm-del"
                      onClick={() => void removeBookmark(bm.id)}
                      aria-label={`Delete bookmark ${bm.label}`}
                    >
                      ×
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
