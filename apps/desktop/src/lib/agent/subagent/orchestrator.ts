import { globalEventBus } from '../stream/event-bus';
import type { SubAgentTask, SubAgentResult, SubAgentProgress, SubAgentFinding } from './types';

type ProgressCallback = (progress: SubAgentProgress) => void;

/** Upper bound on sub-agents from one DAG stage running at once. */
const MAX_CONCURRENT_AGENTS = 5;

/** How often a headless run re-reads its persisted task record. */
const POLL_INTERVAL_MS = 1200;

const progressListeners = new Set<ProgressCallback>();
export function onSubAgentProgress(cb: ProgressCallback): () => void {
  progressListeners.add(cb);
  initBackendSubAgentEvents();
  return () => progressListeners.delete(cb);
}

function notifyProgress(progress: SubAgentProgress): void {
  globalEventBus.emit('agent-stream:sub_agent_progress', progress);
  for (const cb of progressListeners) {
    cb(progress);
  }
}

/**
 * Persistent subscribers for backend sub-agent runs. The harness bridge owns
 * the single set of Tauri subscriptions and republishes on the in-process bus,
 * so this listens to the bus instead of opening a second WebView listener for
 * the same event. Registered once; forwards every headless run's progress to
 * `progressListeners`, so the SubAgentDashboard and other UI stay live even
 * when no streaming session is active.
 */
let backendEventsInit = false;
export function initBackendSubAgentEvents(): void {
  if (backendEventsInit) return;
  backendEventsInit = true;

  // Legacy-shaped progress payload from the Rust runner.
  globalEventBus.on<Record<string, unknown>>('agent-stream:subagent_progress', (p) => {
    if (!p || typeof p.task_id !== 'string') return;
    const statusRaw = String(p.status ?? 'running');
    const status =
      statusRaw === 'completed' || statusRaw === 'failed' || statusRaw === 'running'
        ? statusRaw
        : statusRaw.toLowerCase() === 'completed'
          ? 'completed'
          : statusRaw.toLowerCase() === 'failed'
            ? 'failed'
            : 'running';
    notifyProgress({
      taskId: p.task_id as string,
      description: (p.description as string) ?? '',
      kind: (p.kind as SubAgentTask['kind']) ?? 'research',
      status,
      currentTool: (p.current_tool as string) ?? undefined,
      turnsUsed: (p.turns_used as number) ?? 0,
      timeMs: (p.time_ms as number) ?? 0,
      error: (p.error as string) ?? undefined,
    });
  });

  // Canonical lifecycle events (sub-agent-id keyed).
  for (const eventName of ['session.subagent.ended', 'session.subagent.failed'] as const) {
    globalEventBus.on<Record<string, unknown>>(eventName, (p) => {
      if (!p || typeof p.sub_agent_id !== 'string') return;
      notifyProgress({
        taskId: p.sub_agent_id as string,
        description: (p.goal as string) ?? '',
        kind: (p.kind as SubAgentTask['kind']) ?? 'research',
        status: eventName.endsWith('failed') ? 'failed' : 'completed',
        currentTool: (p.current_tool as string) ?? undefined,
        turnsUsed: (p.turns_used as number) ?? 0,
        timeMs: (p.time_ms as number) ?? 0,
        error: (p.error as string) ?? undefined,
      });
    });
  }
}

/**
 * Topological sort of tasks by stage, with dependency resolution.
 */
function groupByStage(tasks: SubAgentTask[]): SubAgentTask[][] {
  const stages = new Map<number, SubAgentTask[]>();
  for (const t of tasks) {
    const stage = t.stage ?? 0;
    if (!stages.has(stage)) stages.set(stage, []);
    stages.get(stage)!.push(t);
  }
  return Array.from(stages.entries())
    .sort(([a], [b]) => a - b)
    .map(([, ts]) => ts);
}

function getReadyTasks(pending: SubAgentTask[], completed: Set<string>): SubAgentTask[] {
  return pending.filter(
    (t) => !t.dependsOn || t.dependsOn.every((d) => completed.has(d)),
  );
}

/**
 * Master orchestrator: spawns sub-agents in DAG order with parallel execution.
 * Returns aggregated results in the order tasks were provided.
 *
 * Every task runs in the Rust backend (`swarm_run_sub_agent`): the loop, tool
 * dispatch, context bundle and memory commit are the backend's, and this
 * function only schedules the runs and maps their persisted results back.
 */
export async function executeSubAgentDag(
  tasks: SubAgentTask[],
  sandboxRoot: string,
  _parentMsgId: number,
  signal?: AbortSignal,
): Promise<SubAgentResult[]> {
  if (tasks.length === 0) return [];

  const sorted = [...tasks].sort((a, b) => (b.priority ?? 0) - (a.priority ?? 0));
  const stages = groupByStage(sorted);
  const allResults: SubAgentResult[] = [];
  const completedIds = new Set<string>();

  globalEventBus.emit('subagent:batch-start', {
    total: tasks.length,
    stages: stages.length,
    timestamp: Date.now(),
  });

  for (const stage of stages) {
    if (signal?.aborted) break;

    const pending = [...stage];
    while (pending.length > 0) {
      if (signal?.aborted) break;

      const ready = getReadyTasks(pending, completedIds);
      if (ready.length === 0) {
        console.warn('[SubAgent] Deadlock — breaking dependencies');
        break;
      }

      const batch = ready.slice(0, MAX_CONCURRENT_AGENTS);
      const batchResults = await Promise.allSettled(
        batch.map((task) => {
          notifyProgress({
            taskId: task.id,
            description: task.description,
            kind: task.kind,
            status: 'running',
            turnsUsed: 0,
            timeMs: 0,
          });
          return runSubAgentHeadless(sandboxRoot, task, signal);
        }),
      );

      for (let i = 0; i < batchResults.length; i++) {
        const r = batchResults[i];
        const task = batch[i];
        if (r.status === 'fulfilled') {
          allResults.push(r.value);
          completedIds.add(task.id);
          notifyProgress({
            taskId: task.id,
            description: task.description,
            kind: task.kind,
            status: r.value.success ? 'completed' : 'failed',
            turnsUsed: r.value.turnsUsed,
            timeMs: r.value.timeMs,
            error: r.value.error,
          });
        } else {
          allResults.push({
            taskId: task.id,
            success: false,
            output: '',
            summary: '',
            findings: [],
            modifiedFiles: [],
            tokensUsed: 0,
            turnsUsed: 0,
            timeMs: 0,
            error: r.reason?.message || 'Sub-agent failed unexpectedly',
          });
          completedIds.add(task.id);
          notifyProgress({
            taskId: task.id,
            description: task.description,
            kind: task.kind,
            status: 'failed',
            turnsUsed: 0,
            timeMs: 0,
            error: r.reason?.message || 'Sub-agent failed unexpectedly',
          });
        }
      }

      const doneIds = new Set(batch.map((t) => t.id));
      for (let i = pending.length - 1; i >= 0; i--) {
        if (doneIds.has(pending[i].id)) pending.splice(i, 1);
      }
    }
  }

  globalEventBus.emit('subagent:batch-complete', {
    total: allResults.length,
    timestamp: Date.now(),
  });

  return allResults;
}

/** A failed result, with the task id and the zeroed counters a failed run has. */
function failedResult(task: SubAgentTask, error: string, extra: Partial<SubAgentResult> = {}): SubAgentResult {
  return {
    taskId: task.id,
    success: false,
    output: '',
    summary: '',
    findings: [],
    modifiedFiles: [],
    tokensUsed: 0,
    turnsUsed: 0,
    timeMs: 0,
    error,
    ...extra,
  };
}

/**
 * Run one task headless in the Rust backend.
 *
 * `swarm_run_sub_agent` starts the run and returns its id immediately: the
 * loop, tool execution, context bundle and memory commit all live in Rust, and
 * the result is persisted to the project DB. This function therefore starts
 * the run and waits for its persisted record to settle, then maps that record
 * onto the frontend {@link SubAgentResult} shape.
 *
 * There is no per-turn stream to consume here. Progress reaches the UI over
 * `agent-stream:subagent_progress` / `session.subagent.*` (see
 * {@link initBackendSubAgentEvents}), and the final answer is only readable
 * once the task row is terminal. Cancellation is cooperative: aborting the
 * caller's signal asks the backend to stop the worker
 * (`swarm_cancel_sub_agent`), it does not kill the run locally.
 */
async function runSubAgentHeadless(
  sandboxRoot: string,
  task: SubAgentTask,
  signal?: AbortSignal,
): Promise<SubAgentResult> {
  if (signal?.aborted) return failedResult(task, 'Cancelled');

  const { runSubAgent, getSubAgentTask, cancelSubAgent } = await import('../../api/swarm');
  const { useStore } = await import('../../../store');
  const resp = await runSubAgent({
    dir: sandboxRoot,
    parentSessionId: task.parentSessionId,
    goal: task.description,
    kind: task.kind,
    targetFiles: task.targetFiles,
    // Named explicitly, or the backend resolves the provider from the store's
    // default row and a user configured for one provider silently gets another.
    provider: useStore.getState().profile?.aiEditApiProvider || undefined,
    maxTurns: task.maxTurns,
    timeoutMs: task.timeoutMs,
    model: task.model,
  });
  const subId = resp.sub_agent_id;

  return new Promise<SubAgentResult>((resolve) => {
    let settled = false;

    function finish(result: SubAgentResult): void {
      if (settled) return;
      settled = true;
      signal?.removeEventListener('abort', onAbort);
      resolve(result);
    }

    function onAbort(): void {
      // The backend owns the loop now, so the only way to stop it is to ask
      // it to. Failure to cancel is not fatal: the run still settles in the
      // backend, and the caller already got its cancellation answer.
      void cancelSubAgent(subId).catch(() => false);
      finish(failedResult(task, 'Cancelled'));
    }

    if (signal) {
      if (signal.aborted) {
        onAbort();
        return;
      }
      signal.addEventListener('abort', onAbort, { once: true });
    }

    const poll = async (): Promise<void> => {
      if (settled) return;
      const record = await getSubAgentTask(sandboxRoot, subId).catch(() => null);
      if (settled) return;
      if (record && record.status !== 'Running' && record.status !== 'Pending') {
        const r = record.result;
        if (!r) {
          finish(failedResult(task, 'Sub-agent finished without a result'));
          return;
        }
        finish({
          taskId: task.id,
          success: r.success,
          output: r.output,
          summary: r.summary,
          findings: r.findings.map((f) => ({
            type: (f.finding_type as SubAgentFinding['type']) || 'finding',
            description: f.description,
            file: f.file,
            details: f.details,
          })),
          modifiedFiles: r.modified_files,
          tokensUsed: r.tokens_used,
          turnsUsed: r.turns_used,
          timeMs: r.time_ms,
          error: r.error,
        });
        return;
      }
      setTimeout(() => { void poll(); }, POLL_INTERVAL_MS);
    };
    void poll();
  });
}

export type { SubAgentFinding, SubAgentProgress };
