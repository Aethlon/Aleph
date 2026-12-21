import { invoke } from '../transport';

/** Task → Dispatch → Message/Gate supervision control plane. */

export type SupervisionTaskStatus = 'queued' | 'running' | 'blocked' | 'done' | 'failed';
export type DispatchStatus = 'running' | 'paused' | 'completed' | 'failed';

export interface SupervisionTask {
  id: string;
  project_dir: string;
  parent_thread_id: string | null;
  /** Harness run/session that delegated the work, when known. */
  parent_run_id: string | null;
  title: string;
  description: string;
  kind: string;
  status: SupervisionTaskStatus | string;
  worktree: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface SupervisionDispatch {
  id: string;
  task_id: string;
  sub_agent_id: string;
  worktree: string | null;
  status: DispatchStatus | string;
  started_at_ms: number;
  ended_at_ms: number | null;
  summary: string | null;
  error: string | null;
  changed_files: string[];
}

export interface SupervisionMessage {
  id: string;
  task_id: string;
  dispatch_id: string | null;
  kind: string;
  body: string;
  read: boolean;
  created_at_ms: number;
}

export interface SupervisionGate {
  id: string;
  task_id: string;
  dispatch_id: string | null;
  title: string;
  reason: string;
  status: 'pending' | 'approved' | 'denied' | string;
  decision_note: string | null;
  created_at_ms: number;
  resolved_at_ms: number | null;
}

export interface SupervisionBoard {
  tasks: SupervisionTask[];
  dispatches: SupervisionDispatch[];
  messages: SupervisionMessage[];
  gates: SupervisionGate[];
}

/** Durable delivery row for a settled worker: did the parent thread get it? */
export type InboxStatus =
  | 'pending'
  | 'claimed'
  | 'notified'
  | 'queued'
  | 'delivered'
  | 'cancelled'
  | 'failed'
  | 'unassigned';

export interface SupervisionInboxEntry {
  id: string;
  dispatch_id: string;
  task_id: string;
  project_dir: string;
  parent_thread_id: string | null;
  parent_run_id: string | null;
  status: InboxStatus | string;
  outcome: 'completed' | 'failed' | 'cancelled' | string;
  summary: string | null;
  error: string | null;
  changed_files: string[];
  body: string;
  claimed_by: string | null;
  claimed_at_ms: number | null;
  attempts: number;
  delivered_at_ms: number | null;
  delivered_to: string | null;
  last_error: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export function supervisionCreateTask(opts: {
  projectDir: string;
  parentThreadId?: string;
  title: string;
  description: string;
  kind?: string;
  worktree?: string;
}): Promise<SupervisionTask> {
  return invoke<SupervisionTask>('supervision_create_task', {
    projectDir: opts.projectDir,
    parentThreadId: opts.parentThreadId ?? null,
    title: opts.title,
    description: opts.description,
    kind: opts.kind ?? 'edit',
    worktree: opts.worktree ?? null,
  });
}

export function supervisionBoard(projectDir?: string): Promise<SupervisionBoard> {
  return invoke<SupervisionBoard>('supervision_board', {
    projectDir: projectDir ?? null,
  });
}

/** Durable delivery rows, newest first; `failed` carries `last_error`. */
export function supervisionInbox(opts?: {
  projectDir?: string;
  parentThreadId?: string;
  limit?: number;
}): Promise<SupervisionInboxEntry[]> {
  return invoke<SupervisionInboxEntry[]>('supervision_inbox', {
    projectDir: opts?.projectDir ?? null,
    parentThreadId: opts?.parentThreadId ?? null,
    limit: opts?.limit ?? null,
  });
}

export function supervisionDispatch(
  taskId: string,
  opts?: { worktree?: string; provider?: string; model?: string },
): Promise<SupervisionDispatch> {
  return invoke<SupervisionDispatch>('supervision_dispatch', {
    taskId,
    worktree: opts?.worktree ?? null,
    provider: opts?.provider ?? null,
    model: opts?.model ?? null,
  });
}

export function supervisionPauseWorker(taskId: string): Promise<void> {
  return invoke<void>('supervision_pause_worker', { taskId });
}

export function supervisionResumeWorker(taskId: string): Promise<void> {
  return invoke<void>('supervision_resume_worker', { taskId });
}

/** Stop live workers of a task and drop its pending parent deliveries. */
export function supervisionCancelTask(taskId: string): Promise<void> {
  return invoke<void>('supervision_cancel_task', { taskId });
}

export function supervisionSendMessage(
  taskId: string,
  kind: string,
  body: string,
  dispatchId?: string,
): Promise<SupervisionMessage> {
  return invoke<SupervisionMessage>('supervision_send_message', {
    taskId,
    dispatchId: dispatchId ?? null,
    kind,
    body,
  });
}

export function supervisionRequestGate(opts: {
  taskId: string;
  dispatchId?: string;
  title: string;
  reason: string;
}): Promise<SupervisionGate> {
  return invoke<SupervisionGate>('supervision_request_gate', {
    taskId: opts.taskId,
    dispatchId: opts.dispatchId ?? null,
    title: opts.title,
    reason: opts.reason,
  });
}

export function supervisionResolveGate(
  gateId: string,
  approved: boolean,
  note?: string,
): Promise<SupervisionGate> {
  return invoke<SupervisionGate>('supervision_resolve_gate', {
    gateId,
    approved,
    note: note ?? null,
  });
}

export function supervisionWorkerDone(opts: {
  taskId: string;
  dispatchId: string;
  success: boolean;
  summary: string;
  error?: string;
  changedFiles?: string[];
}): Promise<void> {
  return invoke<void>('supervision_worker_done', {
    taskId: opts.taskId,
    dispatchId: opts.dispatchId,
    success: opts.success,
    summary: opts.summary,
    error: opts.error ?? null,
    changedFiles: opts.changedFiles ?? null,
  });
}
