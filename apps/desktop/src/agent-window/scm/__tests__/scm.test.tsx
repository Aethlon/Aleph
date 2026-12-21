// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: vi.fn(),
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

import Rail from '../../rail/Rail';
import { useAgentWindowStore } from '../../agentStore';
import { useScmStore } from '../scmStore';
import ScmSidebar from '../ScmSidebar';
import ChangesTab from '../ChangesTab';
import CommitGraphTab from '../CommitGraphTab';
import { useEditorSettings } from '../../../lib/editor/editorSettings';

const mockInvoke = vi.mocked(invoke);

describe('Source Control (SCM)', () => {
  beforeEach(() => {
    mockInvoke.mockReset();
    useAgentWindowStore.setState({ view: 'home' });
    useScmStore.setState({
      repositories: [
        {
          id: 'repo-1',
          path: 'C:/code/haru',
          name: 'haru',
          parentRepoPath: null,
          kind: 'root',
          pinned: true,
          autoDiscovered: true,
          branch: 'main',
          headSha: 'a82f1c3',
          ahead: 2,
          behind: 0,
          stagedCount: 3,
          unstagedCount: 5,
          untrackedCount: 0,
          conflictedCount: 0,
          clean: false,
          remoteName: 'origin',
          remoteUrl: 'https://github.com/aethlon/haru.git',
          remoteConnected: true,
          providerKind: 'github',
          providerHost: 'github.com',
          providerOwner: 'aethlon',
          providerRepo: 'haru',
          lastSyncedMs: Date.now(),
        },
      ],
      selectedRepoPath: 'C:/code/haru',
      pullRequests: [
        {
          id: 'gh:aethlon/haru:42',
          repoId: 'repo-1',
          repoName: 'haru',
          repoPath: 'C:/code/haru',
          provider: 'github',
          number: 42,
          title: 'Improve agent runtime',
          url: 'https://github.com/aethlon/haru/pull/42',
          author: 'aethlon',
          state: 'open',
          draft: false,
          reviewRequested: true,
          authoredByMe: false,
          reviewDecision: 'review_required',
          ciStatus: 'success',
          mergeable: true,
          hasConflicts: false,
          headBranch: 'agent-runtime',
          baseBranch: 'main',
          headSha: 'a82f1c3',
          createdAt: '',
          updatedAt: '',
          additions: 120,
          deletions: 40,
          changedFilesCount: 8,
        },
        {
          id: 'origin:team/vanta:18',
          repoId: 'repo-2',
          repoName: 'vanta',
          repoPath: 'C:/code/vanta',
          provider: 'origin',
          number: 18,
          title: 'Draft indexing update',
          url: 'https://origin.vanta.dev/team/vanta/pulls/18',
          author: 'me',
          state: 'open',
          draft: true,
          reviewRequested: false,
          authoredByMe: true,
          reviewDecision: 'none',
          ciStatus: 'pending',
          mergeable: null,
          hasConflicts: false,
          headBranch: 'feat/idx',
          baseBranch: 'main',
          headSha: null,
          createdAt: '',
          updatedAt: '',
          additions: 10,
          deletions: 2,
          changedFilesCount: 2,
        },
      ],
      navCounts: { branches: 12, stashes: 2, tags: 4, worktrees: 1, remotes: 1 },
      prFilter: 'all',
      activeTabId: 'tab:graph',
      tabs: [{ id: 'tab:graph', kind: 'graph', title: 'Commit Graph', repoPath: 'C:/code/haru', closable: false }],
    });
  });

  afterEach(() => {
    cleanup();
  });

  it('places Source Control between Home and Artifacts in primary rail nav and switches to scm view', () => {
    render(
      <Rail groups={[]} flat={[]} loading={false} />,
    );
    const dashboardBtn = screen.getByRole('button', { name: 'Home' });
    const scmBtn = screen.getByRole('button', { name: 'Source Control' });
    const artifactsBtn = screen.getByRole('button', { name: 'Artifacts' });

    expect(dashboardBtn.compareDocumentPosition(scmBtn) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(scmBtn.compareDocumentPosition(artifactsBtn) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.queryByRole('button', { name: /Vanta Graph/i })).toBeNull();

    fireEvent.click(scmBtn);
    expect(useAgentWindowStore.getState().view).toBe('scm');
  });

  it('renders ScmSidebar repositories, PR filters, and Git nav counts cleanly', async () => {
    mockInvoke.mockImplementation(async (command) => {
      if (command === 'scm_auth_status') {
        return { authenticated: false, source: 'none', account: null, host: 'github.com' };
      }
      return [];
    });
    const onStatus = vi.fn();
    const onNewPr = vi.fn();
    render(<ScmSidebar onStatusMessage={onStatus} onOpenNewPrModal={onNewPr} />);
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith('scm_auth_status', {
      provider: 'github', host: 'github.com',
    }));

    expect(screen.getAllByText('haru').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText('#42')).toBeTruthy();
    expect(screen.getByText('#18')).toBeTruthy();
    expect(screen.getByText('Branches')).toBeTruthy();
    expect(screen.getByText('12')).toBeTruthy();

    // Filter PR inbox to Draft only
    fireEvent.click(screen.getByRole('tab', { name: 'Draft' }));
    expect(screen.queryByText('#42')).toBeNull();
    expect(screen.getByText('#18')).toBeTruthy();

    // Click Branches nav opens branches workspace tab
    fireEvent.click(screen.getByRole('button', { name: /Branches/i }));
    expect(useScmStore.getState().activeTabId).toBe('tab:branches');
  });

  it('renders CommitGraphTab with SVG lanes and asks confirmation before revert', async () => {
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'scm_commit_graph') {
        return {
          commits: [
            {
              sha: 'a82f1c3d00000000000000000000000000000001',
              shortSha: 'a82f1c3',
              summary: 'Merge pull request #42 from aethlon/agent-runtime',
              message: 'Merge pull request #42 from aethlon/agent-runtime',
              author: 'Aethlon',
              authorEmail: 'aethlon@git.com',
              timestamp: 1_700_000_000,
              relativeTime: '2h ago',
              parents: ['c18d42'],
              lane: 0,
              colorIndex: 0,
              activeLanes: 2,
              edges: [{ fromCol: 0, toCol: 0, isMerge: false, colorIndex: 0 }],
              refs: [{ name: 'main', fullName: 'refs/heads/main', kind: 'head', laneColor: 0 }],
              prNumber: 42,
              isHead: true,
            },
          ],
          nextCursor: null,
          hasMore: false,
        };
      }
      if (cmd === 'scm_commit_detail') {
        return {
          sha: 'a82f1c3d00000000000000000000000000000001',
          shortSha: 'a82f1c3',
          summary: 'Merge pull request #42 from aethlon/agent-runtime',
          body: 'Merge agent runtime improvements.',
          author: 'Aethlon',
          authorEmail: 'aethlon@git.com',
          timestamp: 1_700_000_000,
          relativeTime: '2h ago',
          parents: ['c18d42'],
          refs: [],
          changedFiles: [{ path: 'src/runtime.rs', oldPath: null, status: 'M', additions: 12, deletions: 4 }],
          prNumber: 42,
        };
      }
      return null;
    });

    const onStatus = vi.fn();
    render(<CommitGraphTab repoPath="C:/code/haru" onStatusMessage={onStatus} />);

    expect(await screen.findByText('Merge pull request #42 from aethlon/agent-runtime')).toBeTruthy();
    expect(await screen.findByText('src/runtime.rs')).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: /Revert…/i }));
    expect(screen.getByRole('dialog')).toBeTruthy();
    expect(screen.getByText(/Revert commit a82f1c3/i)).toBeTruthy();
  });

  it('filters partial changes once, stages the selected file and commits only with staged changes', async () => {
    const dir = 'C:/code/haru';
    const path = 'src/main.ts';
    let staged = false;
    mockInvoke.mockImplementation(async (cmd, args) => {
      if (cmd === 'scm_changed_files') return [
        { path, staged, unstaged: !staged, additions: 4, deletions: 2 },
        { path: 'docs/main.md', staged, unstaged: true, additions: 1, deletions: 0 },
      ];
      if (cmd === 'scm_stage_all') staged = true;
      if (cmd === 'scm_file_diff') return { ...args, stagedHunks: [], unstagedHunks: [] };
      return [];
    });
    render(<ChangesTab repoPath={dir} onStatusMessage={vi.fn()} />);
    await screen.findByText('All 2');
    const message = screen.getByLabelText('Commit message');
    fireEvent.change(message, { target: { value: 'Update main' } });
    fireEvent.keyDown(message, { key: 'Enter', ctrlKey: true });
    expect(mockInvoke).not.toHaveBeenCalledWith('scm_commit', expect.anything());
    fireEvent.click(screen.getByText('Stage all'));
    await screen.findByText('Staged 2');
    fireEvent.click(screen.getByText('Unstaged 1'));
    expect(screen.getByText('docs/main.md')).toBeTruthy();
    fireEvent.click(screen.getByText('Stage file'));
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith('scm_stage_file', { dir, path: 'docs/main.md' }));
    fireEvent.change(screen.getByLabelText('Search changes'), { target: { value: 'SRC/' } });
    expect(screen.getByText('No matching changes.')).toBeTruthy();
    fireEvent.click(screen.getByText('All 2'));
    expect(screen.getByText(path)).toBeTruthy();
    await waitFor(() => expect((screen.getByText('Commit') as HTMLButtonElement).disabled).toBe(false));
    fireEvent.keyDown(message, { key: 'Enter', ctrlKey: true });
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith('scm_commit', { dir, message: 'Update main', amend: false }));
  });

  it('toggles individual GitLens editor features independently', () => {
    const st = useEditorSettings.getState();
    st.setGitInlineBlame(false);
    st.setGitCommitHover(false);
    st.setGitFileHistory(false);
    expect(useEditorSettings.getState().gitInlineBlame).toBe(false);
    expect(useEditorSettings.getState().gitCommitHover).toBe(false);
    expect(useEditorSettings.getState().gitFileHistory).toBe(false);
    expect(useEditorSettings.getState().gitLineHistory).toBe(true);
    st.resetEditorSettings();
  });
});
