import { invoke } from '../transport';

// ─── Repo snapshot (context built once, persisted, reused) ──────────────────

export interface SnapshotFile {
  path: string;
  language: string;
  size_bytes: number;
  symbol_count: number;
  summary?: string;
}

export interface SnapshotSymbol {
  name: string;
  kind: string;
  file: string;
  line: number;
}

export interface SnapshotInstruction {
  path: string;
  content: string;
}

export interface StackDependency {
  name: string;
  version?: string;
  kind: string;
}

export interface GroupSummary {
  label: string;
  member_count: number;
}

export interface GraphSummary {
  node_count: number;
  edge_count: number;
  groups: GroupSummary[];
}

export interface RepoSnapshot {
  project_id: string;
  root: string;
  built_at: number;
  file_count: number;
  symbol_count: number;
  tree: string[];
  key_files: SnapshotFile[];
  top_symbols: SnapshotSymbol[];
  instructions: SnapshotInstruction[];
  stack: StackDependency[];
  graph_summary: GraphSummary;
}

export function buildRepoSnapshot(dir: string): Promise<RepoSnapshot> {
  return invoke<RepoSnapshot>('build_repo_snapshot_cmd', { dir });
}

export function getRepoSnapshot(dir: string, rebuildIfStale = true): Promise<RepoSnapshot> {
  return invoke<RepoSnapshot>('get_repo_snapshot_cmd', { dir, rebuildIfStale });
}

export function invalidateRepoSnapshot(dir: string): Promise<void> {
  return invoke<void>('invalidate_repo_snapshot_cmd', { dir });
}

// ─── Sub-agent context bundles ───────────────────────────────────────────────

export interface SubAgentContextBundle {
  sub_agent_id: string;
  kind: string;
  goal_description: string;
  target_files: string[];
  project_instructions: string[];
  repo_snapshot_text: string;
  memory_excerpts: string[];
  graph_excerpt: string;
  file_summaries: string[];
  provenance: string[];
  built_at_ms: number;
}

export interface SubAgentContextResponse {
  sub_agent_id: string;
  parent_session_id: string;
  kind: string;
  goal: string;
  target_files: string[];
  context_bundle: SubAgentContextBundle;
  prompt_block: string;
}

export function buildSubAgentContext(
  dir: string,
  parentSessionId: string,
  goal: string,
  kind = 'research',
  targetFiles: string[] = [],
): Promise<SubAgentContextResponse> {
  return invoke<SubAgentContextResponse>('swarm_build_sub_agent_context', {
    dir,
    parentSessionId,
    goal,
    kind,
    targetFiles,
  });
}

// ─── Sub-agent runs (headless backend execution) ─────────────────────────────

export interface SubAgentRunResponse {
  sub_agent_id: string;
  parent_session_id: string;
  goal: string;
  kind: string;
  target_files: string[];
  status: string;
  dir: string;
}

export interface SubAgentFinding {
  finding_type: string;
  description: string;
  file?: string;
  details?: string;
}

export interface SubAgentResult {
  success: boolean;
  output: string;
  summary: string;
  findings: SubAgentFinding[];
  modified_files: string[];
  turns_used: number;
  time_ms: number;
  tokens_used: number;
  error?: string;
}

export interface SubAgentTaskRecord {
  sub_agent_id: string;
  parent_session_id: string;
  goal_description: string;
  kind: string;
  status: 'Pending' | 'Running' | 'Completed' | 'Failed';
  context_bundle?: SubAgentContextBundle;
  target_files: string[];
  result?: SubAgentResult;
  turns_used: number;
  max_turns: number;
  /** Delegation depth: 0 for a direct child of the parent session. */
  depth: number;
  created_at_ms: number;
  completed_at_ms?: number;
}

export interface SubAgentRunOptions {
  dir: string;
  parentSessionId: string;
  goal: string;
  kind?: string;
  targetFiles?: string[];
  provider?: string;
  endpointUrl?: string;
  apiKey?: string;
  model?: string;
  maxTurns?: number;
  timeoutMs?: number;
  temperature?: number;
  buildContext?: boolean;
  /** Delegation depth; backend refuses more than MAX_SUB_AGENT_DEPTH (3). */
  depth?: number;
}

export function runSubAgent(options: SubAgentRunOptions): Promise<SubAgentRunResponse> {
  return invoke<SubAgentRunResponse>('swarm_run_sub_agent', {
    dir: options.dir,
    parentSessionId: options.parentSessionId,
    goal: options.goal,
    kind: options.kind,
    targetFiles: options.targetFiles,
    provider: options.provider ?? null,
    endpointUrl: options.endpointUrl,
    apiKey: options.apiKey,
    model: options.model,
    maxTurns: options.maxTurns,
    timeoutMs: options.timeoutMs,
    temperature: options.temperature,
    buildContext: options.buildContext,
    depth: options.depth ?? null,
  });
}

export function getSubAgentTask(
  dir: string,
  subAgentId: string,
): Promise<SubAgentTaskRecord | null> {
  return invoke<SubAgentTaskRecord | null>('swarm_get_sub_agent_task', { dir, subAgentId });
}

export function getSubAgentResult(
  dir: string,
  subAgentId: string,
): Promise<SubAgentResult | null> {
  return invoke<SubAgentResult | null>('swarm_get_sub_agent_result', { dir, subAgentId });
}

/// One persisted turn of a sub-agent worker's chat transcript (the same
/// `chat.turn` shape the main harness writes).
export interface SubAgentTurn {
  seq: number;
  role: 'user' | 'assistant' | 'system' | string;
  content: string;
  ts?: number;
  parts?: {
    text?: string;
    reasoning?: string;
    summary?: string | null;
    tools?: Array<{
      call_id?: string;
      name?: string;
      status?: string;
      arguments?: unknown;
      output?: string;
      partial?: boolean;
    }>;
    sources?: Array<{ url: string; title?: string | null }>;
  };
  usage?: {
    prompt_tokens?: number;
    completion_tokens?: number;
    total_tokens?: number;
    cached_tokens?: number;
  };
}

export function getSubAgentTranscript(
  dir: string,
  subAgentId: string,
): Promise<SubAgentTurn[]> {
  return invoke<SubAgentTurn[]>('swarm_get_sub_agent_transcript', { dir, subAgentId });
}

export function listSubAgentTasks(
  dir: string,
  parentSessionId?: string,
): Promise<SubAgentTaskRecord[]> {
  return invoke<SubAgentTaskRecord[]>('swarm_list_sub_agent_tasks', {
    dir,
    parentSessionId,
  });
}

export function commitSubAgentMemory(dir: string, subAgentId: string): Promise<string> {
  return invoke<string>('swarm_commit_sub_agent_memory', { dir, subAgentId });
}

// ─── Live worker control (pause / resume / cancel) ──────────────────────────
//
// Each returns `false` when the id is not a live worker (already finished,
// never started, or unknown), so the caller can distinguish "controlled" from
// "nothing to control" rather than assuming the call succeeded.

export function pauseSubAgent(subAgentId: string): Promise<boolean> {
  return invoke<boolean>('swarm_pause_sub_agent', { subAgentId });
}

export function resumeSubAgent(subAgentId: string): Promise<boolean> {
  return invoke<boolean>('swarm_resume_sub_agent', { subAgentId });
}

/** Cancel a live run; the task settles as Failed with error "cancelled". */
export function cancelSubAgent(subAgentId: string): Promise<boolean> {
  return invoke<boolean>('swarm_cancel_sub_agent', { subAgentId });
}

// --- DAG orchestration (backend `swarm_dag_*`) -------------------------------

export interface DagTaskSpec {
  id: string;
  description: string;
  kind?: string;
  target_files?: string[];
  depends_on?: string[];
  max_turns?: number;
  timeout_ms?: number;
  model?: string;
  /** Delegation depth for the spawned task; backend refuses > 3. */
  depth?: number;
}

export interface DagStatusResponse {
  dag_id: string;
  status: string;
  started_at_ms: number;
  task_count: number;
  completed: number;
  failed: number;
  error?: string | null;
  results: Record<string, DagTaskResult>;
}

export interface DagTaskResult {
  status?: string;
  success?: boolean;
  error?: string;
  skipped?: boolean;
  output?: string;
  summary?: string;
  findings?: SubAgentFinding[];
  modified_files?: string[];
  sub_agent_id?: string;
  turns_used?: number;
  time_ms?: number;
}

export function dagDefine(dagId: string, tasks: DagTaskSpec[]): Promise<{ dag_id: string; task_count: number }> {
  return invoke('swarm_dag_define', { dagId, tasks });
}

export function dagExecute(
  dir: string,
  dagId: string,
  parentSessionId: string,
  opts?: { provider?: string; endpointUrl?: string; apiKey?: string; model?: string },
): Promise<string> {
  return invoke('swarm_dag_execute', {
    dir,
    dagId,
    parentSessionId,
    provider: opts?.provider ?? null,
    endpointUrl: opts?.endpointUrl ?? null,
    apiKey: opts?.apiKey ?? null,
    model: opts?.model ?? null,
  });
}

export function dagStatus(dagId: string): Promise<DagStatusResponse | null> {
  return invoke('swarm_dag_status', { dagId });
}

export function dagList(): Promise<Array<Record<string, unknown>>> {
  return invoke('swarm_dag_list');
}

export function dagCancel(dagId: string): Promise<Record<string, unknown>> {
  return invoke('swarm_dag_cancel', { dagId });
}

// ─── Single LLM turn (frontend-managed loops delegate here) ─────────────────

export interface ToolCallPayload {
  id?: string;
  name: string;
  arguments: Record<string, unknown>;
}

export interface TurnResult {
  explanation: string;
  tool_calls: ToolCallPayload[];
  done: boolean;
  summary?: string;
  findings: Array<{ type?: string; description: string; file?: string; details?: string }>;
  usage?: { prompt_tokens: number; completion_tokens: number; total_tokens: number };
}

export function llmTurn(
  prompt: string,
  systemPrompt: string,
  history: Array<{ role: string; content: string }>,
  opts?: { endpointUrl?: string; apiKey?: string; model?: string; temperature?: number },
): Promise<TurnResult> {
  return invoke<TurnResult>('swarm_llm_turn', {
    prompt,
    systemPrompt,
    history,
    endpointUrl: opts?.endpointUrl,
    apiKey: opts?.apiKey,
    model: opts?.model,
    temperature: opts?.temperature,
  });
}
