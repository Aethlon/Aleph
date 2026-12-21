import { invoke } from '../transport';

export interface KnowledgeFact {
  id: string;
  key: string;
  value: string;
  confidence: number;
  source?: string;
  related_symbols?: string;
  created_at: number;
  updated_at: number;
}

export interface Decision {
  id: string;
  decision: string;
  reason: string;
  alternatives?: string;
  outcome?: string;
  confidence: number;
  related_facts?: string;
  session_id?: string;
  created_at: number;
}

export interface Plan {
  id: string;
  goal: string;
  task_type: string;
  steps: string;
  risk?: string;
  verification?: string;
  success_count: number;
  failure_count: number;
  last_used_at?: number;
  created_at: number;
}

export interface ExecutionRecord {
  id: string;
  session_id: string;
  tool_name: string;
  duration_ms: number;
  success: boolean;
  error_message?: string;
  input_summary?: string;
  created_at: number;
}

export interface ConversationSummary {
  id: string;
  session_id: string;
  summary: string;
  key_topics?: string;
  message_count: number;
  compressed_at: number;
}

export interface SemanticResult {
  id: string;
  content: string;
  content_type: string;
  source_id?: string;
  similarity: number;
  created_at: number;
}

export interface MemoryOverview {
  file_count: number;
  symbol_count: number;
  knowledge_count: number;
  plan_count: number;
  decision_count: number;
  execution_count: number;
  session_count: number;
  recent_decisions: Decision[];
  recent_plans: Plan[];
}

export interface UnifiedSearchResult {
  result_type: string;
  id: string;
  title: string;
  subtitle: string;
  score: number;
  /** Row of whichever table `result_type` names, so it varies per result. */
  payload: unknown;
}

export interface GraphNode {
  id: string;
  label: string;
  node_type: string;
  file?: string;
  line?: number;
  metadata: Record<string, unknown>;
}

export interface GraphEdge {
  source: string;
  target: string;
  kind: string;
  /**
   * Set by `graph_overview` / `graph_expand` when the edge closes a strongly
   * connected component. Additive: the pre-bounded `get_memory_graph` path does
   * not populate it, so every reader must treat `undefined` as "not a cycle
   * edge" rather than "not known".
   */
  in_cycle?: boolean;
}

export interface GraphGroup {
  id: string;
  label: string;
  group_type: string;
  color: string;
  member_ids: string[];
  metadata: Record<string, unknown>;
}

export interface GraphJson {
  nodes: GraphNode[];
  edges: GraphEdge[];
  groups: GraphGroup[];
}

// -- Bounded graph queries ----------------------------------------------------
// The project graph is ~30,400 nodes / ~39,000 edges / ~2,000 communities. The
// old `get_memory_graph` call returned all of it in one `invoke`, which is why
// the view either froze or rendered a hairball of ~2,165 disconnected file
// nodes.
//
// The graph is now the Vanta index (`vanta_files` / `vanta_symbols` /
// `vanta_edges`, served by `backend/src/vanta/graph.rs`); the payload below is
// unchanged from the table-backed implementation it replaced, so nothing here
// needed to move with it.
//
// There is deliberately NO "load everything" wrapper and no "load all" button:
// the view holds a few hundred elements at a time and asks the backend for
// exactly the slice it is about to draw. `graphOverview` returns the root
// elements, `graphExpand` one hop from a node the user drilled into, and
// `graphSearch` the matches plus the edges that connect them - which is the
// only way to find something among 30k nodes without ever holding them.

/** Root elements: the top communities by size. */
export const GRAPH_OVERVIEW_LIMIT = 150;
/** One-hop neighbourhood; the backend caps the response at 500 edges. */
export const GRAPH_EXPAND_LIMIT = 500;
/** Matched nodes plus their connecting edges; the backend caps at 100 nodes. */
export const GRAPH_SEARCH_LIMIT = 100;
/**
 * Symbols in the Code view. One node per indexed symbol, chosen by walking
 * relationships (see `vanta::graph::symbols`): the backend can return more, but
 * past this a force layout is a smear rather than a dependency picture.
 */
export const GRAPH_SYMBOLS_LIMIT = 300;

// ── Knowledge Nodes ──────────────────────────────────────────────────────────
// Compact, domain-specific memory summaries stored as KnowledgeFacts
// with key prefix "__kn__:". These let the AI understand a domain
// without re-reading every file.

export interface KnowledgeNodeFile {
  path: string;
  role: string;
  keyExports: string[];
  keyImports: string[];
  lineCount: number;
}

export interface KnowledgeNode {
  domain: string;
  description: string;
  version: number;
  lastUpdated: number;
  confidence: number;
  files: KnowledgeNodeFile[];
  architecture: {
    overview: string;
    patterns: string[];
    dataFlow: string;
    entryPoints: string[];
  };
  apiSurface: {
    exports: string[];
    imports: string[];
    hooks: string[];
    components: string[];
  };
  constraints: string[];
  recentChanges: Array<{
    timestamp: number;
    description: string;
    filesChanged: string[];
  }>;
}

export const KN_PREFIX = '__kn__:';

export const memoryApi = {
  getOverview: (dir: string) => invoke<MemoryOverview>('get_memory_overview', { dir }),
  getKnowledgeFacts: (dir: string, limit?: number, offset?: number) =>
    invoke<KnowledgeFact[]>('list_knowledge_facts', { dir, limit: limit ?? 50, offset: offset ?? 0 }),
  storeFact: (dir: string, key: string, value: string, confidence?: number, source?: string) =>
    invoke<KnowledgeFact>('store_knowledge_fact', { dir, key, value, confidence, source, relatedSymbols: null }),
  deleteFact: (dir: string, key: string) => invoke<void>('delete_knowledge_fact', { dir, key }),
  searchKnowledge: (dir: string, query: string, limit?: number) =>
    invoke<KnowledgeFact[]>('search_knowledge', { dir, query, limit: limit ?? 20 }),
  getDecisions: (dir: string, limit?: number) => invoke<Decision[]>('get_decisions', { dir, limit: limit ?? 50 }),
  storeDecision: (dir: string, decision: string, reason: string, confidence?: number) =>
    invoke<Decision>('store_decision', { dir, decision, reason, alternatives: null, outcome: null, confidence, relatedFacts: null, sessionId: null }),
  getPlans: (dir: string, limit?: number) => invoke<Plan[]>('list_plans', { dir, limit: limit ?? 50 }),
  findSimilarPlans: (dir: string, goalText: string, limit?: number) =>
    invoke<Plan[]>('find_similar_plans', { dir, goalText, limit: limit ?? 5 }),
  getConversationSummaries: (dir: string, limit?: number) =>
    invoke<ConversationSummary[]>('list_conversation_summaries', { dir, limit: limit ?? 20 }),
  searchAll: (dir: string, query: string, limit?: number) =>
    invoke<UnifiedSearchResult[]>('search_all_memory', { dir, query, limit: limit ?? 20 }),
  getGraph: (dir: string, focus?: string, depth?: number, mode?: string, groupBy?: string) =>
    invoke<GraphJson>('get_memory_graph', { dir, focus, depth: depth ?? 2, mode: mode ?? 'summary', groupBy: groupBy ?? 'directory' }),

  // Bounded graph access (see the note above GRAPH_OVERVIEW_LIMIT). Node ids
  // are opaque and may be `community:<id>`, `dir:<path>`, `unconnected:all`, or
  // a stored id. Stored ids are a sanitised path plus a symbol name plus the
  // Vanta entity id, and never contain a `:` — which is what keeps the three
  // synthetic prefixes unambiguous.
  graphOverview: (dir: string, limit: number = GRAPH_OVERVIEW_LIMIT) =>
    invoke<GraphJson>('graph_overview', { dir, limit }),
  /** The symbol dependency graph itself, without community collapsing. */
  graphSymbols: (dir: string, limit: number = GRAPH_SYMBOLS_LIMIT) =>
    invoke<GraphJson>('graph_symbols', { dir, limit }),
  graphExpand: (dir: string, nodeId: string, limit: number = GRAPH_EXPAND_LIMIT) =>
    invoke<GraphJson>('graph_expand', { dir, nodeId, limit }),
  graphSearch: (dir: string, query: string, limit: number = GRAPH_SEARCH_LIMIT) =>
    invoke<GraphJson>('graph_search', { dir, query, limit }),
  graphPath: (dir: string, from: string, to: string) => invoke<GraphJson>('graph_path', { dir, from, to }),

  // Knowledge Node helpers (stored as KnowledgeFacts with __kn__: prefix)
  getKnowledgeNode: async (dir: string, domain: string): Promise<KnowledgeNode | null> => {
    const fact = await invoke<KnowledgeFact | null>('get_knowledge_fact', { dir, key: `${KN_PREFIX}${domain}` });
    if (!fact) return null;
    try { return JSON.parse(fact.value) as KnowledgeNode; } catch { return null; }
  },
  listKnowledgeNodes: async (dir: string): Promise<KnowledgeNode[]> => {
    const facts = await invoke<KnowledgeFact[]>('list_knowledge_facts', { dir, limit: 200, offset: 0 });
    return facts
      .filter(f => f.key.startsWith(KN_PREFIX))
      .map(f => { try { return JSON.parse(f.value) as KnowledgeNode; } catch { return null; } })
      .filter((n): n is KnowledgeNode => n !== null);
  },
  storeKnowledgeNode: async (dir: string, node: KnowledgeNode): Promise<void> => {
    const key = `${KN_PREFIX}${node.domain}`;
    const value = JSON.stringify(node);
    await invoke('store_knowledge_fact', { dir, key, value, confidence: node.confidence, source: 'knowledge-node', relatedSymbols: null });
  },
  deleteKnowledgeNode: async (dir: string, domain: string): Promise<void> => {
    await invoke('delete_knowledge_fact', { dir, key: `${KN_PREFIX}${domain}` });
  },
  searchKnowledgeNodes: async (dir: string, query: string): Promise<KnowledgeNode[]> => {
    const facts = await invoke<KnowledgeFact[]>('search_knowledge', { dir, query, limit: 20 });
    return facts
      .filter(f => f.key.startsWith(KN_PREFIX))
      .map(f => { try { return JSON.parse(f.value) as KnowledgeNode; } catch { return null; } })
      .filter((n): n is KnowledgeNode => n !== null);
  },

  // HARU Memory System v2 Methods
  getV2Patterns: (dir: string) => invoke<CodePattern[]>('get_v2_patterns', { dir }),
  getV2Constraints: (dir: string) => invoke<MemoryConstraint[]>('get_v2_constraints', { dir }),
  getV2Episodes: (dir: string) => invoke<EpisodicRecord[]>('get_v2_episodes', { dir }),
  getV2DecisionGraph: (dir: string) => invoke<DecisionNode[]>('get_v2_decision_graph', { dir }),
};

export interface CodePattern {
  id: string;
  name: string;
  category: string;
  description: string;
  example_snippet?: string;
  confidence: number;
  occurrence_count: number;
  scope: string;
  created_at: number;
  updated_at: number;
}

export interface MemoryConstraint {
  id: string;
  rule: string;
  reason: string;
  scope: string;
  severity: string;
  active: boolean;
  created_at: number;
}

export interface EpisodicRecord {
  id: string;
  session_id: string;
  tool_name: string;
  duration_ms: number;
  success: boolean;
  error_message?: string;
  retry_count: number;
  input_summary?: string;
  created_at: number;
}

export interface DecisionNode {
  id: string;
  decision: string;
  reason: string;
  alternatives?: string;
  outcome?: string;
  confidence: number;
  related_facts?: string;
  session_id?: string;
  commit_hash?: string;
  created_at: number;
}

