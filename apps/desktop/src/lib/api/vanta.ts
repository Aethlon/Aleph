import { invoke } from '../transport';

// --- Vanta world state (read-only) -----------------------------------------
//
// Vanta is HARU's world-state engine: the code graph, agent registry, resource
// claims, policy rules and the durable event log. Every command here is
// inspect-only — the UI may observe the world, but the agent runtime owns
// mutating it. That split is deliberate: a UI that can mint claims is a UI that
// can deadlock a parallel run.
//
// Every wrapper degrades to an empty/None result when no Vanta service is open
// for the directory, so the caller falls back to the legacy `world_get_state`
// view instead of rendering an error.

/** One registered world agent. */
export interface VantaAgentView {
  agent_id: string;
  role: string;
  /**
   * Best-effort lifecycle. Vanta's own `AgentStatus` is four states wide, so
   * several HARU lifecycles collapse onto it — `lifecycle_candidates` is the
   * honest list of what this agent could be.
   */
  lifecycle: string;
  lifecycle_candidates: string[];
  capabilities: string[];
  /** `{ resource: number, path: string | null }` — path is null for an unindexed file. */
  claims: VantaClaimView[];
  breached_limits: string[];
}

/** A live resource claim. More than one agent in `agents` means contention. */
export interface VantaClaimView {
  resource: number;
  path: string | null;
  agents: string[];
}

export interface VantaIndexView {
  files: number;
  symbols: number;
  edges: number;
  approx_bytes: number;
  revision: number;
}

export interface VantaRuleView {
  kind: string;
  scope: string;
  detail: string | null;
}

export interface VantaTaskView {
  id: number;
  summary: string;
  assignee: string | null;
  state: 'pending' | 'running' | 'done' | 'failed' | 'cancelled' | string;
}

export interface VantaWorldView {
  root: string | null;
  revision: number;
  summary: string;
  agents: VantaAgentView[];
  /** World tasks: what each registered agent is working on. */
  tasks?: VantaTaskView[];
  claims: VantaClaimView[];
  /** The subset of `claims` with more than one holder. */
  conflicts: VantaClaimView[];
  rules: VantaRuleView[];
  index: VantaIndexView;
  event_histogram: Record<string, number>;
  recent_events: unknown[];
}

export interface VantaContextResult {
  /** False when Vanta has no service for the directory, or the query failed. */
  available: boolean;
  text: string;
  /** Token estimate over the underlying data, before rendering. */
  data_tokens?: number;
  /** Token estimate over the rendered markdown — what actually reaches the model. */
  text_tokens?: number;
  /** Sections present in the package but omitted from the render, by name. */
  dropped?: string[];
  error?: string;
}

export interface VantaClaimsResult {
  claims: VantaClaimView[];
  conflicts: VantaClaimView[];
}

const UNKNOWN_DIR = '';

/** Full world state for a project, or null when Vanta is not running for it. */
export function vantaWorldState(dir: string): Promise<VantaWorldView | null> {
  return invoke<VantaWorldView | null>('vanta_world_state', { dir: dir || UNKNOWN_DIR });
}

/**
 * Open the Vanta service for a project. Everything else in this module answers
 * "unavailable" until this succeeds, so this is the call that has to be made
 * first. Idempotent — a second call returns the already-open service without
 * reopening it, and a failed open is not cached, so a project on a
 * not-yet-mounted drive recovers on the next attempt.
 *
 * Throws if the directory is missing or the store cannot be opened. Callers
 * should treat that as non-fatal.
 */
export function vantaBootstrap(dir: string, readOnly?: boolean): Promise<VantaWorldView> {
  return invoke<VantaWorldView>('vanta_bootstrap', {
    dir: dir || UNKNOWN_DIR,
    readOnly: readOnly ?? null,
  });
}

/** Drop a project's Vanta service. The store file is left on disk. */
export function vantaShutdown(dir: string): Promise<boolean> {
  return invoke<boolean>('vanta_shutdown', { dir: dir || UNKNOWN_DIR });
}

/** Index statistics only — cheap enough to poll. */
export function vantaIndexStats(dir: string): Promise<VantaIndexView | null> {
  return invoke<VantaIndexView | null>('vanta_index_stats', { dir: dir || UNKNOWN_DIR });
}

/** Recent world events, newest first. The backend clamps the limit. */
export function vantaRecentEvents(dir: string, limit?: number): Promise<unknown[]> {
  return invoke<unknown[]>('vanta_recent_events', { dir: dir || UNKNOWN_DIR, limit: limit ?? null });
}

/** Live claims, plus the contended subset. */
export function vantaClaims(dir: string): Promise<VantaClaimsResult> {
  return invoke<VantaClaimsResult>('vanta_claims', { dir: dir || UNKNOWN_DIR });
}

/**
 * Resolve a symbol name and render a `ContextPackage` as prompt text, with
 * token accounting. `name` is matched against the index — Vanta has no
 * free-text planner, so an unresolvable name still returns the world state,
 * rules and claims.
 */
export function vantaContext(dir: string, name: string, includeContent?: boolean): Promise<VantaContextResult> {
  return invoke<VantaContextResult>('vanta_context', {
    dir: dir || UNKNOWN_DIR,
    name,
    includeContent: includeContent ?? null,
  });
}

/** The capability catalogue, so the UI can render a permission matrix without hardcoding it. */
export function vantaCapabilities(): Promise<string[]> {
  return invoke<string[]>('vanta_capabilities');
}

// -- selectors --------------------------------------------------------------

/** True when the world state is usable (service open, not an empty shell). */
export function vantaIsActive(world: VantaWorldView | null): boolean {
  return world !== null && (world.agents.length > 0 || world.index.files > 0);
}

/** Agents currently holding more than one resource — the ones to watch. */
export function contendedAgents(world: VantaWorldView | null): VantaAgentView[] {
  if (!world) return [];
  return world.agents.filter((a) => a.claims.length > 1);
}

/** Index size as a human string. */
export function formatIndexSize(index: VantaIndexView | null): string {
  if (!index) return '—';
  const mb = index.approx_bytes / (1024 * 1024);
  if (mb >= 1) return `${mb.toFixed(1)} MB`;
  return `${Math.round(index.approx_bytes / 1024)} KB`;
}
