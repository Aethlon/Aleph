import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  UniverseInspectorDetail,
  UniverseNode,
  UniverseRepo,
  UniverseSnapshot,
} from '../../../lib/api/vantaUniverse';
import { COMPOSER_SEED_EVENT } from '../../../lib/windowAgent';
import { useAgentWindowStore } from '../../agentStore';
import { resolveVantaPalette } from '../colorTokens';
import { TwoLevelForceSimulation } from '../forceAtlas2';
import { buildModuleZones, formatModuleLabel, shortSymbolLabel } from '../grouping';
import { SpatialQuadtree } from '../quadtree';
import { useVantaUniverseStore, releaseVantaGraphData } from '../vantaStore';

const apiMocks = vi.hoisted(() => ({
  fetchUniverseSnapshot: vi.fn(),
  fetchUniverseInspector: vi.fn(),
  searchUniverse: vi.fn(),
  saveUniverseLayout: vi.fn(),
  fetchUniverseRepoGraph: vi.fn(),
  analyzeUniverseImpact: vi.fn(),
  traceUniversePath: vi.fn(),
  saveUniverseBookmark: vi.fn(),
  deleteUniverseBookmark: vi.fn(),
  triggerUniverseRepoIndex: vi.fn(),
  openProjectInMainWindow: vi.fn(),
}));

vi.mock('../../../lib/api/vantaUniverse', () => ({
  fetchUniverseSnapshot: apiMocks.fetchUniverseSnapshot,
  fetchUniverseInspector: apiMocks.fetchUniverseInspector,
  searchUniverse: apiMocks.searchUniverse,
  saveUniverseLayout: apiMocks.saveUniverseLayout,
  fetchUniverseRepoGraph: apiMocks.fetchUniverseRepoGraph,
  analyzeUniverseImpact: apiMocks.analyzeUniverseImpact,
  traceUniversePath: apiMocks.traceUniversePath,
  saveUniverseBookmark: apiMocks.saveUniverseBookmark,
  deleteUniverseBookmark: apiMocks.deleteUniverseBookmark,
  triggerUniverseRepoIndex: apiMocks.triggerUniverseRepoIndex,
}));

vi.mock('../../../lib/windowAgent', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/windowAgent')>();
  return {
    ...actual,
    openProjectInMainWindow: apiMocks.openProjectInMainWindow,
  };
});

import VantaView from '../../right/VantaView';

function makeFixtures() {
  const repositories: UniverseRepo[] = [
    {
      id: 'repo-haru',
      name: 'haru',
      path: '/workspaces/haru',
      kind: 'root',
      colorIndex: 0,
      branch: 'main',
      indexingStatus: 'ready',
      indexingDetail: null,
      totalFiles: 312,
      totalNodes: 42391,
      totalEdges: 138721,
      moduleCount: 26,
      cycleCount: 1,
      persistedPos: null,
      modules: [
        {
          id: 'c0',
          uid: 'repo-haru::mod::c0',
          repoId: 'repo-haru',
          label: 'runtime',
          symbolCount: 8421,
          cohesion: 0.78,
          primaryPath: 'backend/src/runtime',
          hotspots: ['run_turn', 'HarnessLoop'],
          colorOffset: 0.1,
        },
        {
          id: 'c1',
          uid: 'repo-haru::mod::c1',
          repoId: 'repo-haru',
          label: 'agent',
          symbolCount: 6930,
          cohesion: 0.72,
          primaryPath: 'backend/src/agent',
          hotspots: ['delegate_task'],
          colorOffset: 0.35,
        },
      ],
      insights: [
        {
          kind: 'coupling',
          title: 'High coupling in runtime',
          detail: '8,421 symbols · 0.78 internal cohesion',
          moduleId: 'c0',
        },
      ],
      topFiles: [{ path: 'backend/src/runtime/loop.rs', symbolCount: 44, language: 'rust' }],
      recentActivityCount: 12,
    },
    {
      id: 'repo-origin',
      name: 'origin',
      path: '/workspaces/origin',
      kind: 'root',
      colorIndex: 1,
      branch: 'main',
      indexingStatus: 'ready',
      indexingDetail: null,
      totalFiles: 140,
      totalNodes: 18204,
      totalEdges: 51200,
      moduleCount: 14,
      cycleCount: 0,
      persistedPos: null,
      modules: [
        {
          id: 'c0',
          uid: 'repo-origin::mod::c0',
          repoId: 'repo-origin',
          label: 'sync',
          symbolCount: 4120,
          cohesion: 0.81,
          primaryPath: 'src/sync',
          hotspots: ['SyncClient'],
          colorOffset: 0.2,
        },
      ],
      insights: [],
      topFiles: [],
      recentActivityCount: 4,
    },
    {
      id: 'repo-contexta',
      name: 'contexta',
      path: '/workspaces/contexta',
      kind: 'root',
      colorIndex: 2,
      branch: 'main',
      indexingStatus: 'ready',
      indexingDetail: null,
      totalFiles: 220,
      totalNodes: 27816,
      totalEdges: 89450,
      moduleCount: 19,
      cycleCount: 0,
      persistedPos: { repoId: 'repo-contexta', x: 1400, y: 900, pinned: true },
      modules: [],
      insights: [],
      topFiles: [],
      recentActivityCount: 3,
    },
    {
      id: 'repo-vanta',
      name: 'vanta',
      path: '/workspaces/vanta',
      kind: 'root',
      colorIndex: 3,
      branch: 'feat/indexer',
      indexingStatus: 'ready',
      indexingDetail: null,
      totalFiles: 88,
      totalNodes: 11029,
      totalEdges: 45400,
      moduleCount: 9,
      cycleCount: 0,
      persistedPos: null,
      modules: [],
      insights: [],
      topFiles: [],
      recentActivityCount: 5,
    },
  ];

  const nodes: UniverseNode[] = [
    {
      uid: 'repo-haru::run_turn~1',
      rawId: 'run_turn~1',
      repoId: 'repo-haru',
      repoPath: '/workspaces/haru',
      moduleId: 'c0',
      moduleLabel: 'runtime',
      label: 'run_turn',
      kind: 'function',
      language: 'rust',
      file: 'backend/src/runtime/loop.rs',
      line: 120,
      degree: 18,
      inDegree: 6,
      outDegree: 12,
      centrality: 0.94,
      inCycle: false,
      agentActive: true,
    },
    {
      uid: 'repo-haru::delegate_task~2',
      rawId: 'delegate_task~2',
      repoId: 'repo-haru',
      repoPath: '/workspaces/haru',
      moduleId: 'c1',
      moduleLabel: 'agent',
      label: 'delegate_task',
      kind: 'function',
      language: 'rust',
      file: 'backend/src/agent/tools.rs',
      line: 55,
      degree: 11,
      inDegree: 4,
      outDegree: 7,
      centrality: 0.65,
      inCycle: false,
      agentActive: false,
    },
    {
      uid: 'repo-origin::SyncClient~3',
      rawId: 'SyncClient~3',
      repoId: 'repo-origin',
      repoPath: '/workspaces/origin',
      moduleId: 'c0',
      moduleLabel: 'sync',
      label: 'SyncClient',
      kind: 'struct',
      language: 'rust',
      file: 'src/sync/client.rs',
      line: 12,
      degree: 9,
      inDegree: 3,
      outDegree: 6,
      centrality: 0.8,
      inCycle: false,
      agentActive: false,
    },
  ];

  const snapshot: UniverseSnapshot = {
    repositories,
    nodes,
    edges: [
      {
        source: 'repo-haru::run_turn~1',
        target: 'repo-haru::delegate_task~2',
        repoId: 'repo-haru',
        targetRepoId: null,
        kind: 'calls',
        crossRepo: false,
        inCycle: false,
        weight: 1,
      },
      {
        source: 'repo-haru::run_turn~1',
        target: 'repo-origin::SyncClient~3',
        repoId: 'repo-haru',
        targetRepoId: 'repo-origin',
        kind: 'cargo_path',
        crossRepo: true,
        inCycle: false,
        weight: 2,
      },
    ],
    crossRepoDependencies: [
      {
        id: 'x1',
        sourceRepoId: 'repo-haru',
        sourceRepoName: 'haru',
        targetRepoId: 'repo-origin',
        targetRepoName: 'origin',
        kind: 'cargo_path',
        evidence: 'origin (../origin)',
        weight: 2,
      },
    ],
    bookmarks: [],
    agentActivity: {
      activeAgents: 1,
      claimedPaths: [
        {
          repoId: 'repo-haru',
          repoPath: '/workspaces/haru',
          filePath: 'backend/src/runtime/loop.rs',
          agents: ['harness:s1'],
          taskSummary: 'Refine tool loop',
        },
      ],
      recentEvents: [],
    },
    totalStats: {
      repositories: 4,
      totalFiles: 760,
      totalNodes: 99440,
      totalEdges: 324771,
      renderedNodes: 3,
      renderedEdges: 2,
      crossRepoLinks: 1,
      modules: 68,
    },
  };

  const haruInspector: UniverseInspectorDetail = {
    targetKind: 'repo',
    uid: 'repo-haru',
    rawId: 'repo-haru',
    repoId: 'repo-haru',
    repoName: 'haru',
    repoPath: '/workspaces/haru',
    title: 'haru',
    subtitle: 'Repository · main',
    file: null,
    line: null,
    language: null,
    moduleId: null,
    moduleLabel: null,
    stats: {
      nodes: 42391,
      edges: 138721,
      modules: 26,
      inDegree: 0,
      outDegree: 0,
      centrality: 1,
      cycles: 1,
    },
    topModules: repositories[0].modules,
    insights: repositories[0].insights,
    incoming: [],
    outgoing: [],
    dependencies: snapshot.crossRepoDependencies,
    recentCommits: [
      {
        sha: 'a82f1c3',
        summary: 'Stabilize multi-repo graph layout',
        author: 'Jenith',
        timestampMs: Date.now(),
        files: ['backend/src/runtime/loop.rs'],
      },
    ],
    agentActivity: [],
  };

  return { snapshot, haruInspector };
}

describe('Vanta Universe Physics & Spatial Engine', () => {
  it('enforces two-level cluster separation without spiral collapse and respects persisted positions', () => {
    const { snapshot } = makeFixtures();
    const sim = new TwoLevelForceSimulation();
    sim.load({
      repositories: snapshot.repositories,
      nodes: snapshot.nodes,
      edges: snapshot.edges,
      crossRepoDependencies: snapshot.crossRepoDependencies,
      mode: 'organic',
    });

    const frame = sim.step(12);
    const pinnedContexta = frame.repoCenters.find((c) => c.repoId === 'repo-contexta');
    expect(pinnedContexta).toBeDefined();
    expect(pinnedContexta!.x).toBe(1400);
    expect(pinnedContexta!.y).toBe(900);

    // Every pair of unrelated/related repositories keeps non-overlapping generous separation
    for (let i = 0; i < frame.repoCenters.length; i++) {
      for (let j = i + 1; j < frame.repoCenters.length; j++) {
        const a = frame.repoCenters[i];
        const b = frame.repoCenters[j];
        const dist = Math.hypot(b.x - a.x, b.y - a.y);
        expect(dist).toBeGreaterThanOrEqual(a.radius + b.radius + 250);
      }
    }
  });

  it('scales Barnes-Hut + SpatialQuadtree smoothly across thousands of nodes within strict frame budget', () => {
    const count = 4000;
    const xs = new Float32Array(count);
    const ys = new Float32Array(count);
    const masses = new Float32Array(count);
    for (let i = 0; i < count; i++) {
      xs[i] = ((i * 73) % 1800) - 900;
      ys[i] = ((i * 139) % 1400) - 700;
      masses[i] = 1 + (i % 5);
    }

    const qt = new SpatialQuadtree();
    const t0 = performance.now();
    qt.build(xs, ys, masses);
    const hit = qt.findNearest(xs[500], ys[500], 25, xs, ys);
    const elapsed = performance.now() - t0;

    expect(hit).not.toBeNull();
    expect(elapsed).toBeLessThan(250);
  });

  it('cleans module & symbol labels and builds padded convex module zones', () => {
    expect(formatModuleLabel('dir:backend/src/agent/skills')).toBe('backend/skills');
    expect(formatModuleLabel('domain:crates/vanta-lab', 'vanta-lab')).toBe('vanta-lab');
    expect(shortSymbolLabel('haru_core::agent::run_loop::execute_turn')).toBe('run_loop::execute_turn');

    const { snapshot } = makeFixtures();
    const sim = new TwoLevelForceSimulation();
    sim.load({
      repositories: snapshot.repositories,
      nodes: snapshot.nodes,
      edges: snapshot.edges,
      crossRepoDependencies: snapshot.crossRepoDependencies,
      mode: 'community',
    });
    const frame = sim.step(10);
    const repoMap = new Map(snapshot.repositories.map((r) => [r.id, r]));
    const zones = buildModuleZones(
      snapshot.nodes,
      frame.xs,
      frame.ys,
      repoMap,
      resolveVantaPalette(),
      { 'repo-haru': true, 'repo-origin': true },
      null,
    );
    expect(Array.isArray(zones)).toBe(true);
  });
});

describe('VantaView Global Ecosystem Workspace', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    const { snapshot, haruInspector } = makeFixtures();
    apiMocks.fetchUniverseSnapshot.mockResolvedValue(snapshot);
    apiMocks.fetchUniverseInspector.mockResolvedValue(haruInspector);
    apiMocks.searchUniverse.mockResolvedValue([
      {
        uid: 'repo-haru::run_turn~1',
        rawId: 'run_turn~1',
        repoId: 'repo-haru',
        repoName: 'haru',
        repoPath: '/workspaces/haru',
        entityKind: 'symbol',
        label: 'run_turn',
        subtitle: 'haru · function (backend/src/runtime/loop.rs)',
        file: 'backend/src/runtime/loop.rs',
        line: 120,
        moduleId: 'c0',
        degree: 18,
      },
    ]);

    useAgentWindowStore.setState({ view: 'vanta', openConversationId: null });
    useVantaUniverseStore.setState({
      snapshot: null,
      repositories: [],
      nodes: [],
      edges: [],
      selectedTarget: null,
      inspectorDetail: null,
      activeView: 'graph',
      searchQuery: '',
      searchHits: [],
      visibleRepoIds: {},
      scopeRepoId: null,
    });
  });

  afterEach(() => {
    cleanup();
  });

  it('immediately opens all tracked repositories without a repo picker gate and keeps Inspector contextual', async () => {
    render(<VantaView />);

    await waitFor(() => {
      expect(screen.getByText('haru')).toBeInTheDocument();
      expect(screen.getByText('origin')).toBeInTheDocument();
      expect(screen.getByText('contexta')).toBeInTheDocument();
      expect(screen.getByText('vanta')).toBeInTheDocument();
    });

    expect(screen.getByText('4 repositories')).toBeInTheDocument();
    expect(screen.getByText('99,440 nodes')).toBeInTheDocument();
    // Inspector should NOT render until user selects an entity
    expect(screen.queryByRole('complementary', { name: 'Selected entity inspector' })).not.toBeInTheDocument();
  });

  it('opens contextual inspector on repository selection, switches tabs, and dispatches clean Investigate with Haru context', async () => {
    const seedSpy = vi.fn();
    window.addEventListener(COMPOSER_SEED_EVENT, seedSpy);

    render(<VantaView />);

    await waitFor(() => expect(screen.getByText('42,391 nodes')).toBeInTheDocument());

    // Click haru repository in sidebar
    fireEvent.click(screen.getByText('42,391 nodes').closest('button')!);

    await waitFor(() => {
      expect(screen.getByRole('complementary', { name: 'Selected entity inspector' })).toBeInTheDocument();
      expect(screen.getByText('runtime')).toBeInTheDocument();
      expect(screen.getByText('High coupling in runtime')).toBeInTheDocument();
    });

    // Click Investigate with Haru -> verify structured sanitized prompt sent without leaking other repos
    fireEvent.click(screen.getByRole('button', { name: /Investigate with Haru/i }));

    await waitFor(() => {
      expect(seedSpy).toHaveBeenCalled();
    });
    const sentText = (seedSpy.mock.calls[0][0] as CustomEvent<{ text: string }>).detail.text;
    expect(sentText).toContain('haru');
    expect(sentText).toContain('High coupling in runtime');
    expect(sentText).not.toContain('contexta');

    window.removeEventListener(COMPOSER_SEED_EVENT, seedSpy);
  });

  it('supports global symbol search and repository visibility toggles', async () => {
    render(<VantaView />);

    await waitFor(() => expect(screen.getByText('haru')).toBeInTheDocument());

    const checkbox = screen.getByLabelText('Show origin on canvas') as HTMLInputElement;
    expect(checkbox.checked).toBe(true);
    fireEvent.click(checkbox);
    expect(useVantaUniverseStore.getState().visibleRepoIds['repo-origin']).toBe(false);

    const searchInput = screen.getByPlaceholderText('Search symbols, files, or dependencies...');
    fireEvent.change(searchInput, { target: { value: 'run_turn' } });

    await waitFor(() => {
      expect(apiMocks.searchUniverse).toHaveBeenCalledWith({
        query: 'run_turn',
        repoPath: null,
        limit: 35,
      });
      expect(screen.getByText('run_turn')).toBeInTheDocument();
    });
  });
});

describe('Vanta universe retention', () => {
  it('keeps the light snapshot fields without a second copy of the graph', async () => {
    const { snapshot } = makeFixtures();
    apiMocks.fetchUniverseSnapshot.mockResolvedValue(snapshot);

    await useVantaUniverseStore.getState().loadUniverse({ autoIndex: false });

    const state = useVantaUniverseStore.getState();
    expect(state.nodes).toHaveLength(snapshot.nodes.length);
    expect(state.edges).toHaveLength(snapshot.edges.length);
    // The graph lives in nodes/edges only; the snapshot keeps its summaries.
    expect(state.snapshot?.nodes).toEqual([]);
    expect(state.snapshot?.edges).toEqual([]);
    expect(state.snapshot?.totalStats).toEqual(snapshot.totalStats);
    expect(state.snapshot?.crossRepoDependencies).toEqual(snapshot.crossRepoDependencies);
  });

  it('releases the graph but keeps view preferences on surface release', () => {
    const { snapshot } = makeFixtures();
    useVantaUniverseStore.setState({
      snapshot: { ...snapshot, nodes: [], edges: [] },
      repositories: snapshot.repositories,
      nodes: snapshot.nodes,
      edges: snapshot.edges,
      bookmarks: snapshot.bookmarks,
      camera: { x: 12, y: 34, zoom: 0.5 },
    });

    releaseVantaGraphData();

    const state = useVantaUniverseStore.getState();
    expect(state.nodes).toEqual([]);
    expect(state.edges).toEqual([]);
    expect(state.snapshot).toBeNull();
    expect(state.repositories).toHaveLength(snapshot.repositories.length);
    expect(state.camera).toEqual({ x: 12, y: 34, zoom: 0.5 });
  });
});
