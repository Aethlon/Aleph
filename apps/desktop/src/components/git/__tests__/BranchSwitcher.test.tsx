/**
 * Branch switcher - the dirty-worktree refusal, end to end through the
 * component.
 *
 * The pure machine is covered in `branchMachine.test.ts`; this file exists to
 * prove the wiring: that a refused switch really does never reach
 * `gitSwitchBranch`, and that every failure of every command ends up on screen
 * rather than in a swallowed promise.
 */
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const h = vi.hoisted(() => ({
  gitBranchList: vi.fn(),
  gitWorktree: vi.fn(),
  gitRemoteBranches: vi.fn(),
  gitSwitchBranch: vi.fn(),
  gitCreateAndSwitchBranch: vi.fn(),
  forceRefreshGit: vi.fn(),
  loadDirectoryTree: vi.fn(),
  addNotification: vi.fn(),
  state: {
    currentDir: 'C:/proj',
    forceRefreshGit: undefined as unknown,
    loadDirectoryTree: undefined as unknown,
    addNotification: undefined as unknown,
  },
}));

vi.mock('../../../lib/api/git', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../lib/api/git')>()),
  gitBranchList: h.gitBranchList,
  gitWorktree: h.gitWorktree,
  gitRemoteBranches: h.gitRemoteBranches,
  gitSwitchBranch: h.gitSwitchBranch,
  gitCreateAndSwitchBranch: h.gitCreateAndSwitchBranch,
}));

vi.mock('../../../store', () => ({
  useStore: (selector: (s: typeof h.state) => unknown) => selector(h.state),
}));

import BranchSwitcher from '../BranchSwitcher';
import type { GitWorktree } from '../../../lib/api/git';

const DIR = 'C:/proj';

function worktree(over: Partial<GitWorktree> = {}): GitWorktree {
  return {
    branch: 'main',
    detached: false,
    dirty: false,
    staged: 0,
    modified: 0,
    untracked: 0,
    conflicted: 0,
    changed: 0,
    clean: true,
    ...over,
  };
}

const BRANCHES = [
  { branches: [{ name: 'main', isCurrent: true, upstream: 'origin/main' }], unavailable: false },
  {
    branches: [
      { name: 'main', isCurrent: true, upstream: 'origin/main' },
      { name: 'develop', isCurrent: false, upstream: null },
      { name: 'feature/impact-view', isCurrent: false, upstream: 'origin/feature/impact-view' },
    ],
    unavailable: false,
  },
];

beforeEach(() => {
  h.gitBranchList.mockReset().mockResolvedValue(BRANCHES[1]);
  h.gitWorktree.mockReset().mockResolvedValue(worktree());
  h.gitRemoteBranches.mockReset().mockResolvedValue(['origin/main']);
  h.gitSwitchBranch.mockReset().mockResolvedValue(undefined);
  h.gitCreateAndSwitchBranch.mockReset().mockResolvedValue(undefined);
  h.forceRefreshGit = vi.fn();
  h.loadDirectoryTree = vi.fn().mockResolvedValue(undefined);
  h.addNotification = vi.fn();
  h.state.forceRefreshGit = h.forceRefreshGit;
  h.state.loadDirectoryTree = h.loadDirectoryTree;
  h.state.addNotification = h.addNotification;
});

describe('BranchSwitcher - rendering', () => {
  it('lists the branches, marks the current one, and shows the upstream', async () => {
    render(<BranchSwitcher dir={DIR} />);
    expect(await screen.findByText('develop')).toBeInTheDocument();
    expect(screen.getByText('feature/impact-view')).toBeInTheDocument();
    expect(screen.getByText('origin/feature/impact-view')).toBeInTheDocument();
    expect(screen.getByText('current')).toBeInTheDocument();
    expect(screen.getByText('On main')).toBeInTheDocument();
    expect(screen.getByText(/Working tree is clean/)).toBeInTheDocument();
  });

  it('offers an empty state, not a blank list, when the repo has no branches', async () => {
    h.gitBranchList.mockResolvedValue({ branches: [], unavailable: false });
    render(<BranchSwitcher dir={DIR} />);
    expect(await screen.findByText('This repository has no local branches yet.')).toBeInTheDocument();
  });

  it('calls out a detached HEAD', async () => {
    h.gitWorktree.mockResolvedValue(worktree({ branch: 'HEAD', detached: true }));
    render(<BranchSwitcher dir={DIR} />);
    expect(await screen.findByText(/Detached HEAD/)).toBeInTheDocument();
  });
});

describe('BranchSwitcher - the dirty-worktree refusal', () => {
  beforeEach(() => {
    h.gitWorktree.mockResolvedValue(
      worktree({ clean: false, dirty: true, modified: 2, untracked: 1, changed: 3 }),
    );
  });

  it('warns before anything is clicked', async () => {
    render(<BranchSwitcher dir={DIR} />);
    expect(await screen.findByText(/Switching branches is refused: 3 uncommitted files/)).toBeInTheDocument();
    expect(screen.getByText(/2 modified, 1 untracked/)).toBeInTheDocument();
  });

  it('refuses the switch and never fires the command', async () => {
    const user = userEvent.setup();
    render(<BranchSwitcher dir={DIR} />);
    await user.click(await screen.findByTitle('Switch to develop'));
    expect(
      await screen.findByText(/Switching branches is refused: 3 uncommitted files/),
    ).toBeInTheDocument();
    // The load-bearing assertion: refused locally, so nothing was attempted.
    expect(h.gitSwitchBranch).not.toHaveBeenCalled();
    // And the branch did not move.
    expect(screen.getByText('On main')).toBeInTheDocument();
  });

  it('still allows creating a branch, which rewrites no file', async () => {
    const user = userEvent.setup();
    render(<BranchSwitcher dir={DIR} />);
    await user.click(await screen.findByTitle('Create a branch'));
    await user.type(screen.getByLabelText('New branch name'), 'feature/cheap-fix');
    await user.click(screen.getByTitle('Create the branch and switch to it'));
    await waitFor(() => {
      expect(h.gitCreateAndSwitchBranch).toHaveBeenCalledWith(DIR, 'feature/cheap-fix');
    });
  });
});

describe('BranchSwitcher - switching on a clean tree', () => {
  it('fires the command, moves the marker, and refreshes git state', async () => {
    const user = userEvent.setup();
    const onSwitched = vi.fn();
    render(<BranchSwitcher dir={DIR} onSwitched={onSwitched} />);
    await user.click(await screen.findByTitle('Switch to develop'));
    await waitFor(() => {
      expect(h.gitSwitchBranch).toHaveBeenCalledWith(DIR, 'develop');
    });
    await waitFor(() => {
      expect(screen.getByText('On develop')).toBeInTheDocument();
    });
    expect(onSwitched).toHaveBeenCalledWith('develop');
    expect(h.forceRefreshGit).toHaveBeenCalled();
    expect(h.loadDirectoryTree).toHaveBeenCalled();
    expect(h.addNotification).toHaveBeenCalledWith('Switched to develop.', 'success');
  });

  it('refuses a switch to the branch already checked out', async () => {
    const user = userEvent.setup();
    render(<BranchSwitcher dir={DIR} />);
    // Selecting the current branch offers no switch control at all.
    await user.click(await screen.findByTitle('On main'));
    expect(screen.queryByTitle('Switch to main')).not.toBeInTheDocument();
    expect(h.gitSwitchBranch).not.toHaveBeenCalled();
  });

  it('replaces the row control with a single CTA once a branch is selected', async () => {
    const user = userEvent.setup();
    render(<BranchSwitcher dir={DIR} />);
    await user.click(await screen.findByTitle('Select develop'));
    expect(screen.getAllByTitle('Switch to develop')).toHaveLength(1);
    await user.click(screen.getByTitle('Switch to develop'));
    await waitFor(() => {
      expect(h.gitSwitchBranch).toHaveBeenCalledWith(DIR, 'develop');
    });
  });

  it('refuses a duplicate branch name before the command', async () => {
    const user = userEvent.setup();
    render(<BranchSwitcher dir={DIR} />);
    await user.click(await screen.findByTitle('Create a branch'));
    await user.type(screen.getByLabelText('New branch name'), 'develop');
    await user.click(screen.getByTitle('Create the branch and switch to it'));
    expect(await screen.findByText('develop already exists. Pick a different name.')).toBeInTheDocument();
    expect(h.gitCreateAndSwitchBranch).not.toHaveBeenCalled();
  });
});

describe('BranchSwitcher - every command failure renders a real error state', () => {
  it('shows an error when the branch list cannot be read', async () => {
    h.gitBranchList.mockRejectedValue(new Error('git_branches join failed: no repo'));
    render(<BranchSwitcher dir={DIR} />);
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('git_branches join failed: no repo');
  });

  it('shows the backend sentinel as an error, not as an empty repository', async () => {
    h.gitBranchList.mockResolvedValue({ branches: [], unavailable: true });
    render(<BranchSwitcher dir={DIR} />);
    expect(
      await screen.findByText('Git could not open this repository, so the branch list is unavailable.'),
    ).toBeInTheDocument();
    expect(screen.queryByText('This repository has no local branches yet.')).not.toBeInTheDocument();
  });

  it('surfaces a refused checkout with a plain sentence and the raw detail', async () => {
    const user = userEvent.setup();
    h.gitSwitchBranch.mockRejectedValue(
      new Error("error: Your local changes to the following files would be overwritten by checkout: 'a.ts'"),
    );
    render(<BranchSwitcher dir={DIR} />);
    await user.click(await screen.findByTitle('Switch to develop'));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('Uncommitted changes would be overwritten.');
    expect(alert).toHaveTextContent("error: Your local changes to the following files would be overwritten");
    // The switcher does not pretend the branch moved.
    expect(screen.getByText('On main')).toBeInTheDocument();
  });

  it('surfaces a plan refusal without turning it into a scary red error', async () => {
    const user = userEvent.setup();
    h.gitSwitchBranch.mockRejectedValue(new Error('Git workspace requires Pro'));
    render(<BranchSwitcher dir={DIR} />);
    await user.click(await screen.findByTitle('Switch to develop'));
    expect(await screen.findByText('Branch switching is not available on this plan.')).toBeInTheDocument();
  });

  it('surfaces a failed create', async () => {
    const user = userEvent.setup();
    h.gitCreateAndSwitchBranch.mockRejectedValue(new Error('cannot lock ref: is at a1 but expected b2'));
    render(<BranchSwitcher dir={DIR} />);
    await user.click(await screen.findByTitle('Create a branch'));
    await user.type(screen.getByLabelText('New branch name'), 'feature/x');
    await user.click(screen.getByTitle('Create the branch and switch to it'));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('The working tree is locked by another git process.');
    expect(alert).toHaveTextContent('cannot lock ref');
  });

  it('reports when no project is open instead of firing a command with an empty dir', async () => {
    render(<BranchSwitcher dir="" />);
    expect(await screen.findByText('No project is open.')).toBeInTheDocument();
    expect(h.gitBranchList).not.toHaveBeenCalled();
  });
});
