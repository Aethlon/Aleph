import type { BotProfile, BotTask } from '../../lib/api/bots';
import type { BugHunterFinding } from '../../lib/api/bugHunter';
import type { ScheduledTask } from '../../lib/api/scheduledTasks';
import type { ScmPullRequestSummary } from '../../lib/api/scm';
import type { ConversationItem } from '../conversations/useConversations';
import { formatNextRunLabel, formatScheduleCadence } from '../tasks/automationGraph';
import { automationAgent } from '../tasks/automationAgents';

export type InboxSource = 'github' | 'crew' | 'automation' | 'run' | 'bug';
export type InboxColumnId = 'attention' | 'progress' | 'done';
export type InboxTone = 'danger' | 'warning' | 'info' | 'success' | 'neutral';

export type InboxAction =
  | { kind: 'url'; url: string }
  | { kind: 'thread'; threadId: string; dir?: string | null }
  | { kind: 'scm' }
  | { kind: 'crew'; botId?: string | null }
  | { kind: 'dismiss-bug'; id: string };

export interface InboxCard {
  id: string;
  source: InboxSource;
  column: InboxColumnId;
  title: string;
  subtitle?: string;
  detail?: string;
  statusLabel?: string;
  tone?: InboxTone;
  timestampMs?: number;
  /** Project directory this item belongs to, when known. */
  project?: string;
  projectName?: string;
  /** Crew member / GitHub author this item is attached to. */
  owner?: string;
  /** True when the item is assigned to or authored by the current person. */
  mine?: boolean;
  action?: InboxAction;
}

export interface InboxInput {
  prs: ScmPullRequestSummary[];
  bots: BotProfile[];
  crewTasks: BotTask[];
  scheduledTasks: ScheduledTask[];
  findings: BugHunterFinding[];
  conversations: ConversationItem[];
  /** Current project path, used to mark project-scoped runs as mine. */
  activeProjectDir?: string | null;
  now?: number;
}

export interface InboxColumn {
  id: InboxColumnId;
  title: string;
  hint: string;
}

export interface InboxFilters {
  source: InboxSource | 'all';
  project: string;
  member: string;
  todayOnly: boolean;
  mineOnly: boolean;
}

export const EMPTY_INBOX_FILTERS: InboxFilters = {
  source: 'all',
  project: 'all',
  member: 'all',
  todayOnly: false,
  mineOnly: false,
};

export const INBOX_COLUMNS: readonly InboxColumn[] = [
  { id: 'attention', title: 'Needs attention', hint: 'Waiting on you or failing' },
  { id: 'progress', title: 'In progress', hint: 'Running, queued or active' },
  { id: 'done', title: 'Done', hint: 'Recently finished' },
];

export const INBOX_SOURCES: readonly { id: InboxSource; label: string }[] = [
  { id: 'github', label: 'GitHub' },
  { id: 'crew', label: 'Crew' },
  { id: 'automation', label: 'Automations' },
  { id: 'run', label: 'Runs' },
  { id: 'bug', label: 'Bug Hunter' },
];

const FAILED_STATUSES = new Set(['failed', 'error', 'interrupted', 'aborted', 'cancelled', 'timeout']);
const DONE_STATUSES = new Set(['completed', 'done', 'success', 'succeeded']);
const ACTIVE_STATUSES = new Set(['running', 'queued', 'starting', 'pending', 'in_progress']);

function isFailed(status: string | null | undefined): boolean {
  return FAILED_STATUSES.has((status ?? '').trim().toLowerCase());
}

function isDone(status: string | null | undefined): boolean {
  return DONE_STATUSES.has((status ?? '').trim().toLowerCase());
}

function isActive(status: string | null | undefined): boolean {
  return ACTIVE_STATUSES.has((status ?? '').trim().toLowerCase());
}

function ciFailing(pr: ScmPullRequestSummary): boolean {
  return /fail|error|red/i.test(pr.ciStatus ?? '');
}

function timeOf(iso: string | undefined | null): number | undefined {
  if (!iso) return undefined;
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? ms : undefined;
}

function baseName(dir: string | null | undefined): string | undefined {
  const clean = (dir ?? '').trim();
  if (!clean) return undefined;
  const part = clean.split(/[\\/]/).filter(Boolean).pop();
  return part || clean;
}

function sameProject(a: string | null | undefined, b: string | null | undefined): boolean {
  const left = (a ?? '').trim().replace(/[\\/]+$/, '').toLowerCase();
  const right = (b ?? '').trim().replace(/[\\/]+$/, '').toLowerCase();
  return Boolean(left && right && left === right);
}

function prCards(prs: ScmPullRequestSummary[]): InboxCard[] {
  return prs.map((pr) => {
    const needsReview = pr.reviewRequested;
    const conflicts = pr.hasConflicts;
    const failing = ciFailing(pr);
    const changesRequested = /changes_requested/i.test(pr.reviewDecision ?? '');
    const attention = needsReview || conflicts || failing || changesRequested;
    let statusLabel = pr.draft ? 'Draft' : 'Open PR';
    let tone: InboxTone = 'info';
    if (needsReview) {
      statusLabel = 'Review requested';
      tone = 'warning';
    } else if (conflicts) {
      statusLabel = 'Merge conflict';
      tone = 'danger';
    } else if (failing) {
      statusLabel = 'CI failing';
      tone = 'danger';
    } else if (changesRequested) {
      statusLabel = 'Changes requested';
      tone = 'warning';
    } else if (pr.authoredByMe) {
      statusLabel = pr.draft ? 'Your draft' : 'Your PR';
    }
    return {
      id: `github:${pr.repoPath}:${pr.number}`,
      source: 'github' as const,
      column: attention ? ('attention' as const) : ('progress' as const),
      title: `#${pr.number} ${pr.title}`,
      subtitle: [pr.repoName, pr.author ? `@${pr.author}` : null, pr.headBranch].filter(Boolean).join(' · '),
      statusLabel,
      tone,
      timestampMs: timeOf(pr.updatedAt) ?? timeOf(pr.createdAt),
      project: pr.repoPath,
      projectName: pr.repoName,
      owner: pr.author || undefined,
      mine: Boolean(pr.authoredByMe || pr.reviewRequested),
      action: pr.url ? { kind: 'url' as const, url: pr.url } : { kind: 'scm' as const },
    };
  });
}

function crewTaskCards(tasks: BotTask[], bots: BotProfile[]): InboxCard[] {
  const byId = new Map(bots.map((bot) => [bot.id, bot]));
  return tasks.slice(0, 30).map((task) => {
    const failed = isFailed(task.status);
    const done = isDone(task.status);
    const active = isActive(task.status);
    const column: InboxColumnId = failed ? 'attention' : done ? 'done' : active ? 'progress' : 'progress';
    const bot = byId.get(task.bot_id);
    return {
      id: `crew:${task.id}`,
      source: 'crew' as const,
      column,
      title: task.prompt.split('\n').map((line) => line.trim()).find(Boolean) || 'Crew task',
      subtitle: bot?.name ?? task.bot_id,
      detail: task.error?.trim() || undefined,
      statusLabel: failed ? 'Failed' : done ? 'Completed' : active ? task.status.replace(/_/g, ' ') : task.status,
      tone: failed ? 'danger' : done ? 'success' : 'info',
      timestampMs: task.ended_at_ms ?? task.started_at_ms ?? task.created_at_ms,
      project: bot?.dir,
      projectName: baseName(bot?.dir),
      owner: bot?.name ?? task.bot_id,
      mine: false,
      action: task.thread_id
        ? { kind: 'thread' as const, threadId: task.thread_id }
        : { kind: 'crew' as const, botId: task.bot_id },
    };
  });
}

function automationCards(tasks: ScheduledTask[], bots: BotProfile[], now: number): InboxCard[] {
  const names = new Map(bots.map((bot) => [bot.id, bot.name]));
  return tasks.slice(0, 30).map((task) => {
    const last = task.last_outcome ?? task.last_status ?? '';
    const failed = isFailed(last);
    const owner =
      (task.bot_id ? names.get(task.bot_id) ?? task.bot_id : null) ??
      automationAgent(task.agent).label;
    const cadence = formatScheduleCadence(task);
    const next = formatNextRunLabel(task, now);
    const column: InboxColumnId = failed ? 'attention' : task.enabled ? 'progress' : 'attention';
    return {
      id: `automation:${task.id}`,
      source: 'automation' as const,
      column,
      title: task.name.trim() || task.prompt.split('\n')[0] || 'Automation',
      subtitle: `${owner} · ${cadence}`,
      detail: failed ? `Last run ${last}` : next ?? undefined,
      statusLabel: failed ? 'Run failed' : task.enabled ? 'Active' : 'Paused',
      tone: failed ? 'danger' : task.enabled ? 'info' : 'warning',
      timestampMs: task.last_run_at_ms ?? task.updated_at_ms ?? task.created_at_ms,
      project: task.dir,
      projectName: baseName(task.dir),
      owner,
      mine: false,
      // Automations are always owned by Crew; opening one goes to Crew routines.
      action: { kind: 'crew' as const, botId: task.bot_id ?? null },
    };
  });
}

function bugCards(findings: BugHunterFinding[]): InboxCard[] {
  return findings
    .filter((finding) => !finding.dismissed_at_ms)
    .map((finding) => ({
      id: `bug:${finding.id}`,
      source: 'bug' as const,
      column: 'attention' as const,
      title: finding.title,
      subtitle: `${finding.kind.replace(/_/g, ' ')} · ${finding.occurrences}×`,
      detail: finding.detail,
      statusLabel: finding.severity,
      tone:
        finding.severity === 'critical'
          ? ('danger' as const)
          : finding.severity === 'warning'
            ? ('warning' as const)
            : ('info' as const),
      timestampMs: finding.updated_at_ms ?? finding.detected_at_ms,
      project: finding.project_dir ?? undefined,
      projectName: baseName(finding.project_dir),
      mine: false,
      action: { kind: 'dismiss-bug' as const, id: finding.id },
    }));
}

function runCards(
  conversations: ConversationItem[],
  now: number,
  activeProjectDir?: string | null,
): InboxCard[] {
  const recentCutoff = now - 3 * 24 * 60 * 60 * 1000;
  const cards: InboxCard[] = [];
  for (const item of conversations) {
    if (item.pending) continue;
    const status = item.status ?? '';
    const failed = isFailed(status);
    const active = item.running || isActive(status);
    const done = isDone(status);
    const shared = {
      id: `run:${item.threadId}`,
      source: 'run' as const,
      title: item.title || 'Untitled run',
      subtitle: baseName(item.dir) || item.dir,
      project: item.dir,
      projectName: baseName(item.dir),
      mine: sameProject(item.dir, activeProjectDir),
      timestampMs: item.updatedAtMs ?? item.startedAtMs,
      action: { kind: 'thread' as const, threadId: item.threadId, dir: item.dir },
    };
    if (failed) {
      cards.push({
        ...shared,
        column: 'attention',
        statusLabel: status,
        tone: 'danger',
      });
    } else if (active) {
      cards.push({
        ...shared,
        column: 'progress',
        detail: item.queuedCount ? `${item.queuedCount} queued follow-up${item.queuedCount === 1 ? '' : 's'}` : undefined,
        statusLabel: item.queuedCount ? 'Queued' : 'Running',
        tone: 'info',
      });
    } else if (done && (item.updatedAtMs ?? item.startedAtMs) >= recentCutoff) {
      cards.push({
        ...shared,
        column: 'done',
        statusLabel: 'Completed',
        tone: 'success',
      });
    }
  }
  return cards.slice(0, 40);
}

const TONE_WEIGHT: Record<InboxTone, number> = {
  danger: 4,
  warning: 3,
  info: 2,
  success: 1,
  neutral: 0,
};

/** Merge every inbox source into one sorted card list. Pure and testable. */
export function buildInboxCards(input: InboxInput): InboxCard[] {
  const now = input.now ?? Date.now();
  const cards = [
    ...prCards(input.prs ?? []),
    ...crewTaskCards(input.crewTasks ?? [], input.bots ?? []),
    ...automationCards(input.scheduledTasks ?? [], input.bots ?? [], now),
    ...bugCards(input.findings ?? []),
    ...runCards(input.conversations ?? [], now, input.activeProjectDir),
  ];
  return cards.sort((a, b) => {
    const columnOrder: Record<InboxColumnId, number> = { attention: 0, progress: 1, done: 2 };
    if (a.column !== b.column) return columnOrder[a.column] - columnOrder[b.column];
    if (a.column === 'attention') {
      const tone = (TONE_WEIGHT[b.tone ?? 'neutral'] ?? 0) - (TONE_WEIGHT[a.tone ?? 'neutral'] ?? 0);
      if (tone !== 0) return tone;
    }
    return (b.timestampMs ?? 0) - (a.timestampMs ?? 0);
  });
}

export function startOfToday(now: number): number {
  const date = new Date(now);
  date.setHours(0, 0, 0, 0);
  return date.getTime();
}

/** Apply the persisted filter set to the merged card list. */
export function filterInboxCards(
  cards: readonly InboxCard[],
  filters: InboxFilters,
  now: number = Date.now(),
): InboxCard[] {
  const todayStart = startOfToday(now);
  return cards.filter((card) => {
    if (filters.source !== 'all' && card.source !== filters.source) return false;
    if (filters.project !== 'all' && card.project !== filters.project) return false;
    if (filters.member !== 'all' && card.owner !== filters.member) return false;
    if (filters.todayOnly && (card.timestampMs ?? 0) < todayStart) return false;
    if (filters.mineOnly && !card.mine) return false;
    return true;
  });
}

export function cardsForColumn(
  cards: readonly InboxCard[],
  column: InboxColumnId,
  source: InboxSource | 'all',
): InboxCard[] {
  return cards.filter((card) => card.column === column && (source === 'all' || card.source === source));
}

export function sourceCounts(cards: readonly InboxCard[]): Record<InboxSource, number> {
  const counts: Record<InboxSource, number> = {
    github: 0,
    crew: 0,
    automation: 0,
    run: 0,
    bug: 0,
  };
  for (const card of cards) counts[card.source] += 1;
  return counts;
}

export function projectOptions(cards: readonly InboxCard[]): { id: string; label: string }[] {
  const seen = new Map<string, string>();
  for (const card of cards) {
    if (!card.project) continue;
    if (!seen.has(card.project)) seen.set(card.project, card.projectName || baseName(card.project) || card.project);
  }
  return [...seen.entries()]
    .map(([id, label]) => ({ id, label }))
    .sort((a, b) => a.label.localeCompare(b.label));
}

export function memberOptions(cards: readonly InboxCard[]): string[] {
  const set = new Set<string>();
  for (const card of cards) {
    if (card.owner) set.add(card.owner);
  }
  return [...set].sort((a, b) => a.localeCompare(b));
}
