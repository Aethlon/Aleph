// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';

const state = vi.hoisted(() => ({
  board: { tasks: [], dispatches: [], messages: [], gates: [] } as {
    tasks: unknown[];
    dispatches: unknown[];
    messages: unknown[];
    gates: unknown[];
  },
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (command: string) => {
    if (command === 'supervision_board') return state.board;
    return null;
  }),
}));

import DelegationGroup from '../DelegationGroup';
import {
  basename,
  isActiveStatus,
  messageKindLabel,
  recentMessages,
  showsOutputText,
  workerTiming,
} from '../delegationDetail';
import { Bubble, LiveActivityLine, WorkBurst } from '../Transcript';
import { useAgentRunStore, type AgentRun } from '../../../../store/agentRunStore';
import { useAgentWindowStore } from '../../../agentStore';
import { globalEventBus } from '../../../../lib/agent/stream/event-bus';
import { invoke } from '@tauri-apps/api/core';
import type { DelegateWorker } from '../../../../components/ai-elements/delegation';
import type { ThreadMessage, ThreadTool } from '../conversationModel';

function delegateTool(index: number, status = 'ok'): ThreadTool {
  return {
    id: `call-${index}`,
    name: 'delegate_task',
    status,
    input: { task: `Investigate file ${index}`, kind: index % 3 === 0 ? 'research' : 'edit' },
    output: JSON.stringify({
      sub_agent_id: `worker-${index}`,
      task_id: `task-${index}`,
      dispatch_id: `dispatch-${index}`,
      status: 'running',
    }),
  };
}

function liveRun(index: number, overrides: Partial<AgentRun>): AgentRun {
  return {
    id: `worker-${index}`,
    dir: 'C:/project',
    projectName: 'Aleph',
    goal: `Investigate file ${index}`,
    kind: 'edit',
    status: 'running',
    turnsUsed: 1,
    timeMs: 0,
    startedAt: 10 + index,
    source: 'spawn',
    parentSessionId: 'session-1',
    ...overrides,
  };
}

function boardFor(count: number) {
  const tasks = [];
  const dispatches = [];
  for (let i = 0; i < count; i += 1) {
    const failed = i === 20 || i === 21;
    const running = i === 0 || i === 1;
    const status = failed ? 'failed' : running ? 'running' : 'completed';
    tasks.push({
      id: `task-${i}`,
      project_dir: 'C:/project',
      parent_thread_id: 'thread-1',
      title: i === 0 ? 'Audit auth' : `Task ${i}`,
      description: `Investigate file ${i}`,
      kind: i % 3 === 0 ? 'research' : 'edit',
      status: failed ? 'failed' : running ? 'running' : 'done',
      worktree: null,
      created_at_ms: 1,
      updated_at_ms: 2,
    });
    dispatches.push({
      id: `dispatch-${i}`,
      task_id: `task-${i}`,
      sub_agent_id: `worker-${i}`,
      worktree: null,
      status,
      started_at_ms: 10 + i,
      ended_at_ms: running ? null : 20 + i,
      summary: failed ? null : `Worker ${i} finished`,
      error: failed ? 'Test suite failed' : null,
      changed_files: failed ? [] : [`src/file-${i}.ts`],
    });
  }
  return {
    tasks,
    dispatches,
    messages: [
      { id: 'm0', task_id: 'task-0', dispatch_id: 'dispatch-0', kind: 'worker_note', body: 'Reading the auth routes', read: false, created_at_ms: 100 },
      { id: 'm1', task_id: 'task-0', dispatch_id: 'dispatch-0', kind: 'worker_done', body: 'Auth audit complete', read: false, created_at_ms: 200 },
      { id: 'm2', task_id: 'task-20', dispatch_id: 'dispatch-20', kind: 'worker_done', body: 'Suite failed on startup', read: false, created_at_ms: 300 },
    ],
    gates: [],
  };
}

const originalRuns = useAgentRunStore.getState().runs;

beforeEach(() => {
  state.board = boardFor(23);
  useAgentRunStore.setState({
    runs: [
      liveRun(0, {
        status: 'running',
        currentTool: 'npm test',
        currentFile: 'src/app.ts',
        turnsUsed: 2,
        timeMs: 4000,
        modifiedFiles: ['src/auth.ts'],
      }),
      liveRun(1, { status: 'running', currentTool: 'grep' }),
      liveRun(2, { status: 'completed' }),
    ],
  });
});

afterEach(() => {
  useAgentRunStore.setState({ runs: originalRuns });
});

describe('DelegationGroup', () => {
  it('collapses a 23-worker swarm into one line with accurate counts', async () => {
    const tools = Array.from({ length: 23 }, (_, index) => delegateTool(index));
    const { container } = render(<DelegationGroup tools={tools} />);

    await waitFor(() => expect(screen.getByText('2 running · 19 done · 2 failed')).toBeInTheDocument());
    const trigger = screen.getByRole('button', { name: /Delegating Swarm 23 workers/ });
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    expect(screen.getByText('Swarm')).toBeInTheDocument();
    expect(container.querySelector('.haru-delegation-swarm')?.textContent).toBe('Swarm');
    expect(screen.getByText('23 workers')).toBeInTheDocument();
    expect(container.querySelectorAll('.haru-delegation-worker')).toHaveLength(0);
    expect(container.querySelector('.haru-agent-bot')).toBeNull();
    expect(screen.queryByText('Orbit')).toBeNull();

    fireEvent.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    expect(container.querySelectorAll('.haru-delegation-worker')).toHaveLength(23);
    // The first worker is selected so its detail tabs are reachable at once.
    expect(screen.getByRole('tab', { name: 'Progress' })).toHaveAttribute('aria-selected', 'true');
  });

  it('navigates progress, details, transcript and results from live + supervision', async () => {
    const tools = Array.from({ length: 23 }, (_, index) => delegateTool(index));
    const onOpenFile = vi.fn();
    const { container } = render(<DelegationGroup tools={tools} onOpenFile={onOpenFile} />);
    await waitFor(() => expect(screen.getByText('2 running · 19 done · 2 failed')).toBeInTheDocument());
    fireEvent.click(screen.getByRole('button', { name: /Delegating Swarm 23 workers/ }));

    // Header identifies the worker at a glance: status, turns, elapsed, task.
    const head = container.querySelector('.haru-delegation-head');
    expect(head?.textContent).toContain('Running · npm test');
    expect(head?.textContent).toContain('2 turns');
    expect(head?.textContent).toContain('4s');
    expect(head?.textContent).toContain('Audit auth');

    // Live progress for worker 0, with the current file openable.
    const panel = screen.getByRole('tabpanel');
    expect(within(panel).getByRole('heading', { name: 'Now' })).toBeInTheDocument();
    expect(within(panel).getByText('npm test')).toBeInTheDocument();
    expect(within(panel).getByText('app.ts')).toBeInTheDocument();
    expect(within(panel).getByText('4s')).toBeInTheDocument();
    fireEvent.click(within(panel).getByText('app.ts'));
    expect(onOpenFile).toHaveBeenCalledWith('src/app.ts');

    // Recent activity is the newest supervision messages.
    expect(within(panel).getByRole('heading', { name: 'Recent activity' })).toBeInTheDocument();
    expect(within(panel).getByText('Reading the auth routes')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: 'Details' }));
    expect(screen.getByText('worker-0')).toBeInTheDocument();
    expect(screen.getByText('Audit auth')).toBeInTheDocument();
    expect(within(panel).getByText('Investigate file 0')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: 'Transcript' }));
    expect(await screen.findByText('Reading the auth routes')).toBeInTheDocument();
    expect(screen.getByText('Auth audit complete')).toBeInTheDocument();
    expect(within(panel).getByText('Note')).toBeInTheDocument();
    expect(within(panel).getByText('Done')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: 'Results' }));
    expect(screen.getByRole('heading', { name: 'Summary' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'auth.ts' }));
    expect(onOpenFile).toHaveBeenCalledWith('src/auth.ts');
  });

  it('exposes the worker detail as an accessible, keyboard-navigable tablist', async () => {
    const tools = Array.from({ length: 23 }, (_, index) => delegateTool(index));
    render(<DelegationGroup tools={tools} />);
    await waitFor(() => expect(screen.getByText('2 running · 19 done · 2 failed')).toBeInTheDocument());
    fireEvent.click(screen.getByRole('button', { name: /Delegating Swarm 23 workers/ }));

    const progress = screen.getByRole('tab', { name: 'Progress' });
    const details = screen.getByRole('tab', { name: 'Details' });
    const panel = screen.getByRole('tabpanel');
    expect(progress).toHaveAttribute('aria-selected', 'true');
    expect(progress).toHaveAttribute('tabindex', '0');
    expect(details).toHaveAttribute('tabindex', '-1');
    expect(progress).toHaveAttribute('aria-controls', panel.id);
    expect(panel).toHaveAttribute('aria-labelledby', progress.id);

    progress.focus();
    fireEvent.keyDown(progress, { key: 'ArrowRight' });
    expect(details).toHaveAttribute('aria-selected', 'true');
    expect(details).toHaveFocus();
    expect(screen.getByRole('tabpanel')).toHaveAttribute('aria-labelledby', details.id);

    const results = screen.getByRole('tab', { name: 'Results' });
    fireEvent.keyDown(details, { key: 'End' });
    expect(results).toHaveAttribute('aria-selected', 'true');
    expect(results).toHaveFocus();
    fireEvent.keyDown(results, { key: 'Home' });
    expect(progress).toHaveAttribute('aria-selected', 'true');
    expect(progress).toHaveFocus();
  });

  it('shows failure and results for a worker evicted from the capped run store', async () => {
    const tools = Array.from({ length: 23 }, (_, index) => delegateTool(index));
    render(<DelegationGroup tools={tools} />);
    await waitFor(() => expect(screen.getByText('2 running · 19 done · 2 failed')).toBeInTheDocument());
    fireEvent.click(screen.getByRole('button', { name: /Delegating Swarm 23 workers/ }));

    fireEvent.click(screen.getByRole('button', { name: /Investigate file 20/ }));
    expect(screen.getAllByText('Failed').length).toBeGreaterThan(0);
    expect(screen.getByRole('tab', { name: 'Progress' })).toHaveAttribute('aria-selected', 'true');

    fireEvent.click(screen.getByRole('tab', { name: 'Transcript' }));
    expect(screen.getByText('Suite failed on startup')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: 'Results' }));
    expect(screen.getByText('Test suite failed')).toBeInTheDocument();
  });

  it('reads as a minimal completion notice once every worker is done', async () => {
    const tools = Array.from({ length: 3 }, (_, index) => ({
      ...delegateTool(index),
      output: JSON.stringify({ sub_agent_id: `worker-${index}`, status: 'completed' }),
    }));
    state.board = {
      tasks: [],
      dispatches: tools.map((_, index) => ({
        id: `dispatch-${index}`,
        task_id: `task-${index}`,
        sub_agent_id: `worker-${index}`,
        worktree: null,
        status: 'completed',
        started_at_ms: 1,
        ended_at_ms: 2,
        summary: `Done ${index}`,
        error: null,
        changed_files: [],
      })),
      messages: [],
      gates: [],
    };
    useAgentRunStore.setState({ runs: [] });
    const { container } = render(<DelegationGroup tools={tools} />);

    await waitFor(() => expect(screen.getByText('Delegated')).toBeInTheDocument());
    expect(screen.getByText('3 workers')).toBeInTheDocument();
    expect(screen.getByText('done')).toBeInTheDocument();
    expect(container.querySelector('.haru-tool-verb')?.classList.contains('haru-shimmer')).toBe(false);
    expect(screen.queryByText(/running|failed/)).toBeNull();
  });

  it('shows per-tab empty states before any live or board data arrives', () => {
    state.board = { tasks: [], dispatches: [], messages: [], gates: [] };
    useAgentRunStore.setState({ runs: [] });
    const tool: ThreadTool = {
      id: 'queued-1',
      name: 'delegate_task',
      status: 'running',
      input: { task: 'Wait in line' },
      output: '',
    };
    const { container } = render(<DelegationGroup tools={[tool]} />);
    fireEvent.click(screen.getByRole('button', { name: /Delegating 1 worker/ }));

    expect(container.querySelector('.haru-delegation-head-status')?.textContent).toContain('Running');
    const panel = screen.getByRole('tabpanel');
    expect(within(panel).getByText('No progress recorded yet.')).toBeInTheDocument();
    expect(within(panel).getByText('No worker messages yet.')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: 'Transcript' }));
    expect(within(panel).getByText('No worker messages yet.')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: 'Results' }));
    expect(within(panel).getByText('No results yet.')).toBeInTheDocument();
  });
});

describe('grouped delegation in the transcript', () => {
  it('renders consecutive delegations as one disclosure instead of repeated cards', async () => {
    const messages: ThreadMessage[] = [0, 1, 2].map((index) => ({
      key: `a${index}`,
      role: 'assistant',
      content: '',
      ts: index,
      tools: [{
        ...delegateTool(index),
        output: JSON.stringify({ sub_agent_id: `worker-${index}`, status: 'completed' }),
      }],
    }));
    state.board = { tasks: [], dispatches: [], messages: [], gates: [] };
    useAgentRunStore.setState({ runs: [] });
    const { container } = render(<WorkBurst messages={messages} baseDir="" />);

    expect(container.querySelectorAll('.haru-delegation-group')).toHaveLength(1);
    expect(container.querySelectorAll('.haru-delegate-card')).toHaveLength(0);
    expect(container.querySelectorAll('.haru-agent-bot')).toHaveLength(0);
    await waitFor(() => expect(screen.getByText('Delegated')).toBeInTheDocument());
    expect(screen.getByText('3 workers')).toBeInTheDocument();
    expect(screen.getByText('done')).toBeInTheDocument();
  });

  it('keeps a historical partial answer visible beside a delegation', async () => {
    state.board = { tasks: [], dispatches: [], messages: [], gates: [] };
    useAgentRunStore.setState({ runs: [] });
    render(
      <Bubble
        message={{
          key: 'partial',
          role: 'assistant',
          content: 'Partial answer preserved',
          ts: 1,
          tools: [{
            name: 'delegate_task',
            status: 'ok',
            input: { task: 'Check the parser' },
            output: JSON.stringify({ sub_agent_id: 'worker-x', status: 'completed' }),
          }],
        }}
      />,
    );
    expect(screen.getByText('Partial answer preserved')).toBeInTheDocument();
    expect(document.querySelector('.haru-agent-bot')).toBeNull();
    await waitFor(() => expect(screen.getByText('Delegated')).toBeInTheDocument());
  });
});

function batchSnapshot(key: string, states: string[], withResults = false) {
  const counts: Record<string, number> = {
    total: states.length,
    queued: 0,
    running: 0,
    done: 0,
    failed: 0,
    cancelled: 0,
  };
  for (const state of states) counts[state] = (counts[state] ?? 0) + 1;
  return {
    batch_id: `swarm-${key}`,
    key,
    project_dir: 'C:/project',
    status: states.includes('running') ? 'running' : states.includes('queued') ? 'queued' : 'completed',
    cancelled: false,
    concurrency: 4,
    max_retries: 1,
    created_at_ms: 1,
    updated_at_ms: 2,
    counts,
    items: states.map((state, index) => ({
      index,
      id: `item-${index}`,
      title: `Batch task ${index}`,
      kind: 'edit',
      state,
      attempts: 1,
      task_id: `task-${index}`,
      dispatch_id: `dispatch-${index}`,
      sub_agent_id: `worker-${index}`,
      updated_at_ms: 1000 + index,
      ...(withResults
        ? {
            summary: state === 'done' ? `Batch summary ${index}` : null,
            error: state === 'failed' ? `Batch error ${index}` : null,
            changed_files: state === 'done' ? [`src/batch-${index}.ts`] : [],
          }
        : {}),
    })),
  };
}

describe('swarm threshold and batch shapes', () => {
  it('omits the Swarm label at 20 workers and shows it above 20', async () => {
    state.board = { tasks: [], dispatches: [], messages: [], gates: [] };
    useAgentRunStore.setState({ runs: [] });
    const doneTools = (count: number) =>
      Array.from({ length: count }, (_, index) => ({
        ...delegateTool(index),
        output: JSON.stringify({ sub_agent_id: `worker-${index}`, status: 'completed' }),
      }));

    const view = render(<DelegationGroup tools={doneTools(20)} />);
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Delegated 20 workers, done/ })).toBeInTheDocument(),
    );
    expect(screen.queryByText('Swarm')).toBeNull();
    view.unmount();

    const view2 = render(<DelegationGroup tools={doneTools(21)} />);
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Delegated Swarm 21 workers, done/ })).toBeInTheDocument(),
    );
    expect(screen.getByText('Swarm')).toBeInTheDocument();
    view2.unmount();
  });

  it('shows a 100-worker batch as a Swarm with accurate counts and per-item rows', () => {
    state.board = { tasks: [], dispatches: [], messages: [], gates: [] };
    useAgentRunStore.setState({ runs: [] });
    const states = [
      ...Array(5).fill('queued'),
      ...Array(10).fill('running'),
      ...Array(60).fill('done'),
      ...Array(20).fill('failed'),
      ...Array(5).fill('cancelled'),
    ];
    const tool: ThreadTool = {
      id: 'batch-100',
      name: 'swarm_batch',
      status: 'ok',
      input: { op: 'results', key: 'hundred' },
      output: JSON.stringify(batchSnapshot('hundred', states, true)),
    };
    const { container } = render(<DelegationGroup tools={[tool]} />);

    const trigger = screen.getByRole('button', { name: /Delegating Swarm 100 workers/ });
    expect(screen.getByText('Swarm')).toBeInTheDocument();
    expect(screen.getByText('100 workers')).toBeInTheDocument();
    expect(
      screen.getByText('10 running · 5 queued · 60 done · 20 failed · 5 cancelled'),
    ).toBeInTheDocument();

    fireEvent.click(trigger);
    expect(container.querySelectorAll('.haru-delegation-worker')).toHaveLength(100);
    fireEvent.click(screen.getByRole('button', { name: /Batch task 0/ }));
    fireEvent.click(screen.getByRole('tab', { name: 'Details' }));
    expect(screen.getByText('hundred')).toBeInTheDocument();
    expect(screen.getByText('item-0')).toBeInTheDocument();
    expect(screen.getByText('swarm_batch')).toBeInTheDocument();
  });

  it('wires code_mode printed snapshots and supervision transcript/results into the group', async () => {
    state.board = {
      tasks: [{
        id: 'task-0', project_dir: 'C:/project', parent_thread_id: 't', title: 'Fix UI',
        description: 'x', kind: 'edit', status: 'done', worktree: null, created_at_ms: 1, updated_at_ms: 2,
      }],
      dispatches: [{
        id: 'dispatch-0', task_id: 'task-0', sub_agent_id: 'worker-0', worktree: null,
        status: 'completed', started_at_ms: 1, ended_at_ms: 2,
        summary: 'Supervision summary', error: null, changed_files: ['src/from-board.ts'],
      }],
      messages: [{
        id: 'm1', task_id: 'task-0', dispatch_id: 'dispatch-0', kind: 'worker_note',
        body: 'Worker note from board', read: false, created_at_ms: 5,
      }],
      gates: [],
    };
    useAgentRunStore.setState({ runs: [] });
    const output = [
      JSON.stringify(batchSnapshot('ui', ['running', 'queued', 'running'])),
      'Code Mode calls (2)',
      '- [1] swarm_batch ok (12 ms)',
      '- [2] swarm_batch ok (8 ms)',
      JSON.stringify(batchSnapshot('ui', ['done', 'failed', 'done'], true)),
    ].join('\n');
    const tool: ThreadTool = {
      id: 'cm-1', name: 'code_mode', status: 'ok', input: { code: 'await haru.swarm(...)' }, output,
    };
    const onOpenFile = vi.fn();
    render(<DelegationGroup tools={[tool]} onOpenFile={onOpenFile} />);

    await waitFor(() => expect(screen.getByText('2 done · 1 failed')).toBeInTheDocument());
    fireEvent.click(screen.getByRole('button', { name: /Delegated 3 workers, 2 done · 1 failed/ }));

    // Worker 0: results and transcript come from the supervision board.
    fireEvent.click(screen.getByRole('tab', { name: 'Results' }));
    expect(screen.getByText('Supervision summary')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'from-board.ts' }));
    expect(onOpenFile).toHaveBeenCalledWith('src/from-board.ts');
    fireEvent.click(screen.getByRole('tab', { name: 'Transcript' }));
    expect(screen.getByText('Worker note from board')).toBeInTheDocument();

    // Worker 1: failed item uses the snapshot's error when no board row exists.
    fireEvent.click(screen.getByRole('button', { name: /Batch task 1/ }));
    fireEvent.click(screen.getByRole('tab', { name: 'Results' }));
    expect(screen.getByText('Batch error 1')).toBeInTheDocument();

    // Worker 2: done item without a board row keeps its snapshot summary/file.
    fireEvent.click(screen.getByRole('button', { name: /Batch task 2/ }));
    expect(screen.getByText('Batch summary 2')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'batch-2.ts' }));
    expect(onOpenFile).toHaveBeenCalledWith('src/batch-2.ts');
  });

  it('merges consecutive swarm_batch polls into one Swarm disclosure in the transcript', async () => {
    state.board = { tasks: [], dispatches: [], messages: [], gates: [] };
    useAgentRunStore.setState({ runs: [] });
    const snapshots = [
      batchSnapshot('big', [...Array(4).fill('running'), ...Array(21).fill('queued')]),
      batchSnapshot('big', [...Array(2).fill('running'), ...Array(2).fill('queued'), ...Array(19).fill('done'), ...Array(2).fill('failed')]),
      batchSnapshot('big', [...Array(23).fill('done'), ...Array(2).fill('failed')], true),
    ];
    const messages: ThreadMessage[] = snapshots.map((snapshot, index) => ({
      key: `b${index}`,
      role: 'assistant',
      content: '',
      ts: index + 1,
      tools: [{
        id: `poll-${index}`,
        name: 'swarm_batch',
        status: 'ok',
        input: { op: ['submit', 'status', 'results'][index], key: 'big' },
        output: JSON.stringify(snapshot),
      }],
    }));
    const { container } = render(<WorkBurst messages={messages} baseDir="" />);

    expect(container.querySelectorAll('.haru-delegation-group')).toHaveLength(1);
    const trigger = screen.getByRole('button', { name: /Delegated Swarm 25 workers, 23 done · 2 failed/ });
    expect(screen.getByText('Swarm')).toBeInTheDocument();
    fireEvent.click(trigger);
    expect(container.querySelectorAll('.haru-delegation-worker')).toHaveLength(25);
    await waitFor(() => expect(screen.getByText('Delegated')).toBeInTheDocument());
  });

  it('adds a counts-only batch to the worker rows in one accurate summary', async () => {
    state.board = { tasks: [], dispatches: [], messages: [], gates: [] };
    useAgentRunStore.setState({ runs: [] });
    const countsOutput = [
      JSON.stringify({ status: 'running', counts: { total: 25, queued: 21, running: 4, done: 0, failed: 0, cancelled: 0 } }),
      'Code Mode calls (1)',
      '- [1] swarm_batch ok (4 ms)',
    ].join('\n');
    const tools: ThreadTool[] = [
      { ...delegateTool(0), output: JSON.stringify({ sub_agent_id: 'worker-0', status: 'completed' }) },
      { id: 'cm-counts', name: 'code_mode', status: 'ok', input: { code: '...' }, output: countsOutput },
    ];
    render(<DelegationGroup tools={tools} />);

    const trigger = screen.getByRole('button', {
      name: /Delegating Swarm 26 workers, 4 running · 21 queued · 1 done/,
    });
    expect(trigger).toBeInTheDocument();
    expect(screen.getByText('Swarm')).toBeInTheDocument();
  });

  it('shows accurate aggregate counts for a counts-only code_mode batch and links to Supervisor', async () => {
    state.board = { tasks: [], dispatches: [], messages: [], gates: [] };
    useAgentRunStore.setState({ runs: [] });
    useAgentWindowStore.setState({ workspacePanelActive: 'review', workspacePanelOpen: false });
    const output = [
      JSON.stringify({ status: 'running', counts: { total: 25, queued: 21, running: 4, done: 0, failed: 0, cancelled: 0 } }),
      'Code Mode calls (2)',
      '- [1] swarm_batch ok (12 ms)',
      '- [2] swarm_batch ok (7 ms)',
    ].join('\n');
    const tool: ThreadTool = { id: 'cm-counts', name: 'code_mode', status: 'ok', input: { code: '...' }, output };
    const { container } = render(<DelegationGroup tools={[tool]} />);

    expect(screen.getByText('4 running · 21 queued')).toBeInTheDocument();
    const trigger = screen.getByRole('button', { name: /Delegating Swarm 25 workers, 4 running · 21 queued/ });
    fireEvent.click(trigger);
    expect(container.querySelectorAll('.haru-delegation-worker')).toHaveLength(0);
    expect(
      screen.getByText('This result carried counts only, not per-worker rows. Open Supervisor for the live board.'),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Open Supervisor' }));
    expect(useAgentWindowStore.getState().workspacePanelActive).toBe('supervisor');
    expect(useAgentWindowStore.getState().workspacePanelOpen).toBe(true);
    await waitFor(() => expect(screen.getByText('Delegating')).toBeInTheDocument());
  });
});

describe('board reload coalescing', () => {
  it('coalesces 100 supervision notifications into one shared board reload across groups', async () => {
    state.board = { tasks: [], dispatches: [], messages: [], gates: [] };
    useAgentRunStore.setState({ runs: [] });
    const mockedInvoke = vi.mocked(invoke);
    mockedInvoke.mockClear();
    const boardCalls = () =>
      mockedInvoke.mock.calls.filter(([command]) => command === 'supervision_board').length;
    const view = render(
      <>
        <DelegationGroup tools={[delegateTool(0), delegateTool(1), delegateTool(2)]} />
        <DelegationGroup tools={[delegateTool(3), delegateTool(4)]} />
      </>,
    );
    await waitFor(() => expect(boardCalls()).toBe(1));
    for (let i = 0; i < 100; i += 1) globalEventBus.emit('supervision.dispatch', { task_id: `t${i}` });
    await new Promise((resolve) => setTimeout(resolve, 320));
    expect(boardCalls()).toBeLessThanOrEqual(2);
    view.unmount();
  });
});

describe('live activity line', () => {
  it('is subtle shimmer text without a robot, heading or vertical rule', () => {
    const { container, rerender } = render(<LiveActivityLine label="Working" shimmer />);
    const text = container.querySelector('.haw-live-activity-text');
    expect(text?.textContent).toBe('Working');
    expect(text?.classList.contains('is-shimmer')).toBe(true);
    expect(container.querySelector('.haru-agent-bot')).toBeNull();
    expect(container.querySelector('.haw-live-agent-heading')).toBeNull();
    expect(container.querySelector('.haw-live-agent-steps')).toBeNull();
    expect(screen.queryByText('Agent')).toBeNull();

    rerender(<LiveActivityLine label="Stalled" shimmer={false} />);
    expect(container.querySelector('.haw-live-activity-text')?.classList.contains('is-shimmer')).toBe(false);
  });
});

function workerFixture(overrides: Partial<DelegateWorker> = {}): DelegateWorker {
  return {
    key: 'worker-0',
    index: 0,
    toolName: 'delegate_task',
    toolState: 'ok',
    goal: 'Investigate auth',
    role: 'worker',
    changedFiles: [],
    findings: [],
    structured: false,
    ...overrides,
  };
}

describe('worker detail helpers', () => {
  it('marks only in-flight worker states as active', () => {
    const active = ['running', 'dispatched', 'paused', 'queued'] as const;
    for (const status of active) expect(isActiveStatus(status)).toBe(true);
    const settled = ['done', 'failed', 'cancelled'] as const;
    for (const status of settled) expect(isActiveStatus(status)).toBe(false);
  });

  it('prefers the live run clock and falls back to the dispatch window', () => {
    const worker = workerFixture();
    const live = workerTiming({
      worker,
      live: { id: 'worker-0', status: 'running', timeMs: 65_000, startedAt: 1_700_000_000_000 },
    });
    expect(live.duration).toBe('1m 5s');
    expect(live.started).not.toBeNull();
    expect(live.ended).toBeNull();

    const fromDispatch = workerTiming({
      worker,
      dispatch: {
        id: 'dispatch-0',
        task_id: 'task-0',
        sub_agent_id: 'worker-0',
        worktree: null,
        status: 'completed',
        started_at_ms: 1_000,
        ended_at_ms: 91_000,
        summary: null,
        error: null,
        changed_files: [],
      },
    });
    expect(fromDispatch.duration).toBe('1m 30s');
    expect(fromDispatch.started).not.toBeNull();
    expect(fromDispatch.ended).not.toBeNull();

    expect(workerTiming({ worker }).duration).toBeNull();
  });

  it('humanizes known supervision message kinds and falls back to words', () => {
    expect(messageKindLabel('worker_note')).toBe('Note');
    expect(messageKindLabel('worker_done')).toBe('Done');
    expect(messageKindLabel('gate_request')).toBe('Gate');
    expect(messageKindLabel('custom_kind')).toBe('Custom kind');
    expect(messageKindLabel('')).toBe('Message');
  });

  it('keeps only the newest messages for the progress glance', () => {
    const messages = Array.from({ length: 6 }, (_, index) => ({
      id: `m${index}`,
      task_id: 'task-0',
      dispatch_id: null,
      kind: 'status',
      body: `Message ${index}`,
      read: false,
      created_at_ms: index,
    }));
    expect(recentMessages(messages, 4).map((message) => message.id)).toEqual(['m2', 'm3', 'm4', 'm5']);
    expect(recentMessages(messages, 10)).toHaveLength(6);
    expect(recentMessages(messages, 0)).toEqual([]);
  });

  it('shows raw output only when structured results do not already explain it', () => {
    const empty = {
      summary: undefined,
      error: undefined,
      changedFiles: [],
      findings: [],
      messages: [],
    };
    expect(showsOutputText({ worker: { outputText: 'raw', structured: true }, ...empty })).toBe(true);
    expect(
      showsOutputText({ worker: { outputText: 'raw', structured: true }, ...empty, summary: 'Done' }),
    ).toBe(false);
    expect(
      showsOutputText({ worker: { outputText: 'raw', structured: true }, ...empty, changedFiles: ['a.ts'] }),
    ).toBe(false);
    expect(showsOutputText({ worker: { outputText: 'plain', structured: false }, ...empty })).toBe(true);
    expect(showsOutputText({ worker: { outputText: undefined, structured: false }, ...empty })).toBe(false);
  });

  it('reads Windows and POSIX file paths down to the basename', () => {
    expect(basename('src/auth.ts')).toBe('auth.ts');
    expect(basename('C:\\project\\src\\auth.ts')).toBe('auth.ts');
  });
});
