import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  RUNTIME_EVENT_CAP,
  RUNTIME_IDLE_TTL_MS,
  RUNTIME_SCOPE_CAP,
  mergeRuntimeBuckets,
  projectRuntimeBusEvent,
  readRuntimeBucket,
  runtimeScopeKey,
  useRuntimeEventStore,
} from '../runtimeEventStore';

const store = () => useRuntimeEventStore.getState();

function ingest(kind: string, payload: Record<string, unknown>, seq: number) {
  return store().ingest({
    kind,
    payload: { __haru_seq: seq, __haru_ts: 1_000 + seq, ...payload },
  });
}

/** What the timeline sees for one thread: its thread ring + project ring. */
function eventsFor(project: string, thread: string) {
  const state = store();
  return mergeRuntimeBuckets(
    state.buckets[runtimeScopeKey(project, thread)],
    state.buckets[runtimeScopeKey(project, '*')],
  );
}

beforeEach(() => {
  store().clearAll();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe('runtime event store', () => {
  it('attributes project-wide events and session-scoped events to a thread', () => {
    store().registerScope('C:/p', 't1', ['s1']);
    ingest('quality.check.completed', { project_dir: 'C:/p', passed: true, findings: 0 }, 1);
    ingest('session.run.recovery', { session_id: 's1', kind: 'provider' }, 2);

    expect(eventsFor('C:/p', 't1').map((event) => event.kind)).toEqual([
      'quality.gate.completed',
      'recovery.detected',
    ]);
    // Another thread in the same project sees only the project-wide event.
    expect(eventsFor('C:/p', 't2').map((event) => event.kind)).toEqual(['quality.gate.completed']);
  });

  it('deduplicates by event id and by bus sequence', () => {
    store().registerScope('C:/p', 't1', ['s1']);
    expect(ingest('ark.run.started', { status: 'running' }, 10)).not.toBeNull();
    expect(ingest('ark.run.started', { status: 'running' }, 10)).toBeNull();

    store().ingest({ kind: 'mailbox.enqueued', payload: { event_id: 'evt-1', mailbox: 'm', depth: 1 } });
    expect(store().ingest({ kind: 'mailbox.enqueued', payload: { event_id: 'evt-1', mailbox: 'm', depth: 1 } })).toBeNull();
    expect(eventsFor('C:/p', 't1')).toHaveLength(2);
  });

  it('deduplicates an event that was first attributed to the project ring and later to a thread', () => {
    ingest('quality.check.completed', { project_dir: 'C:/p', passed: true, findings: 0 }, 5);
    store().registerScope('C:/p', 't1', ['s1']);
    expect(ingest('quality.check.completed', { project_dir: 'C:/p', passed: true, findings: 0 }, 5)).toBeNull();
    expect(eventsFor('C:/p', 't1')).toHaveLength(1);
  });

  it('caps retained events per thread and evicts the oldest', () => {
    store().registerScope('C:/p', 't1', []);
    for (let seq = 1; seq <= RUNTIME_EVENT_CAP + 100; seq += 1) {
      ingest('ark.run.started', { status: 'running' }, seq);
    }
    const bucket = store().buckets[runtimeScopeKey('C:/p', 't1')];
    expect(bucket.ring.size).toBe(RUNTIME_EVENT_CAP);
    expect(bucket.ring.items).toHaveLength(RUNTIME_EVENT_CAP);
    expect(bucket.dropped).toBe(100);
    const events = readRuntimeBucket(bucket);
    expect(events[0].seq).toBe(101);
    expect(events[events.length - 1].seq).toBe(RUNTIME_EVENT_CAP + 100);
  });

  it('never leaks one project into another project or thread', () => {
    ingest('quality.check.completed', { project_dir: 'C:/a', passed: true, findings: 0 }, 1);
    ingest('quality.check.completed', { project_dir: 'C:/b', passed: false, findings: 2 }, 2);

    const a = eventsFor('C:/a', 'thread-a');
    const b = eventsFor('C:/b', 'thread-b');
    expect(a).toHaveLength(1);
    expect(a[0].scope.project).toBe('C:/a');
    expect(b).toHaveLength(1);
    expect(b[0].scope.project).toBe('C:/b');
    expect(eventsFor('C:/c', 'thread-c')).toHaveLength(0);
  });

  it('switches the visible slice when the active thread changes', () => {
    store().registerScope('C:/p', 't1', ['s1']);
    ingest('session.run.recovery', { session_id: 's1', kind: 'provider' }, 1);
    store().registerScope('C:/p', 't2', ['s2']);
    ingest('session.run.recovery', { session_id: 's2', kind: 'context' }, 2);

    expect(eventsFor('C:/p', 't1').map((event) => event.scope.session)).toEqual(['s1']);
    expect(eventsFor('C:/p', 't2').map((event) => event.scope.session)).toEqual(['s2']);
  });

  it('drops one thread on clearThread', () => {
    store().registerScope('C:/p', 't1', []);
    ingest('ark.run.started', { status: 'running' }, 1);
    store().clearThread('C:/p', 't1');
    expect(eventsFor('C:/p', 't1')).toHaveLength(0);
  });

  it('never stores conversation text', () => {
    expect(store().ingest({ kind: 'session.text.delta', payload: { text: 'hello' } })).toBeNull();
    expect(store().ingest({ kind: 'agent-stream:text_delta', payload: { content: 'hello' } })).toBeNull();
    expect(store().buckets).toEqual({});
  });

  it('bounds the number of retained scopes', () => {
    for (let index = 0; index < RUNTIME_SCOPE_CAP + 8; index += 1) {
      store().registerScope('C:/p', `t${index}`, []);
      ingest('ark.run.started', { status: 'running' }, index + 1);
    }
    expect(Object.keys(store().buckets).length).toBeLessThanOrEqual(RUNTIME_SCOPE_CAP);
  });

  it('projects only runtime bus names from the bridge', () => {
    expect(projectRuntimeBusEvent('session.text.delta', { text: 'hi' })).toBeNull();
    expect(projectRuntimeBusEvent('quality.check.completed', { project_dir: 'C:/p', passed: true, findings: 0 })).not.toBeNull();
    expect(Object.keys(store().buckets)).toHaveLength(1);
  });

  it('stays bounded and completes a long append stream', () => {
    store().registerScope('C:/p', 't1', []);
    for (let seq = 1; seq <= 10_000; seq += 1) {
      store().ingest({ kind: 'gateway.request.retried', payload: { __haru_seq: seq, attempt: seq % 5 } });
    }
    const bucket = store().buckets[runtimeScopeKey('C:/p', 't1')];
    expect(bucket.ring.size).toBe(RUNTIME_EVENT_CAP);
    expect(bucket.ring.items.filter(Boolean)).toHaveLength(RUNTIME_EVENT_CAP);
  });

  it('releases a scope that has been idle past the TTL', () => {
    const now = vi.spyOn(Date, 'now');
    now.mockReturnValue(1_000_000);
    store().registerScope('C:/p', 't1', []);
    ingest('ark.run.started', { status: 'running' }, 1);
    expect(store().buckets[runtimeScopeKey('C:/p', 't1')]).toBeTruthy();

    now.mockReturnValue(1_000_000 + RUNTIME_IDLE_TTL_MS + 1);
    store().registerScope('C:/p', 't2', []);
    ingest('ark.run.started', { status: 'running' }, 2);

    expect(store().buckets[runtimeScopeKey('C:/p', 't1')]).toBeUndefined();
    expect(store().buckets[runtimeScopeKey('C:/p', 't2')]).toBeTruthy();
  });

  it('never releases the active scope even when it is older than the TTL', () => {
    const now = vi.spyOn(Date, 'now');
    now.mockReturnValue(1_000_000);
    store().registerScope('C:/p', 't1', []);
    ingest('ark.run.started', { status: 'running' }, 1);

    now.mockReturnValue(1_000_000 + RUNTIME_IDLE_TTL_MS + 1);
    ingest('ark.run.started', { status: 'running' }, 2);
    expect(store().buckets[runtimeScopeKey('C:/p', 't1')]).toBeTruthy();
  });
});
