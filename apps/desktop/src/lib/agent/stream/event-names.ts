/**
 * Canonical event-name mirror of `backend/src/events.rs`.
 *
 * The Rust registry is the single source of truth. This module is a generated-
 * style hand mirror of it: every name below is the exact string the backend
 * publishes, and nothing may be edited here without editing
 * `backend/src/events.rs` in the same change.
 *
 * ## Why it exists
 *
 * `harness-bridge.ts` rewrites bus names to Tauri names by hand, and four
 * other files carry their own `listen()` tables. A typo in any of them is
 * invisible: `listen('session-step-endd')` returns a clean unsubscribe
 * function and simply never fires. Naming the strings once, as constants, means
 * a rename is a single edit that a reviewer can diff against the backend.
 *
 * ## The two name spaces
 *
 * - **Bus name** — the protocol. Dotted (`session.step.started`). This is what
 *   `globalEventBus` uses and what the daemon's SSE stream reports.
 * - **Tauri name** — what `listen()` matches. Produced from the bus name by
 *   replacing `.` with `-` and nothing else, so colons survive
 *   (`haru:search.hits` -> `haru:search-hits`, not `haru-search-hits`) and
 *   literal hyphens are left alone (`agent-stream:error` is unchanged).
 *
 * `tauriName()` below is that rewrite. Use it for dynamic families so the
 * transformation is never re-derived by hand.
 *
 * Nothing here is wired up yet; consumers migrate when they are ready to. This
 * module imports nothing, so it cannot create an import cycle.
 */

/** Legacy agent-stream protocol. Identical on the bus and in Tauri (no dots). */
export const AGENT_STREAM = {
  ERROR: 'agent-stream:error',
  FILE_CHANGED: 'agent-stream:file_changed',
  FINISH: 'agent-stream:finish',
  IMPACT_CHECK: 'agent-stream:impact_check',
  INTENT: 'agent-stream:intent',
  MEMORY_UPDATED: 'agent-stream:memory_updated',
  PHASE_ENTERED: 'agent-stream:phase_entered',
  PLAN_EXPIRED: 'agent-stream:plan_expired',
  PLAN_PENDING: 'agent-stream:plan_pending',
  PLANFLOW: 'agent-stream:planflow',
  PLANFLOW_STEP: 'agent-stream:planflow_step',
  QUEUE_FULL: 'agent-stream:queue_full',
  QUEUED: 'agent-stream:queued',
  QUEUED_STARTED: 'agent-stream:queued_started',
  REASONING_DELTA: 'agent-stream:reasoning_delta',
  STEP_FINISH: 'agent-stream:step_finish',
  /**
   * Sub-agent progress, snake spelling (`swarm/tools.rs`).
   *
   * Distinct from `SUB_AGENT_PROGRESS` below, and neither is deprecated: two
   * frontend surfaces listen for one each.
   */
  SUBAGENT_PROGRESS: 'agent-stream:subagent_progress',
  /** Sub-agent progress, word spelling (the sub-agent runner). */
  SUB_AGENT_PROGRESS: 'agent-stream:sub_agent_progress',
  TASK_DONE: 'agent-stream:task_done',
  TEXT_DELTA: 'agent-stream:text_delta',
  TOOL_APPROVAL_PENDING: 'agent-stream:tool_approval_pending',
  TOOL_APPROVAL_RESOLVED: 'agent-stream:tool_approval_resolved',
  TOOL_CALL_END: 'agent-stream:tool_call_end',
  TOOL_CALL_START: 'agent-stream:tool_call_start',
  VERIFICATION_FAILED: 'agent-stream:verification_failed',
} as const;

/**
 * Canonical session protocol. Dotted on the bus, hyphenated in Tauri.
 *
 * There is no `session.step.failed` and no `session.usage`: a failed turn is
 * reported as `session.error` plus a terminal `agent-stream:error`.
 */
export const SESSION = {
  ERROR: 'session.error',
  FINISH: 'session.finish',
  IMPACT_GATE: 'session.impact.gate',
  INSTRUCTIONS_UPDATED: 'session.instructions.updated',
  INTENT: 'session.intent',
  LOOP_ALTERNATING: 'session.loop.alternating',
  LOOP_SEMANTIC: 'session.loop.semantic',
  MEMORY_REFRESHED: 'session.memory.refreshed',
  MEMORY_UPDATED: 'session.memory.updated',
  COMPACTION_STARTED: 'session.compaction.started',
  COMPACTION_ENDED: 'session.compaction.ended',
  CONTEXT_SNAPSHOT: 'session.context.snapshot',
  CONTEXT_TRUNCATED: 'session.context.truncated',
  PHASE_ENTERED: 'session.phase.entered',
  PROVIDER_BACKOFF: 'session.provider.backoff',
  PROVIDER_CANCELLED: 'session.provider.cancelled',
  PROVIDER_RESPONDED: 'session.provider.responded',
  PROVIDER_STALL: 'session.provider.stall',
  PROVIDER_STREAMING: 'session.provider.streaming',
  PROVIDER_WAITING: 'session.provider.waiting',
  PLANFLOW_READY: 'session.planflow.ready',
  PLAN_AWAITING: 'session.plan.awaiting',
  PLAN_APPROVED: 'session.plan.approved',
  PLAN_REJECTED: 'session.plan.rejected',
  PLAN_EXPIRED: 'session.plan.expired',
  REASONING_DELTA: 'session.reasoning.delta',
  REASONING_ENDED: 'session.reasoning.ended',
  /** Run recovery activity (provider retry, context reduction, repair, ...).
   *  Published with a literal in `run_loop.rs`; mirrored here for the bridge
   *  and the runtime timeline. */
  RUN_RECOVERY: 'session.run.recovery',
  STEER_DELIVERED: 'session.steer.delivered',
  STEER_QUEUED: 'session.steer.queued',
  STEER_UNDELIVERED: 'session.steer.undelivered',
  STEP_ENDED: 'session.step.ended',
  STEP_STARTED: 'session.step.started',
  SUBAGENT_STARTED: 'session.subagent.started',
  SUBAGENT_PROGRESS: 'session.subagent.progress',
  SUBAGENT_ENDED: 'session.subagent.ended',
  SUBAGENT_FAILED: 'session.subagent.failed',
  TEXT_DELTA: 'session.text.delta',
  TEXT_ENDED: 'session.text.ended',
  TODOS_UPDATED: 'session.todos.updated',
  TOOL_APPROVAL_PENDING: 'session.tool.approval_pending',
  TOOL_BLOCKED: 'session.tool.blocked',
  TOOL_FAILED: 'session.tool.failed',
  TOOL_STARTED: 'session.tool.started',
  TOOL_SUCCESS: 'session.tool.success',
  VERIFICATION_FAILED: 'session.verification.failed',
  VERIFICATION_PASSED: 'session.verification.passed',
} as const;

/** Sub-agent swarm / pipeline DAG execution. */
export const SWARM = {
  DAG_STARTED: 'swarm.dag.started',
  DAG_PROGRESS: 'swarm.dag.progress',
  DAG_COMPLETED: 'swarm.dag.completed',
  DAG_FAILED: 'swarm.dag.failed',
} as const;

/** Harness world-state deltas. Agents observe these; they never own them. */
export const WORLD = {
  SESSION_UPSERT: 'world.session.upsert',
  SESSION_UPDATE: 'world.session.update',
  DAG_UPSERT: 'world.dag.upsert',
  DAG_UPDATE: 'world.dag.update',
} as const;

/** Language servers. WebView-only: these never reach the SSE stream. */
export const LSP = {
  LOG: 'lsp-log',
  SEMANTIC_REFRESH: 'lsp-semantic-refresh',
  DIAGNOSTICS: 'lsp-diagnostics',
  NOTIFICATION: 'lsp-notification',
  EXITED: 'lsp-exited',
  DID_SAVE: 'lsp-did-save',
  /** Managed-server download / install phase machine. */
  DL_STATUS: 'lsp-dl-status',
  /** Manual install progress. */
  INSTALL_PROGRESS: 'lsp-install-progress',
  /** Shared sink for the LSP and Zed diagnostic providers. */
  DIAGNOSTICS_UPDATED: 'diagnostics-updated',
} as const;

/** Workspace indexer. WebView-only. */
export const INDEXING = {
  PROGRESS: 'indexing-progress',
  ERROR: 'indexing-error',
  DONE: 'indexing-done',
} as const;

/** Planflow (plan -> execute). */
export const PLANFLOW = {
  RUN_FINISHED: 'planflow.run.finished',
  STEP_STARTED: 'planflow.step.started',
  STEP_FINISHED: 'planflow.step.finished',
  STEP_FAILED: 'planflow.step.failed',
} as const;

/** Scheduled & chat-triggered tasks. */
export const SCHEDULED_TASK = {
  UPDATED: 'scheduled.task.updated',
  TRIGGERED: 'scheduled.task.triggered',
} as const;

/** Durable background jobs. The terminal statuses double as dynamic names. */
export const BACKGROUND_JOB = {
  STARTED: 'background.job.started',
  COMPLETED: 'background.job.completed',
  FAILED: 'background.job.failed',
  CANCELLED: 'background.job.cancelled',
} as const;

/** ARK Quality Gate. Payloads are shaped by `backend/src/quality/events.rs`. */
export const QUALITY = {
  CHECK_STARTED: 'quality.check.started',
  CHECK_COMPLETED: 'quality.check.completed',
  VIOLATION: 'quality.violation',
} as const;

/**
 * Bus names the runtime timeline projects into `runtimeEventStore`.
 *
 * These already have their own conversation handling (`quality.*` feeds the
 * Quality review panel, `session.run.recovery` the live recovery pill); the
 * timeline is an additive history, not a second handler. Names are referenced
 * from the registries above so a rename stays one edit.
 */
export const RUNTIME_PROJECTION: readonly string[] = [
  QUALITY.CHECK_STARTED,
  QUALITY.CHECK_COMPLETED,
  QUALITY.VIOLATION,
  SESSION.RUN_RECOVERY,
  SESSION.INSTRUCTIONS_UPDATED,
  SESSION.CONTEXT_SNAPSHOT,
  SESSION.COMPACTION_STARTED,
  SESSION.COMPACTION_ENDED,
  SESSION.CONTEXT_TRUNCATED,
  SESSION.MEMORY_UPDATED,
  SESSION.MEMORY_REFRESHED,
  SESSION.PROVIDER_WAITING,
  SESSION.PROVIDER_BACKOFF,
  SESSION.PROVIDER_STALL,
  SESSION.PROVIDER_RESPONDED,
  SESSION.PROVIDER_CANCELLED,
  SESSION.SUBAGENT_STARTED,
  SESSION.SUBAGENT_ENDED,
  SESSION.SUBAGENT_FAILED,
  AGENT_STREAM.MEMORY_UPDATED,
];

/**
 * Application chrome. Colons are load-bearing: the dot -> hyphen rewrite
 * leaves them alone, which is why these reach `listen()` as
 * `haru:search-hits` rather than `haru-search-hits`.
 */
export const HARU = {
  SEARCH_HITS: 'haru:search.hits',
  SEARCH_PROGRESS: 'haru:search.progress',
  /** First-run onboarding needs to open. WebView-only. */
  FIRST_RUN: 'haru:first-run',
} as const;

/** Process / tooling telemetry. All WebView-only. */
export const SYSTEM = {
  /** Main-process CPU / memory sample for the status bar. */
  METRICS: 'sys-metrics',
  /** Raised just before a panic unwind, for the crash reporter. */
  CRASH_IMMINENT: 'crash-imminent',
  /** Memory pressure from the backend resource limiter. */
  RESOURCE_ALERT: 'resource-alert',
  /** Multiplexed Debug Adapter Protocol channel: `{sessionId, event, body}`. */
  DAP_EVENT: 'dap-event',
  /** MCP server set changed on disk. */
  MCP_RELOADED: 'mcp-reloaded',
} as const;

/** Every registered bus name, in the backend's domain order. */
export const ALL: readonly string[] = [
  ...Object.values(AGENT_STREAM),
  ...Object.values(SESSION),
  ...Object.values(SWARM),
  ...Object.values(WORLD),
  ...Object.values(LSP),
  ...Object.values(INDEXING),
  ...Object.values(PLANFLOW),
  ...Object.values(SCHEDULED_TASK),
  ...Object.values(BACKGROUND_JOB),
  ...Object.values(QUALITY),
  ...Object.values(HARU),
  ...Object.values(SYSTEM),
] as const;

/**
 * Bus name -> Tauri event name: replace every `.` with `-` and change nothing
 * else. Mirrors `events::to_tauri_name`.
 *
 * Do not widen this to a general sanitiser. Tauri permits `:`, `_` and `-`
 * already, and the frontend's `listen()` tables are written against exactly
 * this transformation.
 */
export function tauriName(busName: string): string {
  return busName.replace(/\./g, '-');
}

/** Tauri event name -> bus name, for the one-off reverse lookups. */
export function busName(tauriEventName: string): string {
  for (const name of ALL) {
    if (tauriName(name) === tauriEventName) return name;
  }
  return tauriEventName.replace(/-/g, '.');
}

// -- Dynamic families --------------------------------------------------------

/** Batched terminal output for the classic pty. */
export const ptyData = (sessionId: string): string => `pty-data-${sessionId}`;
/** OSC 7 working-directory change. */
export const ptyCwd = (sessionId: string): string => `pty-cwd-${sessionId}`;
/** OSC 133 `D` command marker. */
export const ptyCommandDone = (sessionId: string): string => `pty-command-done-${sessionId}`;
/** Incremental pilot output chunk. */
export const pilotCommandOutput = (messageId: number | string): string =>
  `pilot-command-output-${messageId}`;
/** Terminal pilot result. */
export const pilotCommandDone = (messageId: number | string): string =>
  `pilot-command-done-${messageId}`;
/** Raw chunk for the Zed terminal. */
export const terminalOutput = (sessionId: string): string => `terminal:output:${sessionId}`;
/** The reaper sweep found an exited terminal. */
export const terminalExited = (sessionId: string): string => `terminal-exited:${sessionId}`;
/** One multiplexed channel per orchestration run. */
export const orchestrator = (taskId: number | string): string => `orchestrator:${taskId}`;
/** `session.subagent.<stage>` for `started | progress | ended | failed`. */
export const sessionSubagent = (stage: string): string => `session.subagent.${stage}`;
/** `background.job.<status>`. */
export const backgroundJob = (status: string): string => `background.job.${status}`;
