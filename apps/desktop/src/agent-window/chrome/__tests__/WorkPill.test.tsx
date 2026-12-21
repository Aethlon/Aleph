import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import WorkPill from '../WorkPill';
import { useAgentRunStore } from '../../../store/agentRunStore';
import type { ShellJob } from '../../../lib/api/shellJobs';

const { listMock } = vi.hoisted(() => ({ listMock: vi.fn() }));

vi.mock('../../../lib/api/shellJobs', () => ({
  shellJobList: () => listMock(),
  shellJobCancel: vi.fn(),
}));

vi.mock('../../agentStore', () => ({
  useAgentWindowStore: {
    getState: () => ({ openConversation: vi.fn() }),
  },
}));

function job(overrides: Partial<ShellJob>): ShellJob {
  return {
    job_id: 'job-1',
    command: 'npm run dev',
    pid: 4242,
    log_path: 'C:/tmp/job.log',
    status: 'running',
    approval: 'auto',
    timeout_secs: 600,
    started_at: Date.now(),
    ended_at: null,
    exit_code: null,
    owner_session: 's1',
    ...overrides,
  };
}

afterEach(() => {
  cleanup();
  useAgentRunStore.setState({ runs: [] });
  listMock.mockReset();
});

describe('WorkPill', () => {
  it('renders nothing when the session owns no background work', async () => {
    listMock.mockResolvedValue([]);
    const { container } = render(<WorkPill sessionId="s1" />);
    await waitFor(() => expect(listMock).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });

  it('counts only shells owned by this session', async () => {
    listMock.mockResolvedValue([
      job({}),
      job({ job_id: 'job-2', owner_session: 'someone-else' }),
    ]);
    render(<WorkPill threadId="t1" sessionId="s1" />);
    expect(await screen.findByText('1 shell')).toBeInTheDocument();
  });

  it('keeps running shells from earlier turns but excludes completed jobs', async () => {
    listMock.mockResolvedValue([
      job({}),
      job({ job_id: 'job-2', owner_session: 's2' }),
      job({ job_id: 'job-3', status: 'completed' }),
    ]);
    render(<WorkPill sessionId="s2" sessionIds={['s1', 's2']} />);
    expect(await screen.findByText('2 shells')).toBeInTheDocument();
  });

  it('shows shells and sub-agents together', async () => {
    listMock.mockResolvedValue([job({})]);
    useAgentRunStore.setState({
      runs: [
        {
          id: 'run-1',
          dir: 'C:/project',
          projectName: 'HARU',
          goal: 'Audit the browser panel',
          kind: 'research',
          status: 'running',
          turnsUsed: 2,
          timeMs: 1200,
          startedAt: Date.now(),
          source: 'spawn',
          parentSessionId: 's1',
        },
      ],
    });
    const inspect = vi.fn();
    render(<WorkPill sessionId="s1" onInspect={inspect} />);
    expect(await screen.findByText('1 shell · 1 agent')).toBeInTheDocument();

    // The worker keeps its own bot even when shells are also running.
    fireEvent.click(screen.getByRole('button', { name: /open background work/i }));
    expect(
      document.querySelector('.haw-work-popover .haru-agent-bot[data-state="working"]'),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByText('Audit the browser panel'));
    expect(inspect).toHaveBeenCalledWith('run-1');
    expect(screen.queryByRole('region', { name: 'Background work' })).toBeNull();
  });

  it('uses the role-specific bot when only agents are running', async () => {
    listMock.mockResolvedValue([]);
    useAgentRunStore.setState({
      runs: [
        {
          id: 'run-only',
          dir: 'C:/project',
          projectName: 'HARU',
          goal: 'Audit the browser panel',
          kind: 'research',
          status: 'running',
          turnsUsed: 2,
          timeMs: 1200,
          startedAt: Date.now(),
          source: 'spawn',
          parentSessionId: 's1',
        },
      ],
    });
    render(<WorkPill sessionId="s1" />);
    expect(await screen.findByText('1 agent')).toBeInTheDocument();
    expect(
      document.querySelector('.haw-work-pill .haru-agent-bot[data-bot="orbit"]'),
    ).toBeInTheDocument();
  });

  it('ignores finished jobs', async () => {
    listMock.mockResolvedValue([job({ status: 'completed', exit_code: 0 })]);
    const { container } = render(<WorkPill sessionId="s1" />);
    await waitFor(() => expect(listMock).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });
});
