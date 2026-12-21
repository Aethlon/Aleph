import { invoke } from '../transport';

export type ScheduleTrigger =
  | 'interval'
  | 'every'
  | 'at'
  | 'daily'
  | 'on_chat'
  | 'manual'
  | 'cron'
  | 'event'
  | 'webhook';

/** Aleph automation vocabulary for the stored trigger kind. */
export type ScheduleTriggerKind =
  | 'every'
  | 'at'
  | 'daily'
  | 'on_chat'
  | 'manual'
  | 'cron'
  | 'event'
  | 'webhook';

/** What to do when a recurring slot was missed while offline. */
export type MissedRunPolicy = 'skip' | 'catch_up';

export interface ScheduledTask {
  id: string;
  dir: string;
  name: string;
  prompt: string;
  trigger: ScheduleTrigger;
  trigger_kind?: ScheduleTriggerKind | string | null;
  interval_minutes: number;
  daily_time?: string | null;
  chat_pattern?: string | null;
  enabled: boolean;
  worktree: boolean;
  provider?: string | null;
  model?: string | null;
  created_at_ms: number;
  updated_at_ms: number;
  next_run_at_ms?: number | null;
  last_run_at_ms?: number | null;
  last_status?: string | null;
  last_session_id?: string | null;
  run_count: number;
  workflow_json?: string | null;
  /** Specialist that owns the run: haru | pr-review | bug-hunter | code-review. */
  agent?: string | null;
  /** Crew bot id or name that owns the run; null/undefined runs the generic agent. */
  bot_id?: string | null;
  trigger_at_ms?: number | null;
  expires_at_ms?: number | null;
  timeout_ms?: number | null;
  last_outcome?: string | null;
  status?: string | null;
  /** 5-field cron expression (`minute hour day month weekday`) for cron triggers. */
  cron_expr?: string | null;
  /** `local` | `utc` | fixed offset like `+02:00` / `-05:30`. */
  timezone?: string | null;
  /** `skip` (default) | `catch_up`. */
  missed_run_policy?: MissedRunPolicy | string | null;
  /** When true a fire records `dry_run` without starting a run. */
  dry_run?: boolean;
  /** Event-name substring (or `*`) for event triggers. */
  event_pattern?: string | null;
  /** Shared token matched by `scheduledTasksWebhook`. */
  webhook_token?: string | null;
  /** Durable deadline for the active run (epoch ms). */
  timeout_at_ms?: number | null;
  /** Server-checked wake gate: branch-head | file-hash | pr-checks. */
  watch_gate?: WakeGateKind | string | null;
  watch_target?: string | null;
  watch_last_value?: string | null;
  watch_checked_at_ms?: number | null;
  watch_error?: string | null;
  wake_budget_per_day?: number;
  wakes_today?: number;
  wake_day?: string | null;
}

export type WakeGateKind = 'branch-head' | 'file-hash' | 'pr-checks';

export interface ScheduledTaskRun {
  id: string;
  task_id: string;
  started_at_ms: number;
  finished_at_ms?: number | null;
  outcome: string;
  detail?: string | null;
  session_id?: string | null;
  dry_run: boolean;
  created_at_ms: number;
}

export interface CreateScheduledTaskInput {
  id?: string;
  dir: string;
  name?: string;
  prompt: string;
  trigger?: ScheduleTrigger;
  trigger_kind?: ScheduleTriggerKind | string;
  interval_minutes?: number;
  daily_time?: string;
  chat_pattern?: string;
  enabled?: boolean;
  worktree?: boolean;
  provider?: string;
  model?: string;
  workflow_json?: string;
  agent?: string;
  bot_id?: string | null;
  cron_expr?: string | null;
  timezone?: string | null;
  missed_run_policy?: MissedRunPolicy;
  dry_run?: boolean;
  event_pattern?: string | null;
  webhook_token?: string | null;
}

export interface UpsertScheduledTaskInput {
  id?: string;
  dir: string;
  name?: string;
  prompt: string;
  trigger?: ScheduleTrigger;
  trigger_kind?: ScheduleTriggerKind | string;
  trigger_at_ms?: number | null;
  interval_minutes?: number;
  daily_time?: string;
  chat_pattern?: string;
  expires_at_ms?: number | null;
  timeout_ms?: number | null;
  enabled?: boolean;
  worktree?: boolean;
  provider?: string;
  model?: string;
  workflow_json?: string;
  agent?: string;
  bot_id?: string | null;
  cron_expr?: string | null;
  timezone?: string | null;
  missed_run_policy?: MissedRunPolicy;
  dry_run?: boolean;
  event_pattern?: string | null;
  webhook_token?: string | null;
}

export function scheduledTasksList(dir?: string): Promise<ScheduledTask[]> {
  return invoke<ScheduledTask[]>('scheduled_tasks_list', { dir });
}

export function scheduledTasksCreate(input: CreateScheduledTaskInput): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('scheduled_tasks_create', { input });
}

export function scheduledTasksCreateAutomation(
  input: UpsertScheduledTaskInput,
): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('scheduled_tasks_create_automation', { input });
}

export function scheduledTasksToggle(id: string, enabled: boolean): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('scheduled_tasks_toggle', { id, enabled });
}

/**
 * Set or clear a task's wake gate. A gated task only wakes the model when the
 * observed value changes; `null` gate restores an ordinary schedule.
 */
export function scheduledTaskSetGate(
  id: string,
  gate: WakeGateKind | null,
  target: string | null,
  wakeBudgetPerDay?: number,
): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('scheduled_task_set_gate', {
    id,
    gate,
    target,
    wakeBudgetPerDay,
  });
}

export function scheduledTasksDelete(id: string): Promise<boolean> {
  return invoke<boolean>('scheduled_tasks_delete', { id });
}

export function scheduledTasksRunNow(id: string, dryRun?: boolean): Promise<ScheduledTask> {
  return invoke<ScheduledTask>(
    'scheduled_tasks_run_now',
    dryRun === undefined ? { id } : { id, dryRun },
  );
}

/** Fire enabled event-triggered tasks whose pattern matches `event` (or `*`). */
export function scheduledTasksFireEvent(
  event: string,
  payload?: string,
  dir?: string,
): Promise<ScheduledTask[]> {
  return invoke<ScheduledTask[]>('scheduled_tasks_fire_event', { event, payload, dir });
}

/** Fire the enabled webhook task matching `token`, with an optional payload. */
export function scheduledTasksWebhook(token: string, payload?: string): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('scheduled_tasks_webhook', { token, payload });
}

/** Trigger history newest-first, optionally scoped to one task (max 200 rows). */
export function scheduledTasksHistory(
  taskId?: string,
  limit?: number,
): Promise<ScheduledTaskRun[]> {
  return invoke<ScheduledTaskRun[]>('scheduled_tasks_history', { taskId, limit });
}

export type ParsedScheduleCommand =
  | { kind: 'open_tasks' }
  | {
      kind: 'create';
      trigger: ScheduleTrigger;
      interval_minutes?: number;
      daily_time?: string;
      chat_pattern?: string;
      prompt: string;
    };

/**
 * Parse `/schedule ...` entered in regular chat into either opening the
 * Schedules UI or immediately creating an interval, daily, manual, or `on_chat`
 * scheduled task. Returns `null` when the input is free-form prose so the agent
 * can handle it with `schedule_task`.
 */
export function parseScheduleSlashCommand(raw: string): ParsedScheduleCommand | null {
  const trimmed = raw.trim();
  if (!/^\/schedule(?:\s|$)/i.test(trimmed)) return null;
  const rest = trimmed.replace(/^\/schedule\s*/i, '').trim();
  if (!rest || /^(list|show|open|tasks)$/i.test(rest)) {
    return { kind: 'open_tasks' };
  }

  // `/schedule every 15m <prompt>` or `/schedule 30m <prompt>` / `/schedule every 2h <prompt>`
  const intervalMatch = rest.match(
    /^(?:every\s+)?(\d+)\s*(m|min|mins|minute|minutes|h|hr|hrs|hour|hours|d|day|days)\s+(.+)$/i,
  );
  if (intervalMatch) {
    const qty = Math.max(1, parseInt(intervalMatch[1], 10) || 1);
    const unit = intervalMatch[2].toLowerCase();
    const mult = unit.startsWith('h') ? 60 : unit.startsWith('d') ? 1440 : 1;
    const prompt = intervalMatch[3].trim();
    if (prompt) {
      return {
        kind: 'create',
        trigger: 'interval',
        interval_minutes: Math.min(10_080, qty * mult),
        prompt,
      };
    }
  }

  // `/schedule daily 09:30 <prompt>` or `/schedule daily <prompt>`
  const dailyWithTime = rest.match(/^daily\s+(\d{1,2}:\d{2})\s+(.+)$/i);
  if (dailyWithTime) {
    return {
      kind: 'create',
      trigger: 'daily',
      daily_time: dailyWithTime[1],
      prompt: dailyWithTime[2].trim(),
    };
  }
  const dailyOnly = rest.match(/^daily\s+(.+)$/i);
  if (dailyOnly) {
    return {
      kind: 'create',
      trigger: 'daily',
      daily_time: '09:00',
      prompt: dailyOnly[1].trim(),
    };
  }

  // `/schedule on-chat [when <pattern>:] <prompt>` or `/schedule chat <prompt>`
  const onChatPattern = rest.match(/^(?:on[-_\s]?chat|chat)\s+(?:when\s+|match\s+)?["']([^"']+)["']\s*:?\s+(.+)$/i);
  if (onChatPattern) {
    return {
      kind: 'create',
      trigger: 'on_chat',
      chat_pattern: onChatPattern[1].trim(),
      prompt: onChatPattern[2].trim(),
    };
  }
  const onChatSimple = rest.match(/^(?:on[-_\s]?chat|chat)\s+(.+)$/i);
  if (onChatSimple) {
    return {
      kind: 'create',
      trigger: 'on_chat',
      prompt: onChatSimple[1].trim(),
    };
  }

  // `/schedule manual <prompt>`
  const manualMatch = rest.match(/^manual\s+(.+)$/i);
  if (manualMatch) {
    return {
      kind: 'create',
      trigger: 'manual',
      prompt: manualMatch[1].trim(),
    };
  }

  return null;
}

export function formatScheduleLabel(task: ScheduledTask): string {
  if (task.trigger === 'on_chat') {
    return task.chat_pattern ? `On chat (${task.chat_pattern})` : 'On every regular chat';
  }
  if (task.trigger === 'daily') {
    return `Daily at ${task.daily_time || '09:00'}`;
  }
  if (task.trigger === 'manual') {
    return 'Manual run';
  }
  if (task.trigger === 'at') {
    return 'One-shot';
  }
  if (task.trigger === 'cron') {
    const tz = task.timezone ? ` (${task.timezone})` : '';
    return `Cron ${task.cron_expr || ''}${tz}`.trim();
  }
  if (task.trigger === 'event') {
    return `On event (${task.event_pattern || '*'})`;
  }
  if (task.trigger === 'webhook') {
    return 'Webhook';
  }
  const mins = task.interval_minutes;
  if (mins >= 1440 && mins % 1440 === 0) {
    const days = mins / 1440;
    return `Every ${days}d`;
  }
  if (mins >= 60 && mins % 60 === 0) {
    const hrs = mins / 60;
    return `Every ${hrs}h`;
  }
  return `Every ${mins}m`;
}
