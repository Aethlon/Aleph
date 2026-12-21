import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ConversationItem } from '../../conversations/useConversations';
import type { DurableRun, ExecutionLedger, TurnItem } from '../../../lib/api/runs';

const listeners = vi.hoisted(() => new Map<string, (payload: unknown) => void>());

vi.mock('../../../lib/transport', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/transport')>();
  return {
    ...actual,
    listen: vi.fn(async (name: string, cb: (payload: unknown) => void) => {
      listeners.set(name, cb);
      return () => listeners.delete(name);
    }),
  };
});

vi.mock('../../../lib/api/runs', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/runs')>();
  return {
    ...actual,
    harnessThreadRuns: vi.fn(),
    harnessRunItems: vi.fn(),
    harnessRunsBackfill: vi.fn(),
  };
});

import RunsPanel from '../RunsPanel';
import { harnessRunItems, harnessRunsBackfill, harnessThreadRuns } from '../../../lib/api/runs';

const threadRuns = vi.mocked(harnessThreadRuns);
const runItems = vi.mocked(harnessRunItems);
const backfill = vi.mocked(harnessRunsBackfill);

function conversation(over: Partial<ConversationItem> = {}): ConversationItem {
  return {
    sessionId: 's1',
    threadId: 't1',
    sessionIds: ['s1'],
    dir: 'C:/work',
    title: 'Thread',
    status: 'completed',
    startedAtMs: 0,
    running: false,
    ...over,
  };
}

function run(over: Partial<DurableRun> = {}): DurableRun {
  return {
    id: 's1',
    thread_id: 't1',
    project_dir: 'C:/work',
    worktree: null,
    worktree_branch: null,
    status: 'completed',
    mode: null,
    intent: 'first run',
    summary: null,
    error: null,
    started_at_ms: 1_000,
    ended_at_ms: 2_000,
    turns_used: 1,
    tokens_used: 10,
    item_count: 0,
    updated_at_ms: 2_000,
    ...over,
  };
}

function item(over: Partial<TurnItem> = {}): TurnItem {
  return {
    id: 'i1',
    run_id: 's1',
    thread_id: 't1',
    project_dir: 'C:/work',
    seq: 1,
    item_type: 'message',
    role: 'assistant',
    text: 'hello',
    tool_name: null,
    status: null,
    payload_json: '{}',
    created_at_ms: 1,
    ...over,
  };
}

function ledger(over: Partial<ExecutionLedger> = {}): ExecutionLedger {
  return {
    requirement_revision: 1,
    strategy_revision: 2,
    environment_revision: 3,
    evidence_revision: 4,
    tasks: [
      { id: 't1', title: 'wire the panel', status: 'open', evidence_count: 2, failure_count: 0 },
      { id: 't2', title: 'verify the event', status: 'accepted', evidence_count: 1, failure_count: 1 },
    ],
    ...over,
  };
}

beforeEach(() => {
  listeners.clear();
  threadRuns.mockReset();
  runItems.mockReset();
  backfill.mockReset();
  threadRuns.mockResolvedValue([]);
  runItems.mockResolvedValue([]);
  backfill.mockResolvedValue({ projects: 0, runs: 0, items: 0 });
});

describe('RunsPanel execution ledger', () => {
  it('shows the compact ledger only for a selected run that has one', async () => {
    threadRuns.mockResolvedValue([
      run({ id: 's1', intent: 'plain run' }),
      run({ id: 's2', intent: 'ledger run', execution_ledger: ledger() }),
    ]);
    render(<RunsPanel conversation={conversation()} />);

    await screen.findByRole('button', { name: /plain run/ });
    expect(screen.queryByText(/Execution ledger/)).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /ledger run/ }));
    const summary = await screen.findByText(/Execution ledger · 2 tasks · 1 failure/);
    expect(summary.closest('details')).not.toBeNull();
    expect(screen.getByText('wire the panel')).toBeInTheDocument();
    expect(screen.getByText('2 evidence')).toBeInTheDocument();
    expect(screen.getByText('requirements r1')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /plain run/ }));
    expect(screen.queryByText(/Execution ledger/)).not.toBeInTheDocument();
  });

  it('patches the named run from a session.execution_ledger event without refetching', async () => {
    threadRuns.mockResolvedValue([
      run({ id: 's1', intent: 'first' }),
      run({ id: 's2', intent: 'second' }),
    ]);
    render(<RunsPanel conversation={conversation()} />);

    await screen.findByRole('button', { name: /second/ });
    await waitFor(() => expect(listeners.has('session.execution_ledger')).toBe(true));
    expect(threadRuns).toHaveBeenCalledTimes(1);

    act(() => {
      listeners.get('session.execution_ledger')!({
        session_id: 's2',
        timestamp: 10,
        execution_ledger: ledger(),
      });
    });

    fireEvent.click(screen.getByRole('button', { name: /second/ }));
    expect(await screen.findByText(/Execution ledger · 2 tasks/)).toBeInTheDocument();
    expect(threadRuns).toHaveBeenCalledTimes(1);
    expect(backfill).not.toHaveBeenCalled();

    act(() => {
      listeners.get('session.execution_ledger')!({
        session_id: 'another-run',
        timestamp: 11,
        execution_ledger: ledger({
          tasks: [{ id: 't9', title: 'not mine', status: 'open', evidence_count: 0, failure_count: 0 }],
        }),
      });
    });
    expect(screen.queryByText('not mine')).not.toBeInTheDocument();
    expect(screen.getByText('wire the panel')).toBeInTheDocument();
  });

  it('drops a late run list from the previous thread', async () => {
    const pendingRuns = new Map<string, (runs: DurableRun[]) => void>();
    threadRuns.mockImplementation(
      (threadId) =>
        new Promise((resolve) => {
          pendingRuns.set(threadId, resolve);
        }),
    );

    const view = render(<RunsPanel conversation={conversation({ threadId: 't1' })} />);
    await waitFor(() => expect(pendingRuns.has('t1')).toBe(true));

    view.rerender(<RunsPanel conversation={conversation({ threadId: 't2' })} />);
    await waitFor(() => expect(pendingRuns.has('t2')).toBe(true));

    await act(async () => {
      pendingRuns.get('t2')!([run({ id: 's2', intent: 'thread two run' })]);
    });
    await screen.findAllByText('thread two run');

    await act(async () => {
      pendingRuns.get('t1')!([run({ id: 's1', intent: 'thread one run' })]);
    });
    await new Promise((resolve) => window.setTimeout(resolve, 20));

    expect(screen.queryAllByText('thread one run')).toHaveLength(0);
    expect(screen.getAllByText('thread two run').length).toBeGreaterThan(0);
  });

  it('drops late turn items from the previous thread', async () => {
    const pendingItems = new Map<string, (items: TurnItem[]) => void>();
    threadRuns.mockResolvedValue([run({ id: 's1', intent: 'one' })]);
    runItems.mockImplementation(
      (runId) =>
        new Promise((resolve) => {
          pendingItems.set(runId, resolve);
        }),
    );

    const view = render(<RunsPanel conversation={conversation({ threadId: 't1' })} />);
    await waitFor(() => expect(pendingItems.has('s1')).toBe(true));

    threadRuns.mockResolvedValue([run({ id: 's2', intent: 'two' })]);
    view.rerender(<RunsPanel conversation={conversation({ threadId: 't2' })} />);
    await waitFor(() => expect(pendingItems.has('s2')).toBe(true));

    await act(async () => {
      pendingItems.get('s2')!([item({ id: 'i2', run_id: 's2', text: 'thread two item' })]);
    });
    await screen.findByText('thread two item');

    await act(async () => {
      pendingItems.get('s1')!([item({ id: 'i1', run_id: 's1', text: 'thread one item' })]);
    });
    await new Promise((resolve) => window.setTimeout(resolve, 20));

    expect(screen.queryByText('thread one item')).not.toBeInTheDocument();
    expect(screen.getByText('thread two item')).toBeInTheDocument();
  });
});
