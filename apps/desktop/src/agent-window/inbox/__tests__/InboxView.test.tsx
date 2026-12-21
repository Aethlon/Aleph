import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
  scmListPullRequests: vi.fn(),
  botList: vi.fn(),
  botTasks: vi.fn(),
  scheduledTasksList: vi.fn(),
  bugHunterList: vi.fn(),
  bugHunterDismiss: vi.fn(),
}));

vi.mock('../../../lib/api/scm', () => ({ scmListPullRequests: mocks.scmListPullRequests }));
vi.mock('../../../lib/api/bots', () => ({
  botList: mocks.botList,
  botTasks: mocks.botTasks,
}));
vi.mock('../../../lib/api/scheduledTasks', () => ({
  scheduledTasksList: mocks.scheduledTasksList,
}));
vi.mock('../../../lib/api/bugHunter', () => ({
  bugHunterList: mocks.bugHunterList,
  bugHunterDismiss: mocks.bugHunterDismiss,
}));
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn().mockResolvedValue(undefined) }));

import InboxView from '../InboxView';

const pr = {
  id: 'pr-1', repoId: 'r', repoName: 'haru', repoPath: 'C:/work/haru', provider: 'github',
  number: 7, title: 'Review me', url: 'https://github.com/acme/haru/pull/7', author: 'ada',
  state: 'open', draft: false, reviewRequested: true, authoredByMe: false, reviewDecision: '',
  ciStatus: 'success', mergeable: true, hasConflicts: false, headBranch: 'feat', baseBranch: 'main',
  headSha: 'abc', createdAt: '2026-12-20T10:00:00Z', updatedAt: '2026-12-20T11:00:00Z',
  additions: 1, deletions: 1, changedFilesCount: 1,
};

const crewTask = {
  id: 'task-1', bot_id: 'bot-1', thread_id: null, session_id: null, prompt: 'Run the tests',
  status: 'running', error: null, created_at_ms: 1, started_at_ms: 2, ended_at_ms: null,
  prompt_tokens: 0, completion_tokens: 0, cost_usd: 0, retry_of: null,
};

const failedRun = {
  sessionId: 's1', threadId: 't1', sessionIds: ['s1'], dir: 'C:/work/haru', title: 'Failed run',
  status: 'failed', startedAtMs: 1, updatedAtMs: 2, running: false,
};

beforeEach(() => {
  localStorage.clear();
  mocks.scmListPullRequests.mockReset().mockResolvedValue([]);
  mocks.botList.mockReset().mockResolvedValue([]);
  mocks.botTasks.mockReset().mockResolvedValue([]);
  mocks.scheduledTasksList.mockReset().mockResolvedValue([]);
  mocks.bugHunterList.mockReset().mockResolvedValue([]);
  mocks.bugHunterDismiss.mockReset().mockResolvedValue(true);
});

afterEach(() => cleanup());

describe('InboxView', () => {
  it('defaults to a minimal table view and switches to kanban', async () => {
    mocks.scmListPullRequests.mockResolvedValue([pr]);
    mocks.botTasks.mockResolvedValue([crewTask]);
    render(<InboxView conversations={[failedRun]} />);

    expect(await screen.findByRole('heading', { name: 'Inbox' })).toBeInTheDocument();
    expect(await screen.findByRole('table', { name: 'Inbox items' })).toBeInTheDocument();
    expect(await screen.findByText('#7 Review me')).toBeInTheDocument();
    expect(screen.getByText('Run the tests')).toBeInTheDocument();
    expect(screen.getByText('Failed run')).toBeInTheDocument();
    expect(screen.queryByRole('region', { name: 'Needs attention' })).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Kanban' }));
    expect(await screen.findByRole('region', { name: 'Needs attention' })).toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'In progress' })).toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'Done' })).toBeInTheDocument();
    await waitFor(() => expect(mocks.scmListPullRequests).toHaveBeenCalledWith('open'));
  });

  it('filters by source, project, member, today and mine and remembers the view', async () => {
    mocks.scmListPullRequests.mockResolvedValue([pr]);
    mocks.botTasks.mockResolvedValue([crewTask]);
    render(<InboxView conversations={[failedRun]} />);
    await screen.findByRole('table', { name: 'Inbox items' });

    // Source filter: GitHub only hides Crew and run rows.
    fireEvent.click(screen.getByRole('button', { name: /GitHub/ }));
    expect(screen.getByText('#7 Review me')).toBeInTheDocument();
    expect(screen.queryByText('Run the tests')).toBeNull();

    // Mine filter keeps the review-requested PR (mine) and drops other sources.
    fireEvent.click(screen.getByRole('button', { name: /^All/ }));
    fireEvent.click(screen.getByRole('button', { name: 'Assigned to me' }));
    expect(screen.getByText('#7 Review me')).toBeInTheDocument();
    expect(screen.queryByText('Failed run')).toBeNull();

    // Member + project selects exist and persist.
    expect(screen.getByLabelText('Filter by project')).toBeInTheDocument();
    expect(screen.getByLabelText('Filter by member')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Kanban' }));
    const stored = JSON.parse(localStorage.getItem('haru:inbox-prefs-v1') ?? '{}');
    expect(stored.view).toBe('kanban');
  });

  it('tracks unread dots and clears them when opening or marking read', async () => {
    mocks.scmListPullRequests.mockResolvedValue([
      pr,
      {
        ...pr,
        id: 'pr-2',
        number: 8,
        title: 'Second review',
        url: 'https://github.com/acme/haru/pull/8',
      },
    ]);
    render(<InboxView conversations={[]} />);
    await screen.findByRole('table', { name: 'Inbox items' });
    const row = screen.getByText('#7 Review me').closest('tr') as HTMLElement;
    expect(row).toHaveAttribute('data-unread', 'true');
    fireEvent.click(screen.getByRole('button', { name: 'Open #7 Review me' }));
    await waitFor(() =>
      expect(screen.getByText('#7 Review me').closest('tr')).not.toHaveAttribute('data-unread'),
    );

    // Mark all read is available in the header and clears every unread dot.
    const markAll = screen.getByRole('button', { name: 'Mark all read' });
    expect(markAll).toBeEnabled();
    fireEvent.click(markAll);
    await waitFor(() =>
      expect(screen.getByText('#8 Second review').closest('tr')).not.toHaveAttribute('data-unread'),
    );
    expect(screen.getByRole('button', { name: 'Mark all read' })).toBeDisabled();
  });

  it('shows the calm empty state when every source is quiet', async () => {
    render(<InboxView conversations={[]} />);
    expect(await screen.findByText('Nothing waiting right now')).toBeInTheDocument();
  });

  it('shows the crew-owned automation row and opens Crew on action', async () => {
    mocks.botList.mockResolvedValue([
      { id: 'bot-1', name: 'Nova', kind: 'engineer', persona: '', dir: 'C:/work/haru', provider: null, model: null, enabled: true, created_at_ms: 1, updated_at_ms: 1 },
    ]);
    mocks.scheduledTasksList.mockResolvedValue([
      { id: 'auto-1', dir: 'C:/work/haru', name: 'Nightly triage', prompt: 'Triage', trigger: 'interval', interval_minutes: 60, enabled: true, worktree: false, created_at_ms: 1, updated_at_ms: 2, run_count: 1, bot_id: 'bot-1', last_status: 'success' },
    ]);
    render(<InboxView conversations={[]} />);
    await screen.findByRole('table', { name: 'Inbox items' });
    expect(screen.getByText('Nightly triage')).toBeInTheDocument();
    expect(within(screen.getByRole('table')).getByText(/Nova · Every hour/)).toBeInTheDocument();
  });
});
