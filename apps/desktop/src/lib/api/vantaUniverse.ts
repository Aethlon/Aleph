import { invoke } from '../transport';

export interface PersistedRepoPos {
  repoId: string;
  x: number;
  y: number;
  pinned: boolean;
}

export interface CameraBookmark {
  id: string;
  label: string;
  x: number;
  y: number;
  zoom: number;
  scopeRepoId: string | null;
  createdMs: number;
}

export interface SaveBookmarkInput {
  id?: string | null;
  label: string;
  x: number;
  y: number;
  zoom: number;
  scopeRepoId?: string | null;
}

export interface UniverseStats {
  repositories: number;
  totalFiles: number;
  totalNodes: number;
  totalEdges: number;
  renderedNodes: number;
  renderedEdges: number;
  crossRepoLinks: number;
  modules: number;
}

export interface UniverseModule {
  id: string;
  uid: string;
  repoId: string;
  label: string;
  symbolCount: number;
  cohesion: number;
  primaryPath: string | null;
  hotspots: string[];
  colorOffset: number;
}

export interface UniverseInsight {
  kind: 'coupling' | 'cross_repo' | 'churn' | 'cycle' | string;
  title: string;
  detail: string;
  moduleId: string | null;
}

export interface UniverseFileSummary {
  path: string;
  symbolCount: number;
  language: string;
}

export interface UniverseRepo {
  id: string;
  name: string;
  path: string;
  kind: 'root' | 'nested' | 'submodule' | 'worktree' | 'monorepo' | string;
  colorIndex: number;
  branch: string | null;
  indexingStatus: 'ready' | 'indexing' | 'pending' | 'empty' | 'error' | string;
  indexingDetail: string | null;
  totalFiles: number;
  totalNodes: number;
  totalEdges: number;
  moduleCount: number;
  cycleCount: number;
  persistedPos: PersistedRepoPos | null;
  modules: UniverseModule[];
  insights: UniverseInsight[];
  topFiles: UniverseFileSummary[];
  recentActivityCount: number;
}

export interface UniverseNode {
  uid: string;
  rawId: string;
  repoId: string;
  repoPath: string;
  moduleId: string;
  moduleLabel: string;
  label: string;
  kind: string;
  language: string;
  file: string | null;
  line: number | null;
  degree: number;
  inDegree: number;
  outDegree: number;
  centrality: number;
  inCycle: boolean;
  agentActive: boolean;
}

export interface UniverseEdge {
  source: string;
  target: string;
  repoId: string;
  targetRepoId: string | null;
  kind: string;
  crossRepo: boolean;
  inCycle: boolean;
  weight: number;
}

export interface CrossRepoDependency {
  id: string;
  sourceRepoId: string;
  sourceRepoName: string;
  targetRepoId: string;
  targetRepoName: string;
  kind: string;
  evidence: string;
  weight: number;
}

export interface ClaimedTarget {
  repoId: string;
  repoPath: string;
  filePath: string;
  agents: string[];
  taskSummary: string | null;
}

export interface AgentEventItem {
  repoId: string;
  repoName: string;
  kind: string;
  summary: string;
  file: string | null;
}

export interface UniverseAgentActivity {
  activeAgents: number;
  claimedPaths: ClaimedTarget[];
  recentEvents: AgentEventItem[];
}

export interface UniverseSnapshot {
  repositories: UniverseRepo[];
  nodes: UniverseNode[];
  edges: UniverseEdge[];
  crossRepoDependencies: CrossRepoDependency[];
  bookmarks: CameraBookmark[];
  agentActivity: UniverseAgentActivity;
  totalStats: UniverseStats;
}

export interface RepoDetailGraph {
  repoId: string;
  moduleId: string | null;
  nodes: UniverseNode[];
  edges: UniverseEdge[];
  totalRepoNodes: number;
  totalRepoEdges: number;
  truncated: boolean;
}

export interface UniverseSearchHit {
  uid: string;
  rawId: string;
  repoId: string;
  repoName: string;
  repoPath: string;
  entityKind: 'repo' | 'module' | 'file' | 'symbol' | string;
  label: string;
  subtitle: string;
  file: string | null;
  line: number | null;
  moduleId: string | null;
  degree: number;
}

export interface InspectorStats {
  nodes: number;
  edges: number;
  modules: number;
  inDegree: number;
  outDegree: number;
  centrality: number;
  cycles: number;
}

export interface InspectorRelation {
  uid: string;
  rawId: string;
  label: string;
  kind: string;
  relation: string;
  file: string | null;
  line: number | null;
  repoId: string;
}

export interface GitActivityEntry {
  sha: string;
  summary: string;
  author: string;
  timestampMs: number;
  files: string[];
}

export interface ActiveAgentNote {
  agentId: string;
  role: string;
  lifecycle: string;
  path: string | null;
  taskSummary: string | null;
}

export interface UniverseInspectorDetail {
  targetKind: 'repo' | 'module' | 'file' | 'symbol' | string;
  uid: string;
  rawId: string;
  repoId: string;
  repoName: string;
  repoPath: string;
  title: string;
  subtitle: string;
  file: string | null;
  line: number | null;
  language: string | null;
  moduleId: string | null;
  moduleLabel: string | null;
  stats: InspectorStats;
  topModules: UniverseModule[];
  insights: UniverseInsight[];
  incoming: InspectorRelation[];
  outgoing: InspectorRelation[];
  dependencies: CrossRepoDependency[];
  recentCommits: GitActivityEntry[];
  agentActivity: ActiveAgentNote[];
}

export interface UniversePathTrace {
  found: boolean;
  crossRepo: boolean;
  nodeUids: string[];
  edges: UniverseEdge[];
  summary: string;
}

export interface ImpactFileSummary {
  path: string;
  reach: 'direct' | 'transitive' | string;
  symbolCount: number;
  topSymbols: string[];
}

export interface UniverseImpactResult {
  repoId: string;
  seed: string;
  directCount: number;
  transitiveCount: number;
  affectedNodeUids: string[];
  affectedRepos: string[];
  files: ImpactFileSummary[];
}

export function fetchUniverseSnapshot(params?: {
  autoIndex?: boolean;
  refresh?: boolean;
  nodeBudgetPerRepo?: number;
}): Promise<UniverseSnapshot> {
  return invoke('vanta_universe_snapshot', {
    autoIndex: params?.autoIndex ?? true,
    refresh: params?.refresh ?? false,
    nodeBudgetPerRepo: params?.nodeBudgetPerRepo ?? null,
  });
}

export function fetchUniverseRepoGraph(params: {
  repoPath: string;
  moduleId?: string | null;
  maxNodes?: number;
  maxEdges?: number;
}): Promise<RepoDetailGraph> {
  return invoke('vanta_universe_repo_graph', {
    repoPath: params.repoPath,
    moduleId: params.moduleId ?? null,
    maxNodes: params.maxNodes ?? null,
    maxEdges: params.maxEdges ?? null,
  });
}

export function searchUniverse(params: {
  query: string;
  repoPath?: string | null;
  limit?: number;
}): Promise<UniverseSearchHit[]> {
  return invoke('vanta_universe_search', {
    query: params.query,
    repoPath: params.repoPath ?? null,
    limit: params.limit ?? null,
  });
}

export function fetchUniverseInspector(params: {
  repoPath: string;
  targetKind: string;
  targetId: string;
}): Promise<UniverseInspectorDetail> {
  return invoke('vanta_universe_inspector', {
    repoPath: params.repoPath,
    targetKind: params.targetKind,
    targetId: params.targetId,
  });
}

export function traceUniversePath(params: {
  fromRepoId: string;
  fromId: string;
  toRepoId: string;
  toId: string;
}): Promise<UniversePathTrace> {
  return invoke('vanta_universe_trace_path', {
    fromRepoId: params.fromRepoId,
    fromId: params.fromId,
    toRepoId: params.toRepoId,
    toId: params.toId,
  });
}

export function analyzeUniverseImpact(params: {
  repoPath: string;
  targetId: string;
  depth?: number;
}): Promise<UniverseImpactResult> {
  return invoke('vanta_universe_blast_impact', {
    repoPath: params.repoPath,
    targetId: params.targetId,
    depth: params.depth ?? null,
  });
}

export function saveUniverseLayout(positions: PersistedRepoPos[]): Promise<void> {
  return invoke('vanta_universe_save_layout', { positions });
}

export function listUniverseBookmarks(): Promise<CameraBookmark[]> {
  return invoke('vanta_universe_bookmarks_list');
}

export function saveUniverseBookmark(input: SaveBookmarkInput): Promise<CameraBookmark[]> {
  return invoke('vanta_universe_bookmark_save', { input });
}

export function deleteUniverseBookmark(id: string): Promise<CameraBookmark[]> {
  return invoke('vanta_universe_bookmark_delete', { id });
}

export function triggerUniverseRepoIndex(repoPath: string): Promise<void> {
  return invoke('vanta_universe_trigger_index', { repoPath });
}
