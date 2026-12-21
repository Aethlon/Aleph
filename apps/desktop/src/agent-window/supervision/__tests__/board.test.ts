import { describe, expect, it } from 'vitest';
import {
  deliveryProblems,
  deliveryRows,
  deliveryTone,
  latestDispatchByTask,
  messagesByTask,
  statusTone,
} from '../board';
import type {
  SupervisionDispatch,
  SupervisionInboxEntry,
  SupervisionMessage,
} from '../../../lib/api/supervision';

function dispatch(over: Partial<SupervisionDispatch> & Pick<SupervisionDispatch, 'id' | 'task_id'>): SupervisionDispatch {
  return {
    sub_agent_id: `sub-${over.id}`,
    worktree: null,
    status: 'running',
    started_at_ms: 1,
    ended_at_ms: null,
    summary: null,
    error: null,
    changed_files: [],
    ...over,
  };
}

function message(over: Partial<SupervisionMessage> & Pick<SupervisionMessage, 'id' | 'task_id'>): SupervisionMessage {
  return {
    dispatch_id: null,
    kind: 'status',
    body: '',
    read: false,
    created_at_ms: 1,
    ...over,
  };
}

function inboxEntry(
  over: Partial<SupervisionInboxEntry> & Pick<SupervisionInboxEntry, 'id'>,
): SupervisionInboxEntry {
  return {
    dispatch_id: `dispatch-${over.id}`,
    task_id: 't1',
    project_dir: '/proj',
    parent_thread_id: 'thread-1',
    parent_run_id: null,
    status: 'delivered',
    outcome: 'completed',
    summary: 'done',
    error: null,
    changed_files: [],
    body: 'worker_done task=t1',
    claimed_by: null,
    claimed_at_ms: null,
    attempts: 0,
    delivered_at_ms: 1,
    delivered_to: 'sess-1',
    last_error: null,
    created_at_ms: 1,
    updated_at_ms: 1,
    ...over,
  };
}

describe('supervision board projections', () => {
  it('keeps the newest dispatch per task', () => {
    const map = latestDispatchByTask([
      dispatch({ id: 'd2', task_id: 't1', status: 'completed' }),
      dispatch({ id: 'd1', task_id: 't1', status: 'failed' }),
      dispatch({ id: 'd3', task_id: 't2', status: 'running' }),
    ]);
    expect(map.get('t1')?.id).toBe('d2');
    expect(map.get('t2')?.id).toBe('d3');
  });

  it('groups worker_done messages by task in order', () => {
    const map = messagesByTask([
      message({ id: 'm2', task_id: 't1', kind: 'worker_done', body: 'worker_done task=t1 dispatch=d1' }),
      message({ id: 'm1', task_id: 't1', kind: 'dispatched' }),
    ]);
    expect(map.get('t1')?.map((m) => m.id)).toEqual(['m2', 'm1']);
    expect(map.get('t1')?.[0].body).toContain('dispatch=d1');
  });

  it('gives each status a stable tone', () => {
    expect(statusTone('running')).toBe('var(--accent)');
    expect(statusTone('done')).toBe('var(--success)');
    expect(statusTone('failed')).toBe('var(--error)');
    expect(statusTone('blocked')).toBe('var(--warning)');
    expect(statusTone('paused')).toBe('var(--warning)');
  });

  it('surfaces only failed or cancelled deliveries as problems', () => {
    const entries = [
      inboxEntry({ id: 'i1', status: 'delivered' }),
      inboxEntry({ id: 'i2', status: 'failed', last_error: 'start failed' }),
      inboxEntry({ id: 'i3', status: 'pending' }),
      inboxEntry({ id: 'i4', status: 'cancelled', last_error: 'parent thread deleted' }),
    ];
    expect(deliveryProblems(entries).map((entry) => entry.id)).toEqual(['i2', 'i4']);
  });

  it('maps delivery status onto the existing message tones', () => {
    expect(deliveryTone('failed')).toBe('gate_denied');
    expect(deliveryTone('delivered')).toBe('worker_done');
    expect(deliveryTone('notified')).toBe('worker_done');
    expect(deliveryTone('pending')).toBe('pending');
  });

  it('puts delivery problems first and bounds the list', () => {
    const entries = [
      inboxEntry({ id: 'i1', status: 'delivered' }),
      inboxEntry({ id: 'i2', status: 'failed' }),
      inboxEntry({ id: 'i3', status: 'pending' }),
      inboxEntry({ id: 'i4', status: 'cancelled' }),
    ];
    expect(deliveryRows(entries, 3).map((entry) => entry.id)).toEqual(['i2', 'i4', 'i1']);
  });
});
