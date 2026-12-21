import { invoke } from '../../lib/transport';

export interface PlanningGenome {
  strategy: string;
}

export interface ContextGenome {
  strategy: string;
  max_tokens: number;
}

export interface ExecutionGenome {
  parallel_tools: boolean;
  code_mode: string;
}

export interface RecoveryGenome {
  max_retries: number;
  strategy: string;
}

export interface VerificationGenome {
  strategy: string;
  full_suite_fallback: boolean;
}

export interface ModelRoutingGenome {
  default_model?: string | null;
  fast_model?: string | null;
  deep_model?: string | null;
}

export interface EvoGenome {
  planning: PlanningGenome;
  context: ContextGenome;
  execution: ExecutionGenome;
  recovery: RecoveryGenome;
  verification: VerificationGenome;
  skills: string[];
  model_routing: ModelRoutingGenome;
}

export interface EvoStrategy {
  id: string;
  name: string;
  description: string;
  guidance?: string;
  verify_before_done: boolean;
  investigate_first: boolean;
  max_continuation_nudges: number;
  generation?: number;
  bot_id?: string | null;
  genome?: EvoGenome;
  lessons?: string[];
  source: string;
  scope: string;
  status: string;
  version: number;
  score: number;
  trials: number;
  wins: number;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface EvoEpisode {
  id: string;
  thread_id?: string | null;
  session_id: string;
  strategy_id: string;
  goal: string;
  context: string;
  success: boolean;
  verified: boolean;
  validated: boolean;
  files_changed: number;
  tool_calls: number;
  had_error: boolean;
  duration_ms: number;
  evidence: string;
  created_at_ms: number;
  outcome?: string;
}

export interface EvoBenchmarkSummary {
  verdict: string;
  message: string;
  baseline_fitness: number;
  candidate_fitness: number;
  fitness_delta: number;
  correctness_pass: boolean;
  regression_pass: boolean;
  scenarios: number;
}

export interface EvoScenarioResult {
  scenario_id: string;
  name: string;
  category: string;
  baseline_correctness: number;
  candidate_correctness: number;
  baseline_efficiency: number;
  candidate_efficiency: number;
  baseline_cost: number;
  candidate_cost: number;
  baseline_fitness: number;
  candidate_fitness: number;
  regression: boolean;
}

export interface EvoEvaluationReport {
  scope: string;
  baseline_strategy_id: string;
  baseline_name: string;
  baseline_fitness: number;
  candidate_fitness: number;
  fitness_delta: number;
  replay_baseline_fitness: number;
  replay_candidate_fitness: number;
  benchmark_baseline_fitness: number;
  benchmark_candidate_fitness: number;
  correctness_pass: boolean;
  regression_pass: boolean;
  eligible: boolean;
  verdict: string;
  message: string;
  episodes_considered: number;
  validated_episodes: number;
  scenarios: EvoScenarioResult[];
  benchmark: EvoBenchmarkSummary;
}

export interface EvoSkill {
  id: string;
  scope: string;
  bot_id?: string | null;
  name: string;
  description: string;
  content: string;
  source_episode_ids: string[];
  confidence: number;
  validated: boolean;
  generation: number;
  created_at_ms: number;
  updated_at_ms: number;
  shared: boolean;
}

export interface EvoReport {
  scope: string;
  baseline?: EvoStrategy | null;
  promoted?: EvoStrategy | null;
  rejected: string[];
  episodes_considered: number;
  mutations: string[];
  auto_rolled_back: boolean;
  message: string;
  benchmark?: EvoBenchmarkSummary | null;
}

export interface EvoStatus {
  scope: string;
  active: EvoStrategy;
  strategies: EvoStrategy[];
  validated_episodes: number;
  total_episodes: number;
  last_report: string | null;
  benchmark?: EvoBenchmarkSummary | null;
  effective_guidance?: string;
  min_validated_episodes?: number;
  previous?: EvoStrategy | null;
  pending_proposals?: number;
}

export interface EvoHistoryEntry {
  id: string;
  scope: string;
  version: number;
  verdict: string;
  strategy_id: string;
  strategy_name: string;
  previous_strategy_id?: string | null;
  previous_strategy_name?: string | null;
  reason?: string | null;
  benchmark_verdict?: string | null;
  benchmark_message?: string | null;
  fitness_delta?: number | null;
  validated_episodes?: number | null;
  generation?: number | null;
  evidence_ids: string[];
  created_at_ms: number;
  diff?: unknown;
}

export interface EvoBanditArm {
  strategy_id: string;
  name: string;
  status: string;
  trials: number;
  wins: number;
  bucket_trials: number;
  bucket_wins: number;
  posterior_mean: number;
  lower_90: number;
  upper_90: number;
  dominated: boolean;
}

export interface EvoBanditReport {
  bucket: string;
  decisive_episodes: number;
  min_evidence: number;
  exploration_allowed: boolean;
  active_strategy_id: string;
  chosen_strategy_id: string;
  explored: boolean;
  arms: EvoBanditArm[];
  samples: [string, number][];
}

export interface EvoSelectionRow {
  bucket: string;
  active_strategy_id: string;
  chosen_strategy_id: string;
  explored: boolean;
  samples_json: string;
  created_at_ms: number;
}

export interface EvoCanary {
  scope: string;
  strategy_id: string;
  fraction: number;
  started_at_ms: number;
}

export interface DynamicGoal {
  thread_id: string;
  objective: string;
  definition_of_done: string[];
  constraints: string[];
  focus: string | null;
  progress: string[];
  superseded: boolean;
  source: string;
  revision: number;
  updated_at_ms: number;
}

export function evoStatus(dir: string): Promise<EvoStatus> {
  return invoke<EvoStatus>('evo_status', { dir });
}

export function evoHistory(dir: string, limit = 25): Promise<EvoHistoryEntry[]> {
  return invoke<EvoHistoryEntry[]>('evo_history', { dir, limit });
}

export function evoRecordOutcome(
  dir: string,
  sessionId: string,
  evidenceKey: string,
  verdict: 'passed' | 'failed' | 'timeout' | 'error' | 'cancelled' | 'user_corrected',
  category?: string | null,
  model?: string | null,
  detail?: string | null,
): Promise<EvoEpisode | null> {
  return invoke<EvoEpisode | null>('evo_record_outcome', {
    dir,
    sessionId,
    evidenceKey,
    verdict,
    category: category ?? null,
    model: model ?? null,
    detail: detail ?? null,
  });
}

export function evoStrategies(dir: string): Promise<EvoStrategy[]> {
  return invoke<EvoStrategy[]>('evo_strategies', { dir });
}

export function evoEpisodes(dir: string, limit = 25): Promise<EvoEpisode[]> {
  return invoke<EvoEpisode[]>('evo_episodes', { dir, limit });
}

export function evoEvolve(dir: string): Promise<EvoReport> {
  return invoke<EvoReport>('evo_evolve', { dir });
}

export function evoRollback(dir: string): Promise<EvoStrategy> {
  return invoke<EvoStrategy>('evo_rollback', { dir });
}

export function evoSkills(dir: string, botId?: string | null): Promise<EvoSkill[]> {
  return invoke<EvoSkill[]>('evo_skills', botId ? { dir, botId } : { dir });
}

export function evoShareSkill(
  dir: string,
  skillId: string,
  targetBotIds?: string[] | null,
): Promise<EvoSkill> {
  return invoke<EvoSkill>('evo_share_skill', {
    dir,
    skillId,
    targetBotIds: targetBotIds ?? null,
  });
}

export function evoEvaluate(
  dir: string,
  genomeJson: string,
  limit?: number | null,
): Promise<EvoEvaluationReport> {
  return invoke<EvoEvaluationReport>('evo_evaluate', {
    dir,
    genomeJson,
    limit: limit ?? null,
  });
}

export function harnessDynamicGoalGet(threadId: string): Promise<DynamicGoal | null> {
  return invoke<DynamicGoal | null>('harness_dynamic_goal_get', { threadId });
}

export function evoBanditReport(
  dir: string,
  goal?: string,
  context?: string,
): Promise<EvoBanditReport> {
  return invoke<EvoBanditReport>('evo_bandit_report', {
    dir,
    goal: goal ?? null,
    context: context ?? null,
  });
}

export function evoPromoteArm(dir: string, strategyId: string): Promise<EvoStrategy> {
  return invoke<EvoStrategy>('evo_promote_arm', { dir, strategyId });
}

export function evoCrossover(
  dir: string,
  parentA?: string | null,
  parentB?: string | null,
): Promise<EvoStrategy> {
  return invoke<EvoStrategy>('evo_crossover', {
    dir,
    parentA: parentA ?? null,
    parentB: parentB ?? null,
  });
}

export function evoSelections(dir: string, limit?: number | null): Promise<EvoSelectionRow[]> {
  return invoke<EvoSelectionRow[]>('evo_selections', { dir, limit: limit ?? null });
}

export function evoCanaryStart(
  dir: string,
  strategyId: string,
  fraction?: number | null,
): Promise<EvoCanary> {
  return invoke<EvoCanary>('evo_canary_start', {
    dir,
    strategyId,
    fraction: fraction ?? null,
  });
}

export function evoCanaryStop(dir: string): Promise<boolean> {
  return invoke<boolean>('evo_canary_stop', { dir });
}

export function evoCanary(dir: string): Promise<EvoCanary | null> {
  return invoke<EvoCanary | null>('evo_canary', { dir });
}

// Phase 13-19: the supervisor's intelligence surface. These are read-only
// reports plus review actions; nothing here applies a change by itself.
export interface EvoDiagnosticRow {
  cause: string;
  count: number;
}

export interface EvoPopulationMember {
  id: string;
  name: string;
  generation: number;
  trials: number;
  wins: number;
  success_rate: number;
  mean_duration_ms: number;
  tool_calls_per_solve: number;
}

export interface EvoPopulationSummary {
  generation: number;
  size: number;
  frontier: string[];
  best_success: string | null;
  success_spread: number;
}

export interface EvoExperimentArm {
  strategy_id: string;
  trials: number;
  successes: number;
  tokens: number;
}

export interface EvoExperiment {
  id: string;
  name: string;
  kind: string;
  status: string;
  arms: EvoExperimentArm[];
  min_trials: number;
  confidence: number;
  token_regression_cap: number;
}

export interface EvoProposal {
  id: string;
  scope: string;
  kind: string;
  title: string;
  rationale: string;
  payload: unknown;
  status: 'pending' | 'approved' | 'rejected';
  created_at_ms: number;
  updated_at_ms: number;
}

export interface EvoIntelligence {
  paused?: boolean;
  judged_sessions?: { session: string; outcome: string; duration_ms: number; tools: number }[];
  cache?: {
    turns: number;
    prompt_tokens: number;
    cached_tokens: number;
    hit_rate: number | null;
  } | null;
  calibration?: {
    samples: number;
    complexity_exact: number;
    complexity_over: number;
    complexity_under: number;
    matched_risks: number;
    failed_samples: number;
    failed_with_matched_risk: number;
    complexity_accuracy: number | null;
    risk_precision: number | null;
    risk_hit_rate: number | null;
    confidence: number | null;
  } | null;
  scope: string;
  diagnostics: EvoDiagnosticRow[];
  population: EvoPopulationSummary;
  frontier_members: EvoPopulationMember[];
  experiments: EvoExperiment[];
  proposals: EvoProposal[];
  pending_jobs: number;
  reports: Record<string, unknown>;
}

export interface EvoTickReport {
  skipped: boolean;
  ran: string[];
  failed: string[];
  proposals: number;
  queued: number;
}

export function evoSupervisorControl(dir: string, action: 'pause' | 'resume' | 'cancel'): Promise<number> {
  return invoke<number>('evo_supervisor_control', { dir, action });
}

export function evoSupervisorTick(dir: string): Promise<EvoTickReport> {
  return invoke<EvoTickReport>('evo_supervisor_tick', { dir });
}

export function evoIntelligence(dir: string): Promise<EvoIntelligence> {
  return invoke<EvoIntelligence>('evo_intelligence', { dir });
}

export function evoProposals(dir: string): Promise<EvoProposal[]> {
  return invoke<EvoProposal[]>('evo_proposals', { dir });
}

export function evoProposalDecide(id: string, approve: boolean): Promise<EvoProposal> {
  return invoke<EvoProposal>('evo_proposal_decide', { id, approve });
}

export interface EvoGenerationPlan {
  generation: number;
  elites: string[];
  mutation_slots: number;
  crossover_slots: number;
  exploration_slots: number;
  frontier: string[];
}

export function evoGenerationPlan(dir: string): Promise<EvoGenerationPlan> {
  return invoke<EvoGenerationPlan>('evo_generation_plan', { dir });
}

/** One scheduler pass over every scope with queued supervisor work. */
export function evoSupervisorTickAll(): Promise<[string, EvoTickReport][]> {
  return invoke<[string, EvoTickReport][]>('evo_supervisor_tick_all');
}

/**
 * Read or set cross-project lesson sharing. Off unless the person opts in;
 * pass no argument to read the current value.
 */
export function evoCrossProjectSharing(enabled?: boolean | null): Promise<boolean> {
  return invoke<boolean>('evo_cross_project_sharing', { enabled: enabled ?? null });
}
