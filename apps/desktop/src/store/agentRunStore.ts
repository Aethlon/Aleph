import { create } from 'zustand';
import { invoke, listen, type UnlistenFn } from '../lib/transport';
import { globalEventBus } from '../lib/agent/stream/event-bus';
import { initBackendSubAgentEvents } from '../lib/agent/subagent/orchestrator';
import { syncRequireToolApproval } from '../lib/api/permissions';
import type { SubAgentKind } from '../lib/agent/subagent/types';
import {
  runSubAgent,
  listSubAgentTasks,
  commitSubAgentMemory,
  dagDefine,
  dagExecute,
  dagStatus,
  dagCancel,
  type SubAgentFinding,
  type DagTaskSpec,
  type DagStatusResponse,
} from '../lib/api/swarm';
import { useHaruStore } from './haruStore';
import { useStore } from './index';

export type RunStatus = 'pending' | 'running' | 'completed' | 'failed' | 'retrying';

export interface AgentRun {
  id: string;
  dir: string;
  projectName: string;
  goal: string;
  kind: SubAgentKind | string;
  status: RunStatus;
  currentTool?: string;
  currentFile?: string;
  turnsUsed: number;
  timeMs: number;
  error?: string;
  summary?: string;
  findings?: SubAgentFinding[];
  modifiedFiles?: string[];
  parentSessionId?: string;
  startedAt: number;
  source: 'spawn' | 'dag' | 'load';
  dagId?: string;
}

/**
 * Authoritative "is this run live?" check for every UI surface.
 *
 * `refreshProject` rehydrates the durable `sub_agent_tasks` table (source
 * `load`). A process that stopped mid-run leaves a `Running` row behind, but
 * after the window reloads there is no live worker attached to it. Only a run
 * this window observed begin (an event/spawn source) may pulse, count as
 * running, or offer Abort. Durable rows stay visible as unconfirmed history.
 */
export function isConfirmedLiveRun(run: AgentRun): boolean {
  if (run.source === 'load') return false;
  return run.status === 'running' || run.status === 'pending' || run.status === 'retrying';
}

/** A durable row whose last recorded state was in-flight but is not live now. */
export function isStaleAgentRun(run: AgentRun): boolean {
  if (run.source !== 'load') return false;
  return run.status === 'running' || run.status === 'pending' || run.status === 'retrying';
}

/** Retained finished runs. Live runs are never evicted. */
export const AGENT_RUN_HISTORY_CAP = 20;
/** Retained finished DAGs. Running/pending DAGs are never evicted. */
export const AGENT_DAG_HISTORY_CAP = 10;

function isLiveRunStatus(status: RunStatus): boolean {
  return status === 'running' || status === 'pending' || status === 'retrying';
}

/**
 * Drop the oldest finished rows once `cap` is exceeded, preserving order and
 * keeping every live row. Returns the same array when nothing is evicted, so a
 * subscriber can use reference equality to decide whether to write back.
 */
function pruneFinished<T>(items: readonly T[], cap: number, isLive: (item: T) => boolean): T[] {
  let overflow = items.reduce((n, item) => n + (isLive(item) ? 0 : 1), 0) - cap;
  if (overflow <= 0) return items as T[];
  return items.filter((item) => {
    if (overflow > 0 && !isLive(item)) {
      overflow -= 1;
      return false;
    }
    return true;
  });
}

export function pruneAgentRuns(
  runs: readonly AgentRun[],
  cap: number = AGENT_RUN_HISTORY_CAP,
): AgentRun[] {
  return pruneFinished(runs, cap, (run) => isLiveRunStatus(run.status));
}

export function pruneAgentDags(
  dags: readonly DagRecord[],
  cap: number = AGENT_DAG_HISTORY_CAP,
): DagRecord[] {
  return pruneFinished(dags, cap, (dag) => dag.status === 'running' || dag.status === 'pending');
}

/**
 * Insert rehydrated rows without duplicating an id that a concurrent refresh
 * (or a live event) already put in the store. Returns the same array when
 * every fresh row is already known.
 */
export function mergeFreshRuns(
  runs: readonly AgentRun[],
  fresh: readonly AgentRun[],
): AgentRun[] {
  if (fresh.length === 0) return runs as AgentRun[];
  const known = new Set(runs.map((run) => run.id));
  const add = fresh.filter((run) => !known.has(run.id));
  return add.length ? [...add, ...runs] : (runs as AgentRun[]);
}

/** True when an event-only row (no dir yet) or a row in `projectPath` matches. */
export function runMatchesProject(dir: string, projectPath: string): boolean {
  if (!projectPath || !dir) return true;
  return dir.replace(/\\/g, '/').toLowerCase() === projectPath.replace(/\\/g, '/').toLowerCase();
}

export interface DagRecord {
  dagId: string;
  dir: string;
  projectName: string;
  goal: string;
  status: 'running' | 'completed' | 'failed' | 'pending' | 'cancelled';
  taskCount: number;
  stage: number;
  startedAt: number;
  error?: string;
  tasks: Record<string, { status: string; error?: string; subAgentId?: string; summary?: string }>;
  detail?: DagStatusResponse | null;
}

/**
 * A tool call the backend gate suspended on `CommandRisk::Confirm`. The Rust
 * side blocks the tool on a oneshot until `harness_respond_approval` lands
 * (or the 120s timeout denies it), so this queue is the only way the user can
 * unblock the run.
 */
export interface ToolApprovalRequest {
  approvalId: string;
  sessionId?: string;
  tool: string;
  resource: string;
  risk: string;
  reason: string;
  sentence: string;
  arguments: Record<string, unknown>;
  preview?: string | null;
  receivedAt: number;
}

interface AgentRunStore {
  runs: AgentRun[];
  dags: DagRecord[];
  approvals: ToolApprovalRequest[];
  ready: boolean;
  init: () => Promise<void>;
  spawnAgent: (opts: {
    dir: string;
    goal: string;
    kind: SubAgentKind;
    targetFiles?: string[];
    model?: string;
    parentSessionId?: string;
  }) => Promise<AgentRun | null>;
  launchPipeline: (opts: {
    dir: string;
    goal: string;
    model?: string;
    parentSessionId?: string;
  }) => Promise<string | null>;
  cancelDag: (dagId: string) => Promise<void>;
  refreshDagDetail: (dagId: string) => Promise<void>;
  refreshProject: (dir: string) => Promise<void>;
  retryRun: (run: AgentRun) => Promise<void>;
  commitMemory: (run: AgentRun) => Promise<void>;
  respondApproval: (approvalId: string, approved: boolean, alwaysAllow?: boolean) => Promise<void>;
  clearFinished: () => void;
}

/** Canonical `session.subagent.*` / `agent-stream:sub_agent_progress` payload. */
interface BackendSubAgentEvent {
  sub_agent_id?: string;
  task_id?: string;
  parent_session_id?: string;
  kind?: string;
  goal?: string;
  description?: string;
  status?: string;
  turns_used?: number;
  current_tool?: string | null;
  current_file?: string | null;
  time_ms?: number;
  error?: string | null;
  summary?: string | null;
  timestamp?: number;
}

function runStatusFrom(raw: string | undefined): RunStatus {
  switch ((raw ?? '').toLowerCase()) {
    case 'completed':
    case 'done':
      return 'completed';
    case 'failed':
    case 'error':
      return 'failed';
    case 'pending':
    case 'queued':
      return 'pending';
    case 'retrying':
      return 'retrying';
    default:
      return 'running';
  }
}

/** `swarm.dag.started` payload (see `backend/src/swarm/commands.rs`). */
interface DagStartedEvent {
  dag_id: string;
  status: string;
  stage: number;
  task_count: number;
  started_at_ms: number;
}

/** `swarm.dag.progress` payload. `error` only rides the failure publish, and
 *  `sub_agent_id` only the terminal one. */
interface DagProgressEvent {
  dag_id: string;
  stage: number;
  task_id: string;
  status: string;
  error?: string;
  sub_agent_id?: string;
}

/** `swarm.dag.completed` / `swarm.dag.failed` payload. `error` is not in the
 *  published JSON today; it is still read so a publish that adds it wins over
 *  the status already on the record. */
interface DagFinishedEvent {
  dag_id: string;
  status: string;
  task_count: number;
  completed: number;
  failed: number;
  error?: string | null;
}

let _init = false;
const _unlisteners: UnlistenFn[] = [];

function projectNameFor(dir: string): string {
  const p = useHaruStore.getState().projects.find((x) => x.path === dir);
  if (p) return p.name;
  return dir.split(/[/\\]/).pop() || 'Project';
}

function now(): number {
  return Date.now();
}

/** One pending-approval payload, in the shape the approval card renders. */
function toApprovalRequest(src: Record<string, unknown>): ToolApprovalRequest | null {
  const approvalId = String(src.approval_id ?? '');
  if (!approvalId) return null;
  return {
    approvalId,
    sessionId: src.session_id ? String(src.session_id) : undefined,
    tool: String(src.tool ?? 'tool'),
    resource: String(src.resource ?? ''),
    risk: String(src.risk ?? 'confirm'),
    reason: String(src.reason ?? ''),
    sentence: String(src.sentence ?? ''),
    arguments: (src.arguments as Record<string, unknown>) ?? {},
    preview: (src.preview as string | null) ?? null,
    receivedAt: now(),
  };
}

export const useAgentRunStore = create<AgentRunStore>((set, get) => ({
  runs: [],
  dags: [],
  approvals: [],
  ready: false,

  init: async () => {
    if (_init) return;
    _init = true;
    initBackendSubAgentEvents();

    // One upsert for every surface that can report a sub-agent: the legacy
    // snake-spelled progress event, the canonical `session.subagent.*`
    // lifecycle, and the frontend orchestrator's normalized `taskId` shape.
    // Before this, a delegate started by the Rust loop never entered the store
    // at all, so the transcript card said "Done" the instant the tool returned
    // while the worker was still running.
    const upsertSubAgentRun = (raw: BackendSubAgentEvent) => {
      const id = raw.sub_agent_id ?? raw.task_id ?? (raw as { taskId?: string }).taskId;
      if (!id) return;
      const existing = get().runs.find((run) => run.id === id);
      const status = runStatusFrom(raw.status);
      const terminal = status === 'completed' || status === 'failed';
      const next: AgentRun = {
        id,
        dir: existing?.dir ?? '',
        projectName: existing?.projectName ?? 'Sub-agent',
        goal: raw.goal ?? raw.description ?? existing?.goal ?? 'Sub-agent task',
        kind: raw.kind ?? existing?.kind ?? 'research',
        status,
        currentTool: terminal ? undefined : raw.current_tool ?? existing?.currentTool,
        currentFile: terminal ? undefined : raw.current_file ?? existing?.currentFile,
        turnsUsed: raw.turns_used ?? existing?.turnsUsed ?? 0,
        timeMs: raw.time_ms ?? existing?.timeMs ?? 0,
        error: raw.error ?? existing?.error,
        summary: raw.summary ?? existing?.summary,
        findings: existing?.findings,
        modifiedFiles: existing?.modifiedFiles,
        parentSessionId: raw.parent_session_id ?? existing?.parentSessionId,
        startedAt: existing?.startedAt ?? raw.timestamp ?? now(),
        source: existing?.source ?? 'spawn',
        dagId: existing?.dagId,
      };
      set((state) => ({
        runs: existing
          ? state.runs.map((run) => run.id === id ? next : run)
          : [next, ...state.runs],
        dags: state.dags.map((dag) => ({
          ...dag,
          tasks: {
            ...dag.tasks,
            ...(existing?.dagId
              ? { [existing.dagId]: { ...(dag.tasks[existing.dagId] ?? { status: 'running' }), status, subAgentId: id } }
              : {}),
          },
        })),
      }));
    };

    globalEventBus.on('agent-stream:sub_agent_progress', (payload) => {
      upsertSubAgentRun(payload as BackendSubAgentEvent);
    });
    for (const [eventName, status] of [
      ['session.subagent.started', 'running'],
      ['session.subagent.ended', 'completed'],
      ['session.subagent.failed', 'failed'],
    ] as const) {
      globalEventBus.on(eventName, (payload) => {
        upsertSubAgentRun({ ...(payload as BackendSubAgentEvent), status });
      });
    }

    // Tauri v2 rejects dots in event names - the backend sanitizes
    // `swarm.dag.*` to hyphens before emitting (event_bus.rs).
    const listenTo = async <T>(name: string, cb: (p: T) => void) => {
      try {
        _unlisteners.push(await listen<T>(name, cb));
      } catch (err) {
        console.error('[agent-runs] listen failed', name, err);
      }
    };

    // DAG lifecycle events
    await listenTo<DagStartedEvent>('swarm-dag-started', (p) => {
      if (!p?.dag_id) return;
      set((s) => {
        if (s.dags.some((d) => d.dagId === p.dag_id)) {
          return { dags: s.dags.map((d) => d.dagId === p.dag_id ? { ...d, status: 'running', taskCount: p.task_count ?? d.taskCount, startedAt: p.started_at_ms ?? d.startedAt } : d) };
        }
        return {
          dags: [
            {
              dagId: p.dag_id,
              dir: '',
              projectName: '—',
              goal: p.dag_id,
              status: 'running',
              taskCount: p.task_count ?? 0,
              stage: 0,
              startedAt: p.started_at_ms ?? now(),
              tasks: {},
            },
            ...s.dags,
          ],
        };
      });
    });

    await listenTo<DagProgressEvent>('swarm-dag-progress', (p) => {
      if (!p?.dag_id) return;
      set((s) => ({
        dags: s.dags.map((d) =>
          d.dagId === p.dag_id
            ? {
                ...d,
                stage: p.stage ?? d.stage,
                tasks: {
                  ...d.tasks,
                  [p.task_id]: { status: p.status ?? 'running', error: p.error, subAgentId: p.sub_agent_id },
                },
              }
            : d,
        ),
      }));
    });

    const finishDag = (p: DagFinishedEvent, failed: boolean) => {
      if (!p?.dag_id) return;
      set((s) => ({
        dags: s.dags.map((d) =>
          d.dagId === p.dag_id
            ? { ...d, status: failed ? 'failed' : 'completed', error: p.error ?? d.error, detail: (p as DagStatusResponse) || d.detail }
            : d,
        ),
      }));
      void get().refreshDagDetail(p.dag_id);
    };
    await listenTo<DagFinishedEvent>('swarm-dag-completed', (p) => finishDag(p, false));
    await listenTo<DagFinishedEvent>('swarm-dag-failed', (p) => finishDag(p, true));

    // Tool approvals from the Rust gate (`session.tool.approval_*`). The
    // harness bridge owns the single Tauri subscription and republishes on the
    // in-process bus, so this only tracks state - the decision is sent back
    // with `harness_respond_approval`.
    const approvalFields = (ev: unknown): Record<string, unknown> => {
      const obj = (typeof ev === 'object' && ev !== null ? ev : {}) as Record<string, unknown>;
      const inner = typeof obj.payload === 'object' && obj.payload !== null
        ? (obj.payload as Record<string, unknown>)
        : {};
      return { ...inner, ...obj };
    };

    globalEventBus.on('session.tool.approval_pending', (ev: unknown) => {
      const request = toApprovalRequest(approvalFields(ev));
      if (!request) return;
      set((s) => ({
        approvals: [...s.approvals.filter((a) => a.approvalId !== request.approvalId), request],
      }));
    });

    globalEventBus.on('session.tool.approval_resolved', (ev: unknown) => {
      const src = approvalFields(ev);
      const approvalId = String(src.approval_id ?? '');
      if (!approvalId) return;
      set((s) => ({ approvals: s.approvals.filter((a) => a.approvalId !== approvalId) }));
    });

    // The event above is the fast path; this is the one that cannot miss. A
    // tool blocks on the gate until the pending map no longer names it, and a
    // prompt nobody can see is indistinguishable from a hung agent.
    const pollPendingApprovals = async () => {
      try {
        const pending = await invoke<Record<string, unknown>[]>('permission_pending_approvals');
        const requests = pending
          .map(toApprovalRequest)
          .filter((request): request is ToolApprovalRequest => request !== null);
        set((s) => {
          const previous = new Map(s.approvals.map((a) => [a.approvalId, a]));
          const merged = requests.map((request) => ({
            ...request,
            receivedAt: previous.get(request.approvalId)?.receivedAt ?? request.receivedAt,
          }));
          const unchanged =
            merged.length === s.approvals.length &&
            merged.every((request) => previous.has(request.approvalId));
          return unchanged ? s : { approvals: merged };
        });
      } catch {
        // Older backend, or the window is closing.
      }
    };
    if (typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window) {
      // The gate lives in Rust and cannot read this window's preference.
      void syncRequireToolApproval().catch(() => {});
      void pollPendingApprovals();
      window.setInterval(() => { void pollPendingApprovals(); }, 1500);
    }

    set({ ready: true });
  },

  refreshDagDetail: async (dagId: string) => {
    try {
      const detail = await dagStatus(dagId);
      set((s) => ({
        dags: s.dags.map((d) => (d.dagId === dagId ? { ...d, detail } : d)),
      }));
    } catch { /* ignore */ }
  },

  spawnAgent: async ({ dir, goal, kind, targetFiles, model, parentSessionId }) => {
    try {
      const resp = await runSubAgent({
        dir,
        parentSessionId: parentSessionId ?? 'ui-panel',
        goal,
        kind,
        targetFiles: targetFiles ?? [],
        // Sub-agents must run on the provider the user actually selected. Without
        // this the backend resolved them from the encrypted store's default
        // row, so a user on Groq got sub-agents silently billed to OpenAI.
        provider: useStore.getState().profile?.aiEditApiProvider || undefined,
        model,
        buildContext: true,
      });
      if (!resp?.sub_agent_id) return null;
      const run: AgentRun = {
        id: resp.sub_agent_id,
        dir,
        projectName: projectNameFor(dir),
        goal,
        kind: resp.kind ?? kind,
        status: 'running',
        turnsUsed: 0,
        timeMs: 0,
        parentSessionId,
        startedAt: now(),
        source: 'spawn',
      };
      set((s) => ({ runs: [run, ...s.runs] }));
      return run;
    } catch (e) {
      console.error('spawnAgent failed', e);
      return null;
    }
  },

  launchPipeline: async ({ dir, goal, model, parentSessionId }) => {
    const dagId = `dag-${Date.now().toString(36)}`;
    const suffix = goal.slice(0, 40);
    const tasks: DagTaskSpec[] = [
      { id: 'research', description: `Research: ${suffix}`, kind: 'research' },
      { id: 'plan', description: `Plan: ${suffix}`, kind: 'plan', depends_on: ['research'], max_turns: 8 },
      { id: 'edit', description: `Implement: ${suffix}`, kind: 'edit', depends_on: ['plan'], max_turns: 24 },
      { id: 'verify', description: `Verify: ${suffix}`, kind: 'verify', depends_on: ['edit'], max_turns: 12 },
    ];
    try {
      await dagDefine(dagId, tasks);
      await dagExecute(dir, dagId, parentSessionId ?? 'ui-panel', {
        provider: useStore.getState().profile?.aiEditApiProvider || undefined,
        model,
      });
      set((s) => ({
        dags: [
          {
            dagId,
            dir,
            projectName: projectNameFor(dir),
            goal,
            status: 'running',
            taskCount: tasks.length,
            stage: 0,
            startedAt: now(),
            tasks: {},
          },
          ...s.dags,
        ],
      }));
      return dagId;
    } catch (e) {
      console.error('launchPipeline failed', e);
      return null;
    }
  },

  cancelDag: async (dagId: string) => {
    try {
      await dagCancel(dagId);
      set((s) => ({
        dags: s.dags.map((d) => (d.dagId === dagId ? { ...d, status: 'cancelled' } : d)),
      }));
    } catch { /* ignore */ }
  },

  refreshProject: async (dir: string) => {
    if (!dir) return;
    try {
      const records = await listSubAgentTasks(dir);
      // A backend delegate may already be live from `session.subagent.*`
      // events; the persisted row must enrich that run, not add a second one.
      const existingById = new Map(get().runs.map((run) => [run.id, run]));
      const fresh: AgentRun[] = [];
      for (const rec of records) {
        const existing = existingById.get(rec.sub_agent_id);
        if (existing) {
          set((state) => ({
            runs: state.runs.map((run) => run.id === rec.sub_agent_id
              ? {
                  ...run,
                  dir: run.dir || dir,
                  projectName: run.projectName === 'Sub-agent' ? projectNameFor(dir) : run.projectName,
                  summary: run.summary ?? rec.result?.summary,
                  findings: run.findings ?? rec.result?.findings,
                  modifiedFiles: run.modifiedFiles ?? rec.result?.modified_files,
                  error: run.error ?? rec.result?.error,
                  parentSessionId: run.parentSessionId ?? rec.parent_session_id,
                }
              : run),
          }));
          continue;
        }
        const status: RunStatus =
          rec.status === 'Completed' ? 'completed' : rec.status === 'Failed' ? 'failed' : rec.status === 'Running' ? 'running' : 'pending';
        fresh.push({
          id: rec.sub_agent_id,
          dir,
          projectName: projectNameFor(dir),
          goal: rec.goal_description || rec.sub_agent_id,
          kind: rec.kind,
          status,
          turnsUsed: rec.turns_used ?? 0,
          timeMs: rec.result?.time_ms ?? 0,
          error: rec.result?.error,
          summary: rec.result?.summary,
          findings: rec.result?.findings,
          modifiedFiles: rec.result?.modified_files,
          parentSessionId: rec.parent_session_id,
          startedAt: rec.created_at_ms ?? now(),
          source: 'load',
        });
      }
      // Two refreshes can overlap (project switch + panel mount). The first
      // one's rows are already in the store by the time the second resolves,
      // so re-check at insertion instead of only at the start of the call.
      if (fresh.length) set((s) => {
        const runs = mergeFreshRuns(s.runs, fresh);
        return runs === s.runs ? s : { runs };
      });
    } catch { /* ignore */ }
  },

  retryRun: async (run) => {
    set((s) => ({ runs: s.runs.map((r) => (r.id === run.id ? { ...r, status: 'retrying' } : r)) }));
    await get().spawnAgent({
      dir: run.dir,
      goal: run.goal,
      kind: (run.kind as SubAgentKind) || 'research',
      targetFiles: run.modifiedFiles,
      parentSessionId: run.parentSessionId,
    });
  },

  commitMemory: async (run) => {
    try {
      await commitSubAgentMemory(run.dir, run.id);
    } catch (e) {
      console.error('commitMemory failed', e);
    }
  },

  respondApproval: async (approvalId, approved, alwaysAllow = false) => {
    const request = get().approvals.find((a) => a.approvalId === approvalId);
    // Drop it from the queue immediately: the backend owns the real decision,
    // and a stale row would let the user answer a request that already timed
    // out.
    set((s) => ({ approvals: s.approvals.filter((a) => a.approvalId !== approvalId) }));
    if (!request) return;
    try {
      if (approved && alwaysAllow) {
        // Persist the rule first so the very next identical call is allowed
        // without another prompt; a failed save only costs one more prompt.
        await invoke('permission_save_rule', {
          action: request.tool,
          resource: request.resource,
          effect: 'allow',
        }).catch((e) => console.warn('[approvals] always-allow rule not saved', e));
      }
      await invoke('harness_respond_approval', {
        sessionId: request.sessionId ?? '',
        approvalId,
        approved,
      });
    } catch (e) {
      // Nothing to undo - the tool call stays denied until the backend's
      // timeout, which is the fail-closed direction.
      console.error('[approvals] respond failed', e);
    }
  },

  clearFinished: () => {
    set((s) => ({
      runs: pruneAgentRuns(s.runs, 0),
      dags: pruneAgentDags(s.dags, 0),
    }));
  },
}));

// The store is a long-lived console: sub-agent runs and DAGs accumulate for the
// whole session. Evict the oldest finished rows on every write (live rows are
// kept), so memory cannot grow with the number of tasks ever run.
useAgentRunStore.subscribe((s) => {
  const runs = pruneAgentRuns(s.runs);
  const dags = pruneAgentDags(s.dags);
  if (runs !== s.runs || dags !== s.dags) useAgentRunStore.setState({ runs, dags });
});

// Ensure listeners are attached once at module load
void useAgentRunStore.getState().init();
