import { describe, expect, it } from 'vitest';
import type { BotProfile, BotTask } from '../../../lib/api/bots';
import type { BugHunterFinding } from '../../../lib/api/bugHunter';
import type { ScheduledTask } from '../../../lib/api/scheduledTasks';
import type { ScmPullRequestSummary } from '../../../lib/api/scm';
import type { ConversationItem } from '../../conversations/useConversations';
import {
  buildInboxCards,
  cardsForColumn,
  filterInboxCards,
  memberOptions,
  projectOptions,
  sourceCounts,
} from '../inboxModel';

const NOW = 1_800_000_000_000;

const pr = (overrides: Partial<ScmPullRequestSummary> = {}): ScmPullRequestSummary => ({
  id: 'pr-1',
  repoId: 'repo-1',
  repoName: 'haru',
  repoPath: 'C:/work/haru',
  provider: 'github',
  number: 12,
  title: 'Add inbox view',
  url: 'https://github.com/acme/haru/pull/12',
  author: 'ada',
  state: 'open',
  draft: false,
  reviewRequested: false,
  authoredByMe: true,
  reviewDecision: '',
  ciStatus: 'success',
  mergeable: true,
  hasConflicts: false,
  headBranch: 'feat/inbox',
  baseBranch: 'main',
  headSha: 'abc',
  createdAt: '2026-12-20T10:00:00Z',
  updatedAt: '2026-12-20T11:00:00Z',
  additions: 100,
  deletions: 10,
  changedFilesCount: 4,
  ...overrides,
});

const bot: BotProfile = {
  id: 'bot-1',
  name: 'Nova',
  kind: 'engineer',
  persona: '',
  dir: 'C:/work/haru',
  provider: null,
  model: null,
  enabled: true,
  created_at_ms: NOW - 1000,
  updated_at_ms: NOW - 1000,
} as BotProfile;

const task = (overrides: Partial<BotTask> = {}): BotTask => ({
  id: 'task-1',
  bot_id: 'bot-1',
  thread_id: 'thread-1',
  session_id: 'sess-1',
  prompt: 'Fix the parser',
  status: 'running',
  error: null,
  created_at_ms: NOW - 5000,
  started_at_ms: NOW - 4000,
  ended_at_ms: null,
  prompt_tokens: 0,
  completion_tokens: 0,
  cost_usd: 0,
  retry_of: null,
  ...overrides,
});

const automation = (overrides: Partial<ScheduledTask> = {}): ScheduledTask => ({
  id: 'auto-1',
  dir: 'C:/work/haru',
  name: 'Nightly triage',
  prompt: 'Triage issues',
  trigger: 'interval',
  interval_minutes: 60,
  enabled: true,
  worktree: false,
  created_at_ms: NOW - 10000,
  updated_at_ms: NOW - 9000,
  run_count: 3,
  bot_id: 'bot-1',
  last_status: 'success',
  ...overrides,
});

const finding = (overrides: Partial<BugHunterFinding> = {}): BugHunterFinding => ({
  id: 'bug-1',
  kind: 'repeated_loop',
  severity: 'critical',
  title: 'Agent loop repeated',
  detail: 'Same command ran five times.',
  occurrences: 3,
  detected_at_ms: NOW - 1000,
  updated_at_ms: NOW - 1000,
  ...overrides,
});

const conversation = (overrides: Partial<ConversationItem> = {}): ConversationItem => ({
  sessionId: 'sess-1',
  threadId: 'thread-1',
  sessionIds: ['sess-1'],
  dir: 'C:/work/haru',
  title: 'Fix the parser',
  status: 'running',
  startedAtMs: NOW - 5000,
  updatedAtMs: NOW - 1000,
  running: true,
  ...overrides,
});

describe('buildInboxCards', () => {
  it('sorts PRs, Crew tasks, automations, bugs and runs into kanban columns', () => {
    const cards = buildInboxCards({
      prs: [
        pr({ number: 1, reviewRequested: true, title: 'Needs review' }),
        pr({ number: 2, title: 'My open PR' }),
      ],
      bots: [bot],
      crewTasks: [
        task({ id: 't-run', status: 'running' }),
        task({ id: 't-fail', status: 'failed', error: 'boom' }),
        task({ id: 't-done', status: 'completed' }),
      ],
      scheduledTasks: [
        automation({ id: 'a-ok' }),
        automation({ id: 'a-fail', last_status: 'failed' }),
      ],
      findings: [finding()],
      conversations: [
        conversation({ threadId: 'th-fail', status: 'failed', running: false }),
        conversation({ threadId: 'th-run', status: 'running', running: true }),
        conversation({ threadId: 'th-done', status: 'completed', running: false }),
      ],
      now: NOW,
    });

    const attention = cardsForColumn(cards, 'attention', 'all');
    const progress = cardsForColumn(cards, 'progress', 'all');
    const done = cardsForColumn(cards, 'done', 'all');

    expect(attention.map((card) => card.id)).toEqual(
      expect.arrayContaining([
        'github:C:/work/haru:1',
        'crew:t-fail',
        'automation:a-fail',
        'bug:bug-1',
        'run:th-fail',
      ]),
    );
    expect(progress.map((card) => card.id)).toEqual(
      expect.arrayContaining([
        'github:C:/work/haru:2',
        'crew:t-run',
        'automation:a-ok',
        'run:th-run',
      ]),
    );
    expect(done.map((card) => card.id)).toEqual(expect.arrayContaining(['crew:t-done', 'run:th-done']));
    expect(attention[0].id).toBe('bug:bug-1');
    expect(sourceCounts(cards)).toMatchObject({
      github: 2,
      crew: 3,
      automation: 2,
      bug: 1,
      run: 3,
    });
  });

  it('filters by source and ignores dismissed findings', () => {
    const cards = buildInboxCards({
      prs: [pr({ number: 5, ciStatus: 'failure', authoredByMe: false })],
      bots: [bot],
      crewTasks: [task()],
      scheduledTasks: [automation({ enabled: false })],
      findings: [finding({ id: 'dismissed', dismissed_at_ms: NOW })],
      conversations: [],
      now: NOW,
    });
    expect(cardsForColumn(cards, 'attention', 'github')).toHaveLength(1);
    expect(cardsForColumn(cards, 'attention', 'github')[0].statusLabel).toBe('CI failing');
    expect(cardsForColumn(cards, 'attention', 'bug')).toHaveLength(0);
    expect(cardsForColumn(cards, 'attention', 'automation')[0].statusLabel).toBe('Paused');
  });

  it('derives project, member, today and assigned-to-me filters', () => {
    const cards = buildInboxCards({
      prs: [pr({ number: 1, authoredByMe: true, updatedAt: '2026-12-20T11:00:00Z' })],
      bots: [bot],
      crewTasks: [task({ id: 't-old', status: 'completed', created_at_ms: NOW - 3 * 24 * 3600_000, started_at_ms: NOW - 3 * 24 * 3600_000, ended_at_ms: NOW - 3 * 24 * 3600_000 })],
      scheduledTasks: [automation()],
      findings: [],
      conversations: [conversation({ dir: 'C:/work/haru' })],
      activeProjectDir: 'C:/work/haru',
      now: NOW,
    });
    expect(projectOptions(cards).map((p) => p.label)).toContain('haru');
    expect(memberOptions(cards)).toEqual(expect.arrayContaining(['ada', 'Nova']));

    const mine = filterInboxCards(cards, { source: 'all', project: 'all', member: 'all', todayOnly: false, mineOnly: true }, NOW);
    expect(mine.map((c) => c.id)).toEqual(expect.arrayContaining(['github:C:/work/haru:1', 'run:thread-1']));

    const today = filterInboxCards(cards, { source: 'all', project: 'all', member: 'all', todayOnly: true, mineOnly: false }, NOW);
    expect(today.some((c) => c.id === 'crew:t-old')).toBe(false);

    const nova = filterInboxCards(cards, { source: 'all', project: 'all', member: 'Nova', todayOnly: false, mineOnly: false }, NOW);
    expect(nova.every((c) => c.owner === 'Nova')).toBe(true);
    expect(nova.length).toBeGreaterThan(0);
  });
});
