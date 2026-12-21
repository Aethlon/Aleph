import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import ProjectScopeBar from '../ProjectScopeBar';
import { useHaruStore } from '../../../store/haruStore';
import {
  scmBranches,
  scmChangedFiles,
  scmCheckout,
  scmWorktrees,
  type ScmBranchItem,
  type ScmWorktreeItem,
} from '../../../lib/api/scm';
import {
  remoteServersList,
  remoteServerTest,
  remoteSshConfigDiscover,
  remoteSshConfigImport,
  type RemoteServer,
  type SshConfigDiscovery,
} from '../../../lib/api/remoteServers';
import { clearRepoFactsCache } from '../repoFacts';

vi.mock('../../../lib/api/scm', () => ({
  scmBranches: vi.fn(),
  scmWorktrees: vi.fn(),
  scmChangedFiles: vi.fn(),
  scmCheckout: vi.fn(),
}));

vi.mock('../../../lib/api/remoteServers', () => ({
  remoteServersList: vi.fn(),
  remoteServerTest: vi.fn(),
  remoteSshConfigDiscover: vi.fn(),
  remoteSshConfigImport: vi.fn(),
}));

const EMPTY_DISCOVERY: SshConfigDiscovery = {
  ssh_dir_present: true,
  config_path: 'config',
  hosts: [],
  skipped_patterns: 0,
  included_files: 0,
  notes: [],
};

function branch(name: string, isCurrent = false): ScmBranchItem {
  return {
    name,
    fullName: `refs/heads/${name}`,
    isCurrent,
    isRemote: false,
    upstream: null,
    ahead: 0,
    behind: 0,
    targetSha: 'abc',
    lastCommitSummary: `${name} last commit`,
    lastCommitTime: 1,
  };
}

const WORKTREES: ScmWorktreeItem[] = [
  { path: 'C:/work/haru', branch: 'main', headSha: 'abc', isMain: true, locked: false, prunable: false },
  { path: 'C:/work/wt/feature', branch: 'feature', headSha: 'def', isMain: false, locked: false, prunable: false },
];

const SERVER: RemoteServer = {
  id: 'srv-1',
  name: 'build-box',
  host: '192.168.1.20',
  port: 22,
  username: 'deploy',
  auth_kind: 'key',
  project_dir: null,
  via_server_id: null,
  tags: [],
  fingerprint: null,
  status: 'online',
  last_error: null,
  last_connected_ms: null,
  has_credential: true,
  created_at_ms: 1,
  updated_at_ms: 1,
};

const ORIGINAL_WIDTH = window.innerWidth;

function setViewport(width: number): void {
  Object.defineProperty(window, 'innerWidth', {
    configurable: true,
    writable: true,
    value: width,
  });
  fireEvent(window, new Event('resize'));
}

function renderBar(overrides: Partial<Parameters<typeof ProjectScopeBar>[0]> = {}) {
  const onProjectChange = vi.fn();
  const onToggleWorktree = vi.fn();
  const onBaseBranchChange = vi.fn();
  const onSshServerChange = vi.fn();
  render(
    <ProjectScopeBar
      projectPath="C:/work/haru"
      onProjectChange={onProjectChange}
      worktreeEnabled
      onToggleWorktree={onToggleWorktree}
      baseBranch={null}
      onBaseBranchChange={onBaseBranchChange}
      sshServerId={null}
      onSshServerChange={onSshServerChange}
      {...overrides}
    />,
  );
  return { onProjectChange, onToggleWorktree, onBaseBranchChange, onSshServerChange };
}

describe('ProjectScopeBar', () => {
  beforeEach(() => {
    clearRepoFactsCache();
    vi.mocked(scmBranches).mockResolvedValue([branch('main', true), branch('dev'), branch('feature')]);
    vi.mocked(scmWorktrees).mockResolvedValue(WORKTREES);
    vi.mocked(scmChangedFiles).mockResolvedValue([
      {
        path: 'src/app.ts',
        oldPath: null,
        x: ' ',
        y: 'M',
        staged: false,
        unstaged: true,
        untracked: false,
        conflicted: false,
        additions: 1,
        deletions: 0,
      },
    ]);
    vi.mocked(remoteServersList).mockResolvedValue([SERVER]);
    vi.mocked(remoteSshConfigDiscover).mockResolvedValue(EMPTY_DISCOVERY);
    vi.mocked(remoteServerTest).mockResolvedValue({
      ok: true,
      status: 'online',
      detail: 'ok',
      fingerprint: null,
      host_key_unverified: false,
      latency_ms: 12,
    });
    useHaruStore.setState({
      projects: [
        {
          id: 'p1',
          name: 'HARU',
          path: 'C:/work/haru',
          added_at: 1,
          last_opened_at: 2,
          trusted: true,
        },
        {
          id: 'p2',
          name: 'Other',
          path: 'C:/work/other',
          added_at: 1,
          last_opened_at: 1,
          trusted: true,
        },
      ],
    });
  });

  afterEach(() => {
    useHaruStore.setState({ projects: [] });
    setViewport(ORIGINAL_WIDTH);
    vi.clearAllMocks();
  });

  it('shows a minimal borderless target row without the project path', async () => {
    renderBar();
    expect(screen.getByRole('button', { name: /Location: This computer/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Project: HARU/ })).toBeInTheDocument();
    expect(screen.queryByText('C:/work/haru')).toBeNull();
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Branch: main, 1 uncommitted change/ })).toBeInTheDocument(),
    );
  });

  it('searches projects and keeps a selected marker', async () => {
    const { onProjectChange } = renderBar();
    fireEvent.click(screen.getByRole('button', { name: /Project: HARU/ }));
    expect(screen.getByRole('option', { name: /HARU/ })).toHaveAttribute('aria-selected', 'true');
    fireEvent.change(screen.getByRole('searchbox', { name: 'Search projects' }), {
      target: { value: 'oth' },
    });
    fireEvent.click(screen.getByRole('option', { name: /Other/ }));
    expect(onProjectChange).toHaveBeenCalledWith('C:/work/other');
  });

  it('opens the large project picker with the current project and a new-project action', async () => {
    const { onProjectChange } = renderBar();
    fireEvent.click(screen.getByRole('button', { name: /Project: HARU/ }));
    expect(await screen.findByRole('dialog', { name: 'Choose project' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: /HARU/ })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText('Current')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /New project/ })).toBeInTheDocument();

    fireEvent.change(screen.getByRole('searchbox', { name: 'Search projects' }), {
      target: { value: 'other' },
    });
    expect(screen.queryByRole('option', { name: /HARU/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('option', { name: /Other/ }));
    expect(onProjectChange).toHaveBeenCalledWith('C:/work/other');
  });

  it('lists every saved host and discovered alias while This computer stays selected', async () => {
    vi.mocked(remoteSshConfigDiscover).mockResolvedValue({
      ...EMPTY_DISCOVERY,
      hosts: [
        {
          alias: 'prod',
          host_name: 'prod.example.com',
          username: 'deploy',
          port: 2222,
          source: 'config',
          has_identity_file: true,
          has_proxy_jump: false,
          has_proxy_command: false,
          already_saved: false,
          saved_server_id: null,
        },
      ],
    });
    renderBar();
    fireEvent.click(screen.getByRole('button', { name: /Location: This computer/ }));
    expect(await screen.findByText('build-box')).toBeInTheDocument();
    expect(screen.getByText('prod')).toBeInTheDocument();
    expect(screen.getByRole('menuitemradio', { name: /This computer/ })).toHaveAttribute(
      'aria-checked',
      'true',
    );
  });

  it('blocks a checkout switch on a dirty tree but offers a new worktree', async () => {
    const { onToggleWorktree } = renderBar({ worktreeEnabled: false });
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Branch: main/ })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole('button', { name: /Branch: main/ }));
    fireEvent.click(await screen.findByRole('button', { name: /Current branch/ }));
    const dev = await screen.findByRole('menuitemradio', { name: /dev/ });
    expect(dev).toBeDisabled();
    expect(screen.getByText(/Switching here is blocked/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('menuitemradio', { name: /Work in a new worktree/ }));
    expect(onToggleWorktree).toHaveBeenCalledTimes(1);
  });

  it('asks before switching a clean checkout and then calls scmCheckout', async () => {
    vi.mocked(scmChangedFiles).mockResolvedValue([]);
    renderBar({ worktreeEnabled: false });
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Branch: main/ })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole('button', { name: /Branch: main/ }));
    fireEvent.click(await screen.findByRole('button', { name: /Current branch/ }));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /dev/ }));
    expect(scmCheckout).not.toHaveBeenCalled();
    expect(screen.getByText(/Switch this checkout to/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Switch checkout' }));
    await waitFor(() => expect(scmCheckout).toHaveBeenCalledWith('C:/work/haru', 'dev'));
  });

  it('uses a chosen branch as the base for a new worktree without switching it', async () => {
    const { onBaseBranchChange } = renderBar({ worktreeEnabled: true });
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Branch: main/ })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole('button', { name: /Branch: main/ }));
    fireEvent.click(await screen.findByRole('button', { name: /Base branch/ }));
    expect(
      await screen.findByText(/Also checked out in C:\/work\/wt\/feature/),
    ).toBeInTheDocument();
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /dev/ }));
    expect(onBaseBranchChange).toHaveBeenCalledWith('dev');
    expect(scmCheckout).not.toHaveBeenCalled();
  });

  it('keeps a detached HEAD visible and offers a branch to attach', async () => {
    vi.mocked(scmBranches).mockResolvedValue([branch('dev'), branch('feature')]);
    renderBar({ worktreeEnabled: false });
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Branch: Detached HEAD/ })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole('button', { name: /Branch: Detached HEAD/ }));
    expect(await screen.findByText(/HEAD is detached/)).toBeInTheDocument();
  });

  it('marks branches already held by another worktree as in use', async () => {
    vi.mocked(scmChangedFiles).mockResolvedValue([]);
    renderBar({ worktreeEnabled: false });
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Branch: main/ })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole('button', { name: /Branch: main/ }));
    fireEvent.click(await screen.findByRole('button', { name: /Current branch/ }));
    expect(await screen.findByRole('menuitemradio', { name: /feature/ })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: /Existing worktrees/ }));
    expect(screen.getByText('C:/work/wt/feature')).toBeInTheDocument();
  });

  it('shows a non-Git folder as such and disables worktree creation', async () => {
    const failure = () => Promise.reject(new Error('not a git repository'));
    vi.mocked(scmBranches).mockImplementation(failure);
    vi.mocked(scmWorktrees).mockImplementation(failure);
    vi.mocked(scmChangedFiles).mockImplementation(failure);
    renderBar({ worktreeEnabled: false });
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Branch: No Git repository/ })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole('button', { name: /Branch: No Git repository/ }));
    await waitFor(() => expect(screen.getByText(/Branch details are unavailable/)).toBeInTheDocument());
    expect(screen.getByRole('menuitemradio', { name: /Work in a new worktree/ })).toBeDisabled();
  });

  it('selects a saved SSH host as a remote-tools target', async () => {
    const { onSshServerChange } = renderBar();
    fireEvent.click(screen.getByRole('button', { name: /Location: This computer/ }));
    await waitFor(() => expect(screen.getByText('build-box')).toBeInTheDocument());
    fireEvent.click(screen.getByRole('menuitemradio', { name: /build-box/ }));
    expect(onSshServerChange).toHaveBeenCalledWith('srv-1');
  });

  it('imports a discovered SSH config alias without connecting', async () => {
    const imported: RemoteServer = {
      ...SERVER,
      id: 'srv-2',
      name: 'prod',
      host: 'prod.example.com',
      port: 2222,
      username: 'deploy',
      status: 'needs_credential',
      has_credential: false,
    };
    vi.mocked(remoteSshConfigDiscover).mockResolvedValue({
      ...EMPTY_DISCOVERY,
      hosts: [
        {
          alias: 'prod',
          host_name: 'prod.example.com',
          username: 'deploy',
          port: 2222,
          source: 'config',
          has_identity_file: true,
          has_proxy_jump: false,
          has_proxy_command: false,
          already_saved: false,
          saved_server_id: null,
        },
      ],
    });
    vi.mocked(remoteSshConfigImport).mockResolvedValue(imported);
    const { onSshServerChange } = renderBar();
    await waitFor(() =>
      expect(remoteSshConfigDiscover).toHaveBeenCalledWith('C:/work/haru'),
    );
    fireEvent.click(screen.getByRole('button', { name: /Location: This computer/ }));
    expect(await screen.findByText('Found in ~/.ssh/config')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('menuitem', { name: /prod/ }));
    await waitFor(() =>
      expect(remoteSshConfigImport).toHaveBeenCalledWith('prod', 'C:/work/haru'),
    );
    expect(onSshServerChange).toHaveBeenCalledWith('srv-2');
    expect(remoteServerTest).not.toHaveBeenCalled();
  });

  it('marks every discovered alias as saved once it has a profile', async () => {
    vi.mocked(remoteSshConfigDiscover).mockResolvedValue({
      ...EMPTY_DISCOVERY,
      hosts: [
        {
          alias: 'prod',
          host_name: 'prod.example.com',
          username: 'deploy',
          port: 2222,
          source: 'config',
          has_identity_file: true,
          has_proxy_jump: false,
          has_proxy_command: false,
          already_saved: true,
          saved_server_id: 'srv-2',
        },
      ],
    });
    vi.mocked(remoteServersList).mockResolvedValue([SERVER]);
    renderBar();
    fireEvent.click(screen.getByRole('button', { name: /Location: This computer/ }));
    expect(
      await screen.findByText('All ~/.ssh/config aliases are already saved.'),
    ).toBeInTheDocument();
  });

  it('keeps a proxy-routed alias visible without importing it', async () => {
    vi.mocked(remoteSshConfigDiscover).mockResolvedValue({
      ...EMPTY_DISCOVERY,
      hosts: [
        {
          alias: 'private',
          host_name: '10.0.0.4',
          username: 'deploy',
          port: 22,
          source: 'config',
          has_identity_file: false,
          has_proxy_jump: true,
          has_proxy_command: false,
          already_saved: false,
          saved_server_id: null,
        },
      ],
    });
    renderBar();
    fireEvent.click(screen.getByRole('button', { name: /Location: This computer/ }));
    expect(await screen.findByText('Found in ~/.ssh/config')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('menuitem', { name: /private/ }));
    expect(await screen.findByText(/does not import jump routes/)).toBeInTheDocument();
    expect(remoteSshConfigImport).not.toHaveBeenCalled();
  });

  it('shows a readable SSH config state when ~/.ssh is absent', async () => {
    vi.mocked(remoteSshConfigDiscover).mockResolvedValue({
      ...EMPTY_DISCOVERY,
      ssh_dir_present: false,
      config_path: null,
    });
    renderBar();
    fireEvent.click(screen.getByRole('button', { name: /Location: This computer/ }));
    expect(
      await screen.findByText('No ~/.ssh folder was found on this computer.'),
    ).toBeInTheDocument();
  });

  it('renders the remote-tools mode with manage and clear actions', async () => {
    renderBar({ sshServerId: 'srv-1' });
    expect(await screen.findByText(/Tools run on build-box/)).toBeInTheDocument();
    expect(screen.getByText(/agent stays on this computer/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Run locally' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Clear' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Manage hosts' })).toBeInTheDocument();
  });

  it('locks every target while a submit is in flight', () => {
    renderBar({ busy: true });
    expect(screen.getByRole('button', { name: /Location: This computer/ })).toBeDisabled();
    expect(screen.getByRole('button', { name: /Project: HARU/ })).toBeDisabled();
    expect(screen.getByRole('button', { name: /Branch: Checking Git/ })).toBeDisabled();
  });

  it('opens scope pickers as bottom sheets on narrow widths, with backdrop dismiss', async () => {
    setViewport(390);
    renderBar();
    fireEvent.click(screen.getByRole('button', { name: /Location: This computer/ }));

    // One shared sheet: backdrop + grabber/close chrome on the menu itself.
    expect(await screen.findByRole('menu', { name: 'Where this session runs' })).toHaveClass(
      'haw-scope-sheet',
    );
    expect(document.querySelector('.haw-scope-sheet-grabber')).not.toBeNull();
    expect(document.querySelector('.haw-scope-sheet-backdrop')).not.toBeNull();

    // Backdrop click dismisses the sheet.
    fireEvent.click(document.querySelector('.haw-scope-sheet-backdrop')!);
    await waitFor(() =>
      expect(screen.queryByRole('menu', { name: 'Where this session runs' })).toBeNull(),
    );
    expect(document.querySelector('.haw-scope-sheet-backdrop')).toBeNull();
  });

  it('closes the narrow sheet from its close button and on Escape, restoring focus', async () => {
    setViewport(390);
    renderBar();
    const trigger = screen.getByRole('button', { name: /Location: This computer/ });
    fireEvent.click(trigger);
    expect(await screen.findByRole('menu', { name: 'Where this session runs' })).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Close' }));
    await waitFor(() =>
      expect(screen.queryByRole('menu', { name: 'Where this session runs' })).toBeNull(),
    );

    fireEvent.click(trigger);
    expect(await screen.findByRole('menu', { name: 'Where this session runs' })).toBeInTheDocument();
    fireEvent.keyDown(document, { key: 'Escape' });
    await waitFor(() =>
      expect(screen.queryByRole('menu', { name: 'Where this session runs' })).toBeNull(),
    );
    expect(document.activeElement).toBe(trigger);
  });

  it('keeps the desktop popover without sheet chrome', async () => {
    renderBar();
    fireEvent.click(screen.getByRole('button', { name: /Location: This computer/ }));
    const menu = await screen.findByRole('menu', { name: 'Where this session runs' });
    expect(menu).not.toHaveClass('haw-scope-sheet');
    expect(document.querySelector('.haw-scope-sheet-backdrop')).toBeNull();
    expect(document.querySelector('.haw-scope-sheet-grabber')).toBeNull();
  });

  it('gives the narrow sheet a real title and one plain close control', async () => {
    setViewport(390);
    renderBar();
    fireEvent.click(screen.getByRole('button', { name: /Location: This computer/ }));
    const menu = await screen.findByRole('menu', { name: 'Where this session runs' });

    // The title lives in the sheet header, not as a stray "Local" label next
    // to the X.
    expect(within(menu).getByText('Where this session runs')).toHaveClass(
      'haw-scope-sheet-title',
    );
    expect(screen.queryByText('Local')).toBeNull();
    expect(within(menu).getByRole('button', { name: 'Close' })).toHaveClass(
      'haw-scope-sheet-close',
    );
  });

  it('degrades unavailable SSH hosts to one quiet line with a single retry', async () => {
    const transport = new Error(
      '[tauri-inproc] transport unavailable: no __TAURI_INTERNALS__ on window',
    );
    vi.mocked(remoteServersList).mockRejectedValue(transport);
    vi.mocked(remoteSshConfigDiscover).mockRejectedValue(transport);
    setViewport(390);
    renderBar();
    fireEvent.click(screen.getByRole('button', { name: /Location: This computer/ }));
    await screen.findByRole('menu', { name: 'Where this session runs' });

    expect(await screen.findByText("SSH hosts aren't available here")).toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: /^retry$/i })).toHaveLength(1);
    // No raw transport text, no second error block, no duplicate retry link.
    expect(screen.queryByText(/transport unavailable/)).toBeNull();
    expect(screen.queryByText(/__TAURI_INTERNALS__/)).toBeNull();
    expect(screen.queryByText(/Could not read ~\/.ssh\/config/)).toBeNull();

    // The one Retry reloads both sources and recovers the section.
    vi.mocked(remoteServersList).mockResolvedValue([]);
    vi.mocked(remoteSshConfigDiscover).mockResolvedValue(EMPTY_DISCOVERY);
    fireEvent.click(screen.getByRole('button', { name: /^retry$/i }));
    expect(
      await screen.findByText('No saved SSH hosts yet. Import one below or add it in Settings.'),
    ).toBeInTheDocument();
    expect(screen.queryByText("SSH hosts aren't available here")).toBeNull();
    expect(screen.queryByRole('button', { name: /^retry$/i })).toBeNull();
  });

  it('keeps one project chip on the narrow target row and drops the duplicate branch chip', () => {
    setViewport(390);
    renderBar({ projectPath: null });

    expect(screen.getByRole('button', { name: /Location: This computer/ })).toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: /No project/ })).toHaveLength(1);
    expect(screen.queryByRole('button', { name: /^Branch:/ })).toBeNull();
    expect(document.querySelector('.haw-scope-bar')).not.toBeNull();
  });
});
