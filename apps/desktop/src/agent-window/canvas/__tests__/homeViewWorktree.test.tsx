import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import HomeView from '../HomeView';
import { harnessStartTask } from '../../../lib/api/harness';
import { harnessWorktreeCreate, harnessWorktreeRemove } from '../../../lib/api/worktree';
import { providerList } from '../../../lib/api/providers';
import { useHaruStore } from '../../../store/haruStore';
import { useAgentWindowStore } from '../../agentStore';
import { useAgentPrefs } from '../../prefs';
import { invalidateRepoFacts, loadRepoFacts } from '../repoFacts';

vi.mock('../repoFacts', () => ({
  loadRepoFacts: vi.fn(),
  invalidateRepoFacts: vi.fn(),
}));

vi.mock('../../composer/ComposerShell', () => ({
  default: ({ onSubmit, sendDisabled }: { onSubmit: (text: string) => void | Promise<void>; sendDisabled?: boolean }) => (
    <button type="button" disabled={sendDisabled} onClick={() => void onSubmit('Fix the failing check')}>
      Send test
    </button>
  ),
}));

vi.mock('../ProjectScopeBar', () => ({
  default: ({
    onSshServerChange,
    onBaseBranchChange,
    baseBranch,
  }: {
    onSshServerChange: (id: string | null) => void;
    onBaseBranchChange: (branch: string | null) => void;
    baseBranch: string | null;
  }) => (
    <div>
      <button type="button" onClick={() => onSshServerChange('srv-1')}>
        Pick SSH
      </button>
      <button type="button" onClick={() => onBaseBranchChange('dev')}>
        Pick base
      </button>
      <span>base:{baseBranch ?? 'HEAD'}</span>
    </div>
  ),
}));

vi.mock('../../../lib/api/harness', () => ({
  harnessStartTask: vi.fn(),
}));

vi.mock('../../../lib/api/worktree', () => ({
  harnessWorktreeCreate: vi.fn(),
  harnessWorktreeRemove: vi.fn(),
}));

vi.mock('../../../lib/api/providers', () => ({
  providerList: vi.fn(),
}));

vi.mock('../defaultWorkspace', () => ({
  resolveDefaultWorkspaceDir: vi.fn().mockResolvedValue('C:/default-workspace'),
}));

const mockedStart = vi.mocked(harnessStartTask);
const mockedCreate = vi.mocked(harnessWorktreeCreate);
const mockedRemove = vi.mocked(harnessWorktreeRemove);
const mockedProviders = vi.mocked(providerList);
const mockedRepoFacts = vi.mocked(loadRepoFacts);
const mockedInvalidateRepoFacts = vi.mocked(invalidateRepoFacts);

const REPO_BRANCH = (name: string, isCurrent = false) => ({
  name,
  fullName: `refs/heads/${name}`,
  isCurrent,
  isRemote: false,
  upstream: null,
  ahead: 0,
  behind: 0,
  targetSha: 'abc',
  lastCommitSummary: '',
  lastCommitTime: 1,
});

const PROJECT = 'C:/work/haru';

function renderHome(kind: 'general' | 'code' = 'code') {
  const view = render(
    <HomeView streaming={false} onStop={() => {}} focusTick={0} />,
  );
  if (kind === 'code') {
    fireEvent.click(screen.getByRole('button', { name: 'Work' }));
  }
  return view;
}

describe('HomeView worktree start', () => {
  beforeEach(() => {
    mockedProviders.mockResolvedValue([
      { provider: 'anthropic', has_key: true, base_url: null, model: null },
    ]);
    mockedRepoFacts.mockResolvedValue({
      status: 'ready',
      branches: [REPO_BRANCH('main', true), REPO_BRANCH('dev')],
      worktrees: [],
      dirtyCount: 0,
      error: null,
      updatedAt: 1,
      refreshing: false,
    });
    mockedCreate.mockResolvedValue({
      thread_id: 'thread',
      project_dir: PROJECT,
      worktree_dir: 'C:/work/wt/thread',
      branch: 'haru/thread',
      base_ref: 'HEAD',
      base_sha: 'abc',
      created_at_ms: 1,
      exists: true,
    });
    mockedStart.mockResolvedValue('session-1');
    useHaruStore.setState({
      projects: [
        { id: 'p1', name: 'HARU', path: PROJECT, added_at: 1, last_opened_at: 2, trusted: true },
      ],
    });
    useAgentPrefs.setState({
      lastProjectPath: PROJECT,
      worktreeEnabled: true,
      drafts: {},
    });
    useAgentWindowStore.setState({
      view: 'home',
      composeOpen: true,
      openConversationId: null,
      navStack: [{ view: 'home', conversationId: null }],
      pending: [],
      composerSeed: null,
      syncNote: null,
    });
  });

  afterEach(() => {
    useHaruStore.setState({ projects: [] });
    useAgentWindowStore.setState({ composeOpen: false, pending: [], composerSeed: null });
    vi.clearAllMocks();
  });

  it('starts General chat in the default workspace without creating a worktree', async () => {
    renderHome('general');
    expect(screen.getByRole('button', { name: 'Chat' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: 'Work' })).toHaveAttribute('aria-pressed', 'false');
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Send test' })).toBeEnabled(),
    );
    fireEvent.click(screen.getByRole('button', { name: 'Send test' }));

    await waitFor(() => expect(mockedStart).toHaveBeenCalledTimes(1));
    expect(mockedCreate).not.toHaveBeenCalled();
    expect(mockedStart.mock.calls[0][0]).toMatchObject({
      dir: 'C:/default-workspace',
      mode: 'general',
      prompt: 'Fix the failing check',
    });
    expect(mockedStart.mock.calls[0][0].worktree).toBeUndefined();
  });

  it('creates the worktree before the run and passes it to the harness', async () => {
    renderHome();
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Send test' })).toBeEnabled(),
    );
    fireEvent.click(screen.getByRole('button', { name: 'Send test' }));

    await waitFor(() => expect(mockedStart).toHaveBeenCalledTimes(1));
    expect(mockedCreate).toHaveBeenCalledWith(expect.any(String), PROJECT, undefined);
    expect(mockedStart.mock.calls[0][0]).toMatchObject({
      dir: PROJECT,
      prompt: 'Fix the failing check',
      worktree: 'C:/work/wt/thread',
    });
    expect(mockedInvalidateRepoFacts).toHaveBeenCalledWith(PROJECT);
  });

  it('refuses to create a worktree when fresh Git facts cannot be verified', async () => {
    mockedRepoFacts.mockResolvedValue({
      status: 'error',
      branches: [],
      worktrees: [],
      dirtyCount: 0,
      error: 'fatal: not a git repository',
      updatedAt: 1,
      refreshing: false,
    });
    renderHome();
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Send test' })).toBeEnabled(),
    );
    fireEvent.click(screen.getByRole('button', { name: 'Send test' }));

    expect(
      await screen.findByText(/Git status could not be verified/),
    ).toBeInTheDocument();
    expect(mockedCreate).not.toHaveBeenCalled();
    expect(mockedStart).not.toHaveBeenCalled();
  });

  it('refuses a base branch that disappeared from the fresh read', async () => {
    mockedRepoFacts.mockResolvedValue({
      status: 'ready',
      branches: [REPO_BRANCH('main', true)],
      worktrees: [],
      dirtyCount: 0,
      error: null,
      updatedAt: 1,
      refreshing: false,
    });
    renderHome();
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Send test' })).toBeEnabled(),
    );
    fireEvent.click(screen.getByRole('button', { name: 'Pick base' }));
    fireEvent.click(screen.getByRole('button', { name: 'Send test' }));

    expect(await screen.findByText(/base branch "dev" no longer exists/)).toBeInTheDocument();
    expect(mockedCreate).not.toHaveBeenCalled();
    expect(mockedStart).not.toHaveBeenCalled();
  });

  it('passes an explicitly chosen base branch into worktree creation', async () => {
    renderHome();
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Send test' })).toBeEnabled(),
    );
    fireEvent.click(screen.getByRole('button', { name: 'Pick base' }));
    expect(screen.getByText('base:dev')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Send test' }));

    await waitFor(() => expect(mockedStart).toHaveBeenCalledTimes(1));
    expect(mockedCreate).toHaveBeenCalledWith(expect.any(String), PROJECT, 'dev');
  });

  it('passes the selected SSH host to the harness instead of locking the composer', async () => {
    useAgentPrefs.setState({ worktreeEnabled: false });
    renderHome();
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Send test' })).toBeEnabled(),
    );
    fireEvent.click(screen.getByRole('button', { name: 'Pick SSH' }));
    expect(screen.getByRole('button', { name: 'Send test' })).toBeEnabled();
    fireEvent.click(screen.getByRole('button', { name: 'Send test' }));

    await waitFor(() => expect(mockedStart).toHaveBeenCalledTimes(1));
    expect(mockedStart.mock.calls[0][0]).toMatchObject({
      dir: PROJECT,
      prompt: 'Fix the failing check',
      remote_server_id: 'srv-1',
    });
    expect(mockedCreate).not.toHaveBeenCalled();
    expect(useAgentWindowStore.getState().pending[0]).toMatchObject({
      remoteServerId: 'srv-1',
    });
  });

  it('surfaces a backend rejection of a missing remote target and restores the draft', async () => {
    useAgentPrefs.setState({ worktreeEnabled: false });
    mockedStart.mockRejectedValue(
      new Error('The selected remote server is not available for this project.'),
    );
    renderHome();
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Send test' })).toBeEnabled(),
    );
    fireEvent.click(screen.getByRole('button', { name: 'Pick SSH' }));
    fireEvent.click(screen.getByRole('button', { name: 'Send test' }));

    await waitFor(() =>
      expect(useAgentWindowStore.getState().syncNote).toContain(
        'The selected remote server is not available for this project.',
      ),
    );
    expect(useAgentWindowStore.getState().composerSeed?.text).toBe('Fix the failing check');
    expect(useAgentWindowStore.getState().pending).toHaveLength(0);
  });

  it('stops on a worktree failure and never runs in the project checkout', async () => {    mockedCreate.mockImplementation(async () => {
      throw new Error('fatal: not a git repository');
    });
    renderHome();
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Send test' })).toBeEnabled(),
    );
    fireEvent.click(screen.getByRole('button', { name: 'Send test' }));

    expect(
      await screen.findByText('Worktree could not be created, so nothing was started.'),
    ).toBeInTheDocument();
    expect(screen.getByText('fatal: not a git repository')).toBeInTheDocument();
    expect(mockedStart).not.toHaveBeenCalled();
    expect(mockedRemove).not.toHaveBeenCalled();
    expect(useAgentWindowStore.getState().composerSeed?.text).toBe('Fix the failing check');
    expect(useAgentWindowStore.getState().pending).toHaveLength(0);
  });

  it('shows a hero title and subtitle, with suggestions that seed the composer', () => {
    const { container } = renderHome();

    // Clear hero hierarchy instead of a bare wordmark floating over the
    // composer: wordmark, headline naming the project, one-line subtitle.
    expect(container.querySelector('.haw-home-mark')).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: 'Start a new session in HARU' })).toBeInTheDocument();
    expect(
      screen.getByText(/Describe what to build, fix or investigate/),
    ).toBeInTheDocument();

    // The composer lives in the compose block inside the home column (the
    // narrow layout docks that block to the bottom via CSS); suggestions
    // and the scope bar stay with it.
    expect(container.querySelector('.haw-home-column .haw-home-compose')).not.toBeNull();
    expect(container.querySelector('.haw-home-suggestions')).not.toBeNull();

    // Suggestions read as actions: real buttons carrying the prompt, which
    // seed the composer when chosen.
    fireEvent.click(screen.getByRole('button', { name: 'Explain the architecture' }));
    expect(useAgentWindowStore.getState().composerSeed?.text).toBe('Explain the architecture');
    expect(screen.getByRole('button', { name: 'Fix a failing check' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Add a focused test' })).toBeInTheDocument();
  });
});
