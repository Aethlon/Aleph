import { describe, expect, it, vi, beforeEach } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';

const h = vi.hoisted(() => {
  const state = {
    currentDir: 'C:/proj',
    createTerminalTab: vi.fn(),
    addNotification: vi.fn(),
  };
  const useStore = (selector?: (s: typeof state) => unknown) => (selector ? selector(state) : state);
  (useStore as unknown as { getState: () => typeof state }).getState = () => state;
  return {
    state,
    useStore,
    useHaruStore: (selector?: (s: { currentProject: { path: string } }) => unknown) => {
      const s = { currentProject: { path: 'C:/proj' } };
      return selector ? selector(s) : s;
    },
    githubActionsRepo: vi.fn(),
    githubActionsRuns: vi.fn(),
    sshTunnelList: vi.fn(),
    runTaskInTerminal: vi.fn(),
  };
});

vi.mock('../../../store', () => ({ useStore: h.useStore }));
vi.mock('../../../store/haruStore', () => ({ useHaruStore: h.useHaruStore }));
vi.mock('../../../lib/api/devops', () => ({
  githubActionsRepo: h.githubActionsRepo,
  githubActionsRuns: h.githubActionsRuns,
  sshTunnelList: h.sshTunnelList,
  sshTunnelStart: vi.fn(),
  sshTunnelStop: vi.fn(),
  sshTest: vi.fn(),
  sshExec: vi.fn(),
  sshListDir: vi.fn(),
  sshReadFile: vi.fn(),
  sshWriteFile: vi.fn(),
  sshTerminalCommand: () => 'ssh deploy@example.com',
}));
vi.mock('../../terminal/runHandoff', () => ({ runTaskInTerminal: h.runTaskInTerminal }));

import DevOpsPanel from '../DevOpsPanel';

beforeEach(() => {
  h.githubActionsRepo.mockReset().mockResolvedValue({ owner: 'acme', repo: 'app', provider: 'github' });
  h.githubActionsRuns.mockReset().mockResolvedValue([{
    id: 1,
    name: 'Build & Test',
    displayTitle: 'main build',
    branch: 'main',
    event: 'push',
    status: 'completed',
    conclusion: 'success',
    createdAt: '2026-11-10T00:00:00Z',
    htmlUrl: 'https://github.com/acme/app/actions/runs/1',
  }]);
  h.sshTunnelList.mockReset().mockResolvedValue([]);
});

describe('DevOps panel', () => {
  it('loads the GitHub Actions run list for the project remote', async () => {
    render(<DevOpsPanel />);
    expect(screen.getByText('Pipelines')).toBeInTheDocument();
    await waitFor(() => expect(h.githubActionsRuns).toHaveBeenCalledWith('C:/proj', 20));
    expect(await screen.findByText('Build & Test')).toBeInTheDocument();
    expect(screen.getByText(/acme\/app/)).toBeInTheDocument();
  });
});
