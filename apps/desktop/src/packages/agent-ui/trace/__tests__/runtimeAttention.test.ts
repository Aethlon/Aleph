import { describe, expect, it } from 'vitest';
import { groupRuntimeEvents } from '../../events/group';
import { parseRuntimeEvent } from '../../events/parse';
import type { RuntimeEventView } from '../../events/types';
import {
  buildRuntimeRows,
  classifyRuntimeEvent,
  classifyRuntimeGroup,
  isRuntimeError,
  runtimeErrorReason,
} from '../runtimeAttention';

function event(kind: string, payload: Record<string, unknown> = {}): RuntimeEventView {
  const parsed = parseRuntimeEvent({ kind, tsMs: 1_000, payload });
  if (!parsed) throw new Error(`did not parse: ${kind}`);
  return parsed;
}

function classify(kind: string, payload: Record<string, unknown> = {}) {
  return classifyRuntimeEvent(event(kind, payload));
}

function rows(...events: RuntimeEventView[]) {
  return buildRuntimeRows(groupRuntimeEvents(events));
}

describe('runtime attention classifier', () => {
  it('folds memory writes and recall behind details', () => {
    expect(classify('memory.stored', { scope: 'project', kind: 'episodic' })).toMatchObject({
      attention: 'internal',
      label: 'Memory updated',
    });
    expect(classify('vanta.memory.updated')).toMatchObject({
      attention: 'internal',
      label: 'Memory updated',
    });
    expect(classify('memory.retracted').attention).toBe('internal');
    expect(classify('memory.recalled').attention).toBe('internal');
  });

  it('hides context, model-request, retry, recovery and routing internals', () => {
    const internal = [
      'context.snapshot',
      'context.compiled',
      'context.compacted',
      'context.truncated',
      'gateway.request.started',
      'gateway.request.completed',
      'gateway.request.retried',
      'recovery.detected',
      'ark.run.recovering',
      'ark.turn.started',
      'ark.turn.completed',
      'core.session.opened',
      'core.runtime.started',
      'agent.spawned',
      'agent.ready',
      'mailbox.enqueued',
      'checkpoint.created',
      'skill.activated',
      'codemode.script.completed',
      'tool.call.started',
      'tool.call.completed',
      'quality.gate.started',
      'vanta.context.retrieved',
    ];
    for (const kind of internal) {
      expect(classify(kind).attention, kind).toBe('internal');
    }
  });

  it('folds the run summary behind details', () => {
    expect(classify('ark.run.started', { status: 'running' })).toMatchObject({
      attention: 'internal',
      label: 'Run started',
    });
    expect(classify('ark.run.completed', { status: 'completed' })).toMatchObject({
      attention: 'internal',
      label: 'Run finished',
    });
    expect(classify('ark.run.aborted', { status: 'aborted' })).toMatchObject({
      attention: 'internal',
      label: 'Run stopped',
    });
  });

  it('always surfaces errors with a readable one-line reason', () => {
    const failed = classify('ark.run.failed', {
      status: 'failed',
      reason: 'the provider rejected the request',
    });
    expect(failed).toMatchObject({ attention: 'primary', error: true, label: 'Run failed' });
    expect(failed.detail).toBe('the provider rejected the request');

    expect(classify('gateway.request.failed', { status: 'failed', error: 'timeout' })).toMatchObject({
      attention: 'primary',
      error: true,
      label: 'Model request failed',
    });
    expect(classify('recovery.failed').error).toBe(true);
    expect(classify('quality.gate.completed', { passed: false, findings: 2 }).error).toBe(true);
    expect(classify('tool.call.failed', { name: 'bash' }).error).toBe(true);
    expect(classify('codemode.script.failed').error).toBe(true);
  });

  it('reads the reason from nested error payloads', () => {
    const nested = event('ark.run.failed', { status: 'failed', error: { message: 'disk full' } });
    expect(runtimeErrorReason(nested)).toBe('disk full');
  });

  it('folds warnings that are not errors behind details', () => {
    expect(classify('tool.permission.decided', { decision: 'deny', tool: 'bash' })).toMatchObject({
      attention: 'internal',
      warning: true,
      label: 'Permission denied',
    });
    expect(classify('tool.permission.decided', { decision: 'allow', tool: 'bash' }).attention).toBe(
      'internal',
    );
    // A strict finding carries error severity, so it stays primary.
    expect(
      classify('quality.finding.reported', { severity: 'strict', rule: 'no-any', message: 'x' }),
    ).toMatchObject({ attention: 'primary', error: true });
    expect(
      classify('quality.finding.reported', { severity: 'advisory', rule: 'no-any', message: 'x' }),
    ).toMatchObject({ attention: 'internal', warning: true });
    expect(classify('mailbox.dead_lettered', { mailbox: 'm1' })).toMatchObject({
      attention: 'internal',
      warning: true,
      label: 'Message lost',
    });
  });

  it('folds recoveries behind details', () => {
    expect(classify('recovery.resumed')).toMatchObject({ attention: 'internal', label: 'Recovered' });
    expect(classify('recovery.operation.reconciled', { outcome: 'done' }).attention).toBe('internal');
    expect(classify('recovery.detected', { kind: 'loop' }).attention).toBe('internal');
  });

  it('defaults unknown kinds to internal, but never hides an unrecognised error', () => {
    expect(classify('ark.future.thing', { anything: true }).attention).toBe('internal');
    const base = event('ark.future.thing');
    const failed = { ...base, status: 'failed' };
    expect(isRuntimeError(failed)).toBe(true);
    expect(classifyRuntimeEvent(failed)).toMatchObject({ attention: 'primary', error: true });
    const severe = { ...base, severity: 'error' as const };
    expect(classifyRuntimeEvent(severe)).toMatchObject({ attention: 'primary', error: true });
  });

  it('promotes a group whose worst event failed even when its last one succeeded', () => {
    const failed = event('agent.retired', { status: 'failed' });
    const retired = event('agent.retired', {});
    const [group] = groupRuntimeEvents([failed, retired]);
    expect(group.severity).toBe('error');
    expect(classifyRuntimeGroup(group)).toMatchObject({
      attention: 'primary',
      error: true,
      label: 'Agent failed',
    });
  });
});

describe('runtime attention rows', () => {
  it('folds consecutive memory writes into the details row', () => {
    const built = rows(
      event('memory.stored', { scope: 'project', kind: 'episodic' }),
      event('memory.stored', { scope: 'project', kind: 'reflection' }),
      event('vanta.memory.updated'),
    );
    expect(built).toHaveLength(1);
    expect(built[0]).toMatchObject({ kind: 'details', count: 3 });
    if (built[0].kind === 'details') {
      expect(built[0].groups).toHaveLength(2);
    }
  });

  it('collapses every internal group behind one details row at the end', () => {
    const built = rows(
      event('ark.run.started', { status: 'running' }),
      event('context.snapshot', { session_id: 's1' }),
      event('gateway.request.started', { attempt: 1, max_attempts: 4 }),
      event('memory.stored', { scope: 'project' }),
    );
    expect(built).toHaveLength(1);
    expect(built[0]).toMatchObject({ kind: 'details', count: 4 });
    if (built[0].kind === 'details') {
      expect(built[0].groups.map((group) => group.kind)).toEqual([
        'ark.run.started',
        'context.snapshot',
        'gateway.request.started',
        'memory.stored',
      ]);
    }
  });

  it('never folds an error into the details row', () => {
    const built = rows(
      event('context.snapshot', { session_id: 's1' }),
      event('ark.run.failed', { status: 'failed', reason: 'boom' }),
      event('gateway.request.started'),
    );
    expect(built.map((row) => row.kind)).toEqual(['primary', 'details']);
    expect(built[0]).toMatchObject({ kind: 'primary', error: true, label: 'Run failed' });
    expect(built[1]).toMatchObject({ kind: 'details', count: 2 });
  });

  it('renders an all-internal stream as one details row', () => {
    const built = rows(event('ark.future.thing'), event('context.snapshot'));
    expect(built).toHaveLength(1);
    expect(built[0]).toMatchObject({ kind: 'details', count: 2 });
  });

  it('keeps errors as the only primary rows', () => {
    const built = rows(
      event('memory.stored'),
      event('ark.run.completed', { status: 'completed' }),
      event('ark.run.failed', { status: 'failed', reason: 'boom' }),
    );
    expect(built.map((row) => row.kind)).toEqual(['primary', 'details']);
    expect(built[0]).toMatchObject({ kind: 'primary', error: true });
  });
});
