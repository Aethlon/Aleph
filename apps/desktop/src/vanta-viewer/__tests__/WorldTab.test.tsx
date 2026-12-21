import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, within } from '@testing-library/react';
import WorldTab from '../WorldTab';
import * as vanta from '../../lib/api/vanta';

/**
 * The World tab is the only place in the inspector where work in flight is
 * visible, so the properties that matter are the ones that make it a status
 * board rather than a log:
 *
 * - running first, then pending, then finished newest first;
 * - every state rendered with its own badge, including failed and cancelled;
 * - counts that mean what they say (open is pending, not "everything unfinished");
 * - empty and unavailable worlds stated plainly instead of shown as zero.
 */

const TASKS: vanta.VantaTaskView[] = [
  // Deliberately shuffled: the component owns the order.
  { id: 4, summary: 'settle docs', assignee: 'scribe', state: 'done' },
  { id: 1, summary: 'index parser', assignee: null, state: 'pending' },
  { id: 3, summary: 'audit graph', assignee: 'scout', state: 'running' },
  { id: 7, summary: 'abandoned spike', assignee: 'forge', state: 'cancelled' },
  { id: 5, summary: 'land refactor', assignee: 'forge', state: 'done' },
  { id: 2, summary: 'write tests', assignee: 'scout', state: 'pending' },
  { id: 6, summary: 'flaky migration', assignee: 'forge', state: 'failed' },
];

const WORLD: vanta.VantaWorldView = {
  root: 'C:/proj',
  revision: 7,
  summary: '3 agents, 7 tasks',
  agents: [],
  tasks: TASKS,
  claims: [],
  conflicts: [],
  rules: [],
  index: { files: 12, symbols: 30, edges: 4, approx_bytes: 2048, revision: 7 },
  event_histogram: {},
  recent_events: [],
};

beforeEach(() => {
  vi.restoreAllMocks();
  vi.spyOn(vanta, 'vantaWorldState').mockResolvedValue(WORLD);
});

describe('world tab', () => {
  it('lists running first, then pending, then finished newest first', async () => {
    render(<WorldTab dir="C:/proj" />);

    const rows = await screen.findAllByTestId('world-task');
    expect(rows.map((row) => row.getAttribute('data-task-id'))).toEqual([
      '3', // running
      '1', // pending, oldest first
      '2', // pending
      '7', // cancelled, newest finished first
      '6', // failed
      '5', // done
      '4', // done, oldest last
    ]);
    expect(vanta.vantaWorldState).toHaveBeenCalledWith('C:/proj');
  });

  it('renders each state, its id, summary and assignee on the row', async () => {
    render(<WorldTab dir="C:/proj" />);
    const rows = await screen.findAllByTestId('world-task');

    const running = within(rows[0]);
    expect(running.getByTestId('world-task-state')).toHaveTextContent('running');
    expect(running.getByText('#3')).toBeInTheDocument();
    expect(running.getByText('audit graph')).toBeInTheDocument();
    expect(running.getByTestId('world-task-assignee')).toHaveTextContent('scout');

    const pending = within(rows[1]);
    expect(pending.getByTestId('world-task-state')).toHaveTextContent('pending');
    expect(pending.getByTestId('world-task-assignee')).toHaveTextContent('unassigned');

    expect(within(rows[2]).getByTestId('world-task-state')).toHaveTextContent('pending');
    expect(within(rows[3]).getByTestId('world-task-state')).toHaveTextContent('cancelled');
    expect(within(rows[4]).getByTestId('world-task-state')).toHaveTextContent('failed');

    const done = within(rows[5]);
    expect(done.getByTestId('world-task-state')).toHaveTextContent('done');
    expect(done.getByText('#5')).toBeInTheDocument();
    expect(done.getByText('land refactor')).toBeInTheDocument();
  });

  it('counts running and open tasks, and says what open means', async () => {
    render(<WorldTab dir="C:/proj" />);
    await screen.findAllByTestId('world-task');

    // `open` is pending, matching Vanta's `TaskState::is_open`; running is
    // counted separately because it is already claimed by an agent.
    expect(screen.getByTestId('world-running-count')).toHaveTextContent('1 running');
    expect(screen.getByTestId('world-open-count')).toHaveTextContent('2 open');
    expect(screen.getByTestId('world-total-count')).toHaveTextContent('7 tasks');
  });

  it('shows an empty state and zero counts when the world has no tasks', async () => {
    vi.mocked(vanta.vantaWorldState).mockResolvedValue({ ...WORLD, tasks: [] });
    render(<WorldTab dir="C:/proj" />);

    expect(await screen.findByText('No world tasks yet')).toBeInTheDocument();
    expect(screen.queryAllByTestId('world-task')).toHaveLength(0);
    expect(screen.getByTestId('world-running-count')).toHaveTextContent('0 running');
    expect(screen.getByTestId('world-open-count')).toHaveTextContent('0 open');
    expect(screen.getByTestId('world-total-count')).toHaveTextContent('0 tasks');
  });

  it('treats a missing tasks array as empty rather than crashing', async () => {
    vi.mocked(vanta.vantaWorldState).mockResolvedValue({ ...WORLD, tasks: undefined });
    render(<WorldTab dir="C:/proj" />);
    expect(await screen.findByText('No world tasks yet')).toBeInTheDocument();
  });

  it('says the world is not open instead of rendering an empty board', async () => {
    vi.mocked(vanta.vantaWorldState).mockResolvedValue(null);
    render(<WorldTab dir="C:/proj" />);
    expect(await screen.findByText('Vanta is not open for this project')).toBeInTheDocument();
    expect(screen.queryByTestId('world-total-count')).not.toBeInTheDocument();
  });

  it('surfaces a failed read instead of an empty board', async () => {
    vi.mocked(vanta.vantaWorldState).mockRejectedValue(new Error('world read failed'));
    render(<WorldTab dir="C:/proj" />);
    expect(await screen.findByText('world read failed')).toBeInTheDocument();
  });
});
