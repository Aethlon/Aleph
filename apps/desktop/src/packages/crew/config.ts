/**
 * The Crew package configuration.
 *
 * This is the "dynamic package" contract: the view is a renderer, and what a
 * bot card shows, what a detail page lists, which sections exist and which
 * actions each row offers are all described here. Adding a bot field or an
 * action is a change to this file - not a new component.
 *
 * Actions carry their own `run`, implemented against the pure client, so the
 * generic action bar stays dumb: it renders whatever this file declares.
 */

import type { Icon } from '@phosphor-icons/react';
import {
  ArrowClockwiseIcon as RefreshIcon,
  ArrowCounterClockwiseIcon as RetryIcon,
  BrainIcon,
  ChartBarIcon,
  CopyIcon,
  CpuIcon,
  LightningIcon,
  PlayIcon,
  PowerIcon,
  ShieldCheckIcon,
  TrashIcon,
  XCircleIcon,
} from '@phosphor-icons/react';
import * as api from './client';
import { modelLabel } from './format';
import { isLocalAgent } from './local';
import {
  isLiveTask,
  triggerScheduleLabel,
  type CrewAgent,
  type CrewTask,
  type CrewTrigger,
} from './types';

// ---------------------------------------------------------------------------
// Field schema
// ---------------------------------------------------------------------------

/** How a field value is rendered by the generic field renderer. */
export type CrewFieldFormat =
  | 'text'
  | 'mono'
  | 'code'
  | 'status'
  | 'relative-time'
  | 'timestamp'
  | 'count';

/** One labelled value on a card or detail section. */
export interface CrewFieldConfig<T> {
  id: string;
  label: string;
  /** Read the value from the entity. Empty values are hidden when asked. */
  value: (entity: T) => string | number | null | undefined;
  format?: CrewFieldFormat;
  /** Omit the row entirely when the value is empty (default for detail). */
  hideWhenEmpty?: boolean;
  /** Span the full row in a two-column grid. */
  wide?: boolean;
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/** What an action may use besides the entity it acts on. */
export interface CrewActionContext {
  /** Reload the roster and the selected agent. */
  refresh: () => void | Promise<void>;
  /** Reload the selected agent's task list. */
  refreshTasks?: () => void | Promise<void>;
  /** Reload the trigger list. */
  refreshTriggers?: () => void | Promise<void>;
  /** One-line feedback in the view's own notice strip. */
  notify: (message: string, tone?: 'info' | 'error') => void;
  /** Ask before a destructive action; returns true to proceed. */
  confirm?: (message: string) => boolean;
}

/** One row/card action. */
export interface CrewActionConfig<T> {
  id: string;
  label: string;
  icon: Icon;
  tone?: 'default' | 'danger';
  /** Only render when this returns true (default: always). */
  visible?: (entity: T) => boolean;
  /** Render disabled (busy, already running, ...). */
  disabled?: (entity: T) => boolean;
  /** Ask this question first; the generic bar uses `ctx.confirm`. */
  confirm?: string;
  run: (entity: T, ctx: CrewActionContext) => Promise<void>;
}

const confirmWith = (ctx: CrewActionContext, message?: string): boolean =>
  message ? (ctx.confirm ? ctx.confirm(message) : true) : true;

// ---------------------------------------------------------------------------
// Agent fields, sections and actions
// ---------------------------------------------------------------------------

export const AGENT_CARD_FIELDS: readonly CrewFieldConfig<CrewAgent>[] = [
  {
    id: 'role',
    label: 'Role',
    value: (agent) => agent.description,
    hideWhenEmpty: true,
    wide: true,
  },
  {
    id: 'model',
    label: 'Model',
    value: (agent) => modelLabel(agent.provider, agent.model),
    format: 'mono',
  },
  {
    id: 'status',
    label: 'Status',
    value: (agent) => agent.status || 'unknown',
    format: 'status',
  },
  {
    id: 'activity',
    label: 'Last activity',
    value: (agent) => agent.last_run_at_ms || agent.updated_at_ms || agent.created_at_ms,
    format: 'relative-time',
  },
];

export const AGENT_DETAIL_FIELDS: readonly CrewFieldConfig<CrewAgent>[] = [
  { id: 'status', label: 'Status', value: (agent) => agent.status || 'unknown', format: 'status' },
  {
    id: 'source',
    label: 'Source',
    value: (agent) => (isLocalAgent(agent) ? 'Local device' : 'Aleph server'),
    format: 'mono',
  },
  { id: 'kind', label: 'Kind', value: (agent) => agent.kind, hideWhenEmpty: true, format: 'mono' },
  { id: 'provider', label: 'Provider', value: (agent) => agent.provider, hideWhenEmpty: true, format: 'mono' },
  { id: 'model', label: 'Model', value: (agent) => agent.model, hideWhenEmpty: true, format: 'mono' },
  { id: 'cwd', label: 'Working directory', value: (agent) => agent.cwd, hideWhenEmpty: true, format: 'mono', wide: true },
  { id: 'parent', label: 'Parent agent', value: (agent) => agent.parent_id, hideWhenEmpty: true, format: 'mono' },
  { id: 'max-turns', label: 'Max turns', value: (agent) => agent.max_turns ?? null, hideWhenEmpty: true, format: 'count' },
  { id: 'last-run', label: 'Last run', value: (agent) => agent.last_run_at_ms, hideWhenEmpty: true, format: 'relative-time' },
  { id: 'created', label: 'Created', value: (agent) => agent.created_at_ms, format: 'timestamp' },
  { id: 'updated', label: 'Updated', value: (agent) => agent.updated_at_ms, format: 'timestamp' },
];

/** The ordered centre column. A section `kind` is the one thing that needs a
 *  renderer; everything inside it is config. */
export type CrewDetailSectionConfig =
  | { id: string; kind: 'composer' | 'tasks' | 'events'; title: string };

export const AGENT_DETAIL_SECTIONS: readonly CrewDetailSectionConfig[] = [
  { id: 'composer', kind: 'composer', title: 'Send a prompt' },
  { id: 'tasks', kind: 'tasks', title: 'Run history' },
  { id: 'events', kind: 'events', title: 'Live events' },
];

// ---------------------------------------------------------------------------
// Right-hand bot panel
// ---------------------------------------------------------------------------

/** One section in the bot's side panel. Adding a section is a config entry. */
export type CrewPanelSectionKind = 'memory' | 'permissions' | 'routines' | 'model' | 'usage';

export interface CrewPanelSectionConfig {
  id: string;
  /** Short tab label. */
  label: string;
  /** Heading inside the panel body. */
  title: string;
  icon: Icon;
  kind: CrewPanelSectionKind;
  /** One line of context under the heading. */
  intro?: string;
}

export const AGENT_MEMORY_FIELDS: readonly CrewFieldConfig<CrewAgent>[] = [
  { id: 'role', label: 'Role', value: (agent) => agent.description, hideWhenEmpty: true, wide: true },
  { id: 'updated', label: 'Instructions updated', value: (agent) => agent.updated_at_ms, format: 'relative-time' },
];

export const AGENT_PERMISSION_FIELDS: readonly CrewFieldConfig<CrewAgent>[] = [
  { id: 'status', label: 'Status', value: (agent) => agent.status || 'unknown', format: 'status' },
  { id: 'scope', label: 'Works inside', value: (agent) => agent.cwd, hideWhenEmpty: true, format: 'mono', wide: true },
  {
    id: 'permission-level',
    label: 'Permission level',
    value: (agent) => agent.permission_level,
    hideWhenEmpty: true,
    format: 'mono',
  },
  {
    id: 'allowed-tools',
    label: 'Allowed tools',
    value: (agent) => agent.allowed_tools?.join(', '),
    hideWhenEmpty: true,
    format: 'mono',
    wide: true,
  },
  {
    id: 'denied-tools',
    label: 'Denied tools',
    value: (agent) => agent.denied_tools?.join(', '),
    hideWhenEmpty: true,
    format: 'mono',
    wide: true,
  },
];

export const AGENT_MODEL_FIELDS: readonly CrewFieldConfig<CrewAgent>[] = [
  { id: 'provider', label: 'Provider', value: (agent) => agent.provider, hideWhenEmpty: true, format: 'mono' },
  { id: 'model', label: 'Model', value: (agent) => agent.model, hideWhenEmpty: true, format: 'mono' },
  { id: 'parent', label: 'Parent bot', value: (agent) => agent.parent_id, hideWhenEmpty: true, format: 'mono' },
  { id: 'created', label: 'Joined', value: (agent) => agent.created_at_ms, format: 'timestamp' },
];

/** Run totals for one bot, summed from its task list. */
export interface CrewUsage {
  runs: number;
  live: number;
  turns: number;
  toolCalls: number;
  filesChanged: number;
  insertions: number;
  deletions: number;
}

export function summarizeUsage(tasks: readonly CrewTask[]): CrewUsage {
  return tasks.reduce<CrewUsage>(
    (total, task) => ({
      runs: total.runs + 1,
      live: total.live + (isLiveTask(task) ? 1 : 0),
      turns: total.turns + (task.turns || 0),
      toolCalls: total.toolCalls + (task.tool_calls || 0),
      filesChanged: total.filesChanged + (task.files_changed || 0),
      insertions: total.insertions + (task.insertions || 0),
      deletions: total.deletions + (task.deletions || 0),
    }),
    { runs: 0, live: 0, turns: 0, toolCalls: 0, filesChanged: 0, insertions: 0, deletions: 0 },
  );
}

export const USAGE_FIELDS: readonly CrewFieldConfig<CrewUsage>[] = [
  { id: 'runs', label: 'Runs', value: (usage) => usage.runs, format: 'count' },
  { id: 'live', label: 'Live now', value: (usage) => usage.live, format: 'count' },
  { id: 'turns', label: 'Turns', value: (usage) => usage.turns, format: 'count' },
  { id: 'tools', label: 'Tool calls', value: (usage) => usage.toolCalls, format: 'count' },
  { id: 'files', label: 'Files changed', value: (usage) => usage.filesChanged, format: 'count' },
  { id: 'diff', label: 'Lines', value: (usage) => `+${usage.insertions} −${usage.deletions}`, format: 'mono', wide: true },
];

export const AGENT_PANEL_SECTIONS: readonly CrewPanelSectionConfig[] = [
  {
    id: 'memory',
    label: 'Memory',
    title: 'What it remembers',
    icon: BrainIcon,
    kind: 'memory',
    intro: 'The standing instructions this bot carries into every run.',
  },
  {
    id: 'permissions',
    label: 'Permissions',
    title: 'What it may touch',
    icon: ShieldCheckIcon,
    kind: 'permissions',
    intro: 'Approvals still go through Aleph\'s permission gate.',
  },
  {
    id: 'routines',
    label: 'Routines',
    title: 'When it runs itself',
    icon: LightningIcon,
    kind: 'routines',
    intro: 'Schedules, webhooks and manual fires for this bot.',
  },
  {
    id: 'model',
    label: 'Model',
    title: 'What it thinks with',
    icon: CpuIcon,
    kind: 'model',
  },
  {
    id: 'usage',
    label: 'Usage',
    title: 'What it has spent',
    icon: ChartBarIcon,
    kind: 'usage',
    intro: 'Totals across the runs loaded for this bot.',
  },
];

const DELETE_AGENT_CONFIRM =
  'Delete this agent? Its profile is removed from the Aleph server.';
const DELETE_LOCAL_PROFILE_CONFIRM =
  'Delete this local Crew profile? It is removed from this device.';

export const AGENT_ACTIONS: readonly CrewActionConfig<CrewAgent>[] = [
  {
    id: 'refresh',
    label: 'Refresh',
    icon: RefreshIcon,
    run: async (_agent, ctx) => {
      await ctx.refresh();
      await ctx.refreshTasks?.();
      await ctx.refreshTriggers?.();
    },
  },
  {
    id: 'toggle-status',
    label: 'Enable or disable',
    icon: PowerIcon,
    run: async (agent, ctx) => {
      if (isLocalAgent(agent)) {
        const current =
          agent.enabled ?? agent.status.trim().toLowerCase() === 'enabled';
        const next = !current;
        await api.localUpdateBot(agent.id, { enabled: next });
        ctx.notify(`${agent.name} is now ${next ? 'enabled' : 'disabled'}.`);
      } else {
        const next = agent.status.trim().toLowerCase() === 'active' ? 'disabled' : 'active';
        await api.crewUpdateAgent(agent.id, { status: next });
        ctx.notify(`${agent.name} is now ${next}.`);
      }
      await ctx.refresh();
    },
  },
  {
    id: 'copy-prompt',
    label: 'Copy system prompt',
    icon: CopyIcon,
    visible: (agent) => agent.system_prompt.trim().length > 0,
    run: async (agent, ctx) => {
      try {
        await navigator.clipboard.writeText(agent.system_prompt);
        ctx.notify('System prompt copied.');
      } catch {
        ctx.notify('Clipboard is unavailable.', 'error');
      }
    },
  },
  {
    id: 'delete',
    label: 'Delete agent',
    icon: TrashIcon,
    tone: 'danger',
    confirm: DELETE_AGENT_CONFIRM,
    run: async (agent, ctx) => {
      if (isLocalAgent(agent)) {
        if (!confirmWith(ctx, DELETE_LOCAL_PROFILE_CONFIRM)) return;
        await api.localDeleteBot(agent.id);
        ctx.notify(`${agent.name} was deleted.`);
      } else {
        if (!confirmWith(ctx, DELETE_AGENT_CONFIRM)) return;
        await api.crewDeleteAgent(agent.id);
        ctx.notify(`${agent.name} was deleted.`);
      }
      await ctx.refresh();
    },
  },
];

// ---------------------------------------------------------------------------
// Task fields and actions
// ---------------------------------------------------------------------------

export const TASK_FIELDS: readonly CrewFieldConfig<CrewTask>[] = [
  { id: 'status', label: 'Status', value: (task) => task.status, format: 'status' },
  { id: 'kind', label: 'Kind', value: (task) => task.kind, hideWhenEmpty: true, format: 'mono' },
  { id: 'created', label: 'Started', value: (task) => task.created_at_ms, format: 'relative-time' },
  {
    id: 'metrics',
    label: 'Work',
    value: (task) =>
      `${task.turns} turns · ${task.tool_calls} tools · ${task.files_changed} files (+${task.insertions} −${task.deletions})`,
    format: 'mono',
    wide: true,
  },
  { id: 'summary', label: 'Summary', value: (task) => task.summary, hideWhenEmpty: true, wide: true },
  { id: 'error', label: 'Error', value: (task) => task.error, hideWhenEmpty: true, wide: true },
  { id: 'artifact', label: 'Artifact', value: (task) => task.artifact, hideWhenEmpty: true, wide: true, format: 'mono' },
  {
    id: 'tokens',
    label: 'Tokens',
    value: (task) =>
      task.source === 'local' &&
      (task.prompt_tokens != null || task.completion_tokens != null)
        ? `${task.prompt_tokens ?? 0} in · ${task.completion_tokens ?? 0} out`
        : null,
    hideWhenEmpty: true,
    format: 'mono',
  },
  {
    id: 'cost',
    label: 'Cost',
    value: (task) =>
      task.source === 'local' && task.cost_usd != null
        ? `$${task.cost_usd.toFixed(4)}`
        : null,
    hideWhenEmpty: true,
    format: 'mono',
  },
  {
    id: 'retry-of',
    label: 'Retry of',
    value: (task) => (task.source === 'local' ? task.retry_of : null),
    hideWhenEmpty: true,
    format: 'mono',
  },
];

const RETRYABLE_LOCAL_STATUSES = ['failed', 'error', 'cancelled', 'canceled'];

export const TASK_ACTIONS: readonly CrewActionConfig<CrewTask>[] = [
  {
    id: 'cancel',
    label: 'Cancel run',
    icon: XCircleIcon,
    tone: 'danger',
    visible: (task) => isLiveTask(task),
    run: async (task, ctx) => {
      if (task.source === 'local') {
        const cancelled = await api.localCancelTask(task.id);
        if (cancelled) {
          ctx.notify(`Cancel requested for ${task.id}.`);
        } else {
          ctx.notify(`No live run to cancel for ${task.id}.`, 'error');
        }
      } else {
        await api.crewCancelTask(task.id);
        ctx.notify(`Cancel requested for ${task.id}.`);
      }
      await ctx.refreshTasks?.();
    },
  },
  {
    id: 'retry',
    label: 'Retry run',
    icon: RetryIcon,
    visible: (task) =>
      task.source === 'local' &&
      RETRYABLE_LOCAL_STATUSES.includes(task.status.trim().toLowerCase()),
    run: async (task, ctx) => {
      await api.localRetryTask(task.id);
      ctx.notify(`Retry started for ${task.id}.`);
      await ctx.refreshTasks?.();
    },
  },
];

// ---------------------------------------------------------------------------
// Trigger fields and actions
// ---------------------------------------------------------------------------

export const TRIGGER_FIELDS: readonly CrewFieldConfig<CrewTrigger>[] = [
  { id: 'kind', label: 'Kind', value: (trigger) => trigger.kind, format: 'mono' },
  {
    id: 'enabled',
    label: 'Enabled',
    value: (trigger) => (trigger.enabled ? 'enabled' : 'disabled'),
    format: 'status',
  },
  {
    id: 'schedule',
    label: 'Schedule',
    value: (trigger) => triggerScheduleLabel(trigger),
    hideWhenEmpty: true,
    format: 'mono',
  },
  {
    id: 'next',
    label: 'Next due',
    value: (trigger) => (trigger.enabled ? trigger.next_due_at_ms : null),
    hideWhenEmpty: true,
    format: 'relative-time',
  },
  {
    id: 'last',
    label: 'Last fired',
    value: (trigger) => trigger.last_fired_at_ms,
    hideWhenEmpty: true,
    format: 'relative-time',
  },
  {
    id: 'counts',
    label: 'Fires',
    value: (trigger) => `${trigger.fire_count} fired · ${trigger.skipped_count} skipped`,
    format: 'mono',
  },
  {
    id: 'concurrency',
    label: 'Concurrency',
    value: (trigger) => trigger.concurrency,
    hideWhenEmpty: true,
    format: 'mono',
  },
  { id: 'prompt', label: 'Prompt', value: (trigger) => trigger.prompt_template, hideWhenEmpty: true, wide: true, format: 'code' },
  { id: 'last-error', label: 'Last error', value: (trigger) => trigger.last_error, hideWhenEmpty: true, wide: true },
];

export const TRIGGER_ACTIONS: readonly CrewActionConfig<CrewTrigger>[] = [
  {
    id: 'toggle',
    label: 'Enable or disable',
    icon: PowerIcon,
    run: async (trigger, ctx) => {
      await api.crewUpdateTrigger(trigger.id, { enabled: !trigger.enabled });
      ctx.notify(`${trigger.name || trigger.id} ${trigger.enabled ? 'disabled' : 'enabled'}.`);
      await ctx.refreshTriggers?.();
    },
  },
  {
    id: 'fire',
    label: 'Fire now',
    icon: PlayIcon,
    disabled: (trigger) => !trigger.enabled,
    run: async (trigger, ctx) => {
      const result = await api.crewFireTrigger(trigger.id);
      const outcome = result.disposition || result.reason || 'fired';
      ctx.notify(`Fired ${trigger.name || trigger.id}: ${outcome}.`);
      await ctx.refreshTriggers?.();
      await ctx.refreshTasks?.();
    },
  },
  {
    id: 'delete',
    label: 'Delete trigger',
    icon: TrashIcon,
    tone: 'danger',
    confirm: 'Delete this trigger?',
    run: async (trigger, ctx) => {
      if (!confirmWith(ctx, 'Delete this trigger?')) return;
      await api.crewDeleteTrigger(trigger.id);
      ctx.notify('Trigger deleted.');
      await ctx.refreshTriggers?.();
    },
  },
];

// ---------------------------------------------------------------------------
// Forms
// ---------------------------------------------------------------------------

/** One field of the create forms, rendered by the generic form component. */
export interface CrewFormFieldConfig {
  id: string;
  label: string;
  placeholder?: string;
  /** Render a textarea instead of a single-line input. */
  multiline?: boolean;
  /** Render a select; the first option is the default. */
  options?: readonly { value: string; label: string }[];
  /**
   * Render the HARU provider selector (glyph + dropdown of every provider
   * HARU supports, plus a free-text custom entry) instead of a plain input.
   * The stored value is the provider id, `''` for the server default, or
   * `CREW_CUSTOM_PROVIDER_VALUE` with the typed id alongside (see
   * `providerValueFromForm`).
   */
  fieldType?: 'provider';
  /**
   * Id of a provider field this field follows: its placeholder and hint
   * adapt to the selected provider (see `HARU_PROVIDER_OPTIONS`).
   */
  dependsOn?: string;
  required?: boolean;
  hint?: string;
}

/** Sentinel select value meaning "type the provider id yourself". */
export const CREW_CUSTOM_PROVIDER_VALUE = '__custom__';

/** The values key holding the free-text provider id for a provider field. */
export function crewCustomProviderKey(fieldId: string): string {
  return `${fieldId}_custom`;
}

/**
 * Resolve a provider form field to the provider id to persist: the typed
 * custom id when the custom entry is selected, otherwise the selected
 * provider id; empty becomes `undefined` (server default).
 */
export function providerValueFromForm(
  values: Record<string, string>,
  fieldId = 'provider',
): string | undefined {
  const raw = (values[fieldId] ?? '').trim();
  if (raw === CREW_CUSTOM_PROVIDER_VALUE) {
    const custom = (values[crewCustomProviderKey(fieldId)] ?? '').trim();
    return custom ? custom : undefined;
  }
  return raw ? raw : undefined;
}

export const NEW_AGENT_FIELDS: readonly CrewFormFieldConfig[] = [
  { id: 'name', label: 'Name', placeholder: 'Inbox triage', required: true },
  { id: 'description', label: 'Role', placeholder: 'What this bot is for' },
  {
    id: 'provider',
    label: 'Provider',
    fieldType: 'provider',
    hint: 'Blank keeps the server default. Choose a custom entry to type any provider id.',
  },
  { id: 'model', label: 'Model', placeholder: 'claude-sonnet-4-5', dependsOn: 'provider' },
  { id: 'cwd', label: 'Working directory', placeholder: 'C:\\projects\\repo' },
  { id: 'system_prompt', label: 'System prompt', placeholder: 'Standing instructions…', multiline: true },
];

export const NEW_TRIGGER_FIELDS: readonly CrewFormFieldConfig[] = [
  {
    id: 'kind',
    label: 'Kind',
    options: [
      { value: 'manual', label: 'Manual - only when fired' },
      { value: 'schedule', label: 'Schedule - cron or interval' },
      { value: 'webhook', label: 'Webhook - signed HTTP delivery' },
    ],
  },
  { id: 'name', label: 'Name', placeholder: 'Nightly audit' },
  {
    id: 'schedule_mode',
    label: 'Schedule',
    options: [
      { value: 'cron', label: 'Cron expression' },
      { value: 'interval', label: 'Fixed interval' },
    ],
    hint: 'Only used by schedule triggers.',
  },
  { id: 'schedule_value', label: 'Cron / interval', placeholder: '0 9 * * 1-5 or 15m' },
  { id: 'prompt_template', label: 'Prompt', placeholder: 'What should the agent do when this fires?', multiline: true },
];

/** Turn the new-agent form values into the command draft. */
export function agentDraftFromForm(values: Record<string, string>) {
  const clean = (key: string): string | undefined => {
    const value = (values[key] ?? '').trim();
    return value ? value : undefined;
  };
  return {
    name: (values.name ?? '').trim(),
    description: clean('description'),
    provider: providerValueFromForm(values),
    model: clean('model'),
    system_prompt: clean('system_prompt'),
    cwd: clean('cwd'),
  };
}

/** "15m" / "90s" / "2h" -> milliseconds; 0 when unreadable. */
export function parseIntervalMs(raw: string): number {
  const match = raw.trim().match(/^(\d+)\s*(ms|s|m|h)?$/i);
  if (!match) return 0;
  const amount = Number(match[1]);
  const unit = (match[2] ?? 'm').toLowerCase();
  const factor = unit === 'ms' ? 1 : unit === 's' ? 1_000 : unit === 'm' ? 60_000 : 3_600_000;
  return amount * factor;
}

/** Turn the new-trigger form values into the command draft. */
export function triggerDraftFromForm(
  agentId: string,
  values: Record<string, string>,
): import('./types').CrewTriggerDraft {
  const kind = values.kind || 'manual';
  const prompt = (values.prompt_template ?? '').trim();
  const scheduleValue = (values.schedule_value ?? '').trim();
  const draft: import('./types').CrewTriggerDraft = {
    agent_id: agentId,
    kind,
    name: (values.name ?? '').trim() || undefined,
    prompt_template: prompt || undefined,
    concurrency: 'skip',
    enabled: true,
  };
  if (kind === 'schedule' && scheduleValue) {
    draft.schedule =
      values.schedule_mode === 'interval'
        ? { type: 'interval', every_ms: parseIntervalMs(scheduleValue) }
        : { type: 'cron', expr: scheduleValue };
  }
  return draft;
}

// ---------------------------------------------------------------------------
// Composer
// ---------------------------------------------------------------------------

export const COMPOSER_CONFIG = {
  kinds: ['edit', 'bug', 'pr'] as const,
  defaultKind: 'edit',
  sendLabel: 'Send',
  placeholder: (agent?: CrewAgent | null): string =>
    agent ? `Ask ${agent.name} to…` : 'Select an agent first',
  hint: 'The prompt becomes a task on this agent, run with its own instructions, model and directory.',
};

// ---------------------------------------------------------------------------
// Roster
// ---------------------------------------------------------------------------

export const ROSTER_CONFIG = {
  title: 'Crew',
  subtitle: 'Local device profiles and Aleph server agents - their runs and triggers.',
  newAgentLabel: 'New agent',
  searchPlaceholder: 'Filter agents',
  empty: {
    sentence: 'No bots yet.',
    hint: 'Create a local bot or connect an Aleph server to sync profiles.',
  },
};

// ---------------------------------------------------------------------------
// Onboarding
// ---------------------------------------------------------------------------

export interface CrewOnboardingStepConfig {
  id: 'welcome' | 'connect' | 'bot';
  title: string;
  sentence: string;
  nextLabel: string;
}

export const ONBOARDING_STEPS: readonly CrewOnboardingStepConfig[] = [
  {
    id: 'welcome',
    title: 'Meet your crew',
    sentence:
      'Crew is where your bots live: each one has a name, a face, its own instructions and a place to hand it work.',
    nextLabel: 'Continue',
  },
  {
    id: 'connect',
    title: 'Connect your Aleph server',
    sentence:
      'Bots run on a Aleph server. Point Crew at its address and paste the bearer token it issued you.',
    nextLabel: 'Continue',
  },
  {
    id: 'bot',
    title: 'Create your first bot',
    sentence:
      'Give it a name and a role. You can refine its model, memory and routines from the side panel at any time.',
    nextLabel: 'Create bot',
  },
];

/** Everything a renderer needs, in one import. */
export const CREW_CONFIG = {
  roster: ROSTER_CONFIG,
  agentCard: AGENT_CARD_FIELDS,
  agentDetail: AGENT_DETAIL_SECTIONS,
  agentPanel: AGENT_PANEL_SECTIONS,
  agentActions: AGENT_ACTIONS,
  memoryFields: AGENT_MEMORY_FIELDS,
  permissionFields: AGENT_PERMISSION_FIELDS,
  modelFields: AGENT_MODEL_FIELDS,
  usageFields: USAGE_FIELDS,
  taskFields: TASK_FIELDS,
  taskActions: TASK_ACTIONS,
  triggerFields: TRIGGER_FIELDS,
  triggerActions: TRIGGER_ACTIONS,
  newAgentFields: NEW_AGENT_FIELDS,
  newTriggerFields: NEW_TRIGGER_FIELDS,
  composer: COMPOSER_CONFIG,
  onboarding: ONBOARDING_STEPS,
} as const;
