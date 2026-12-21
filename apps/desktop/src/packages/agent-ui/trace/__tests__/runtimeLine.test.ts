import { describe, expect, it } from 'vitest';
import { groupRuntimeEvents } from '../../events/group';
import { parseRuntimeEvent } from '../../events/parse';
import { compactSources, recoveryWaitUntil, runtimeRowText } from '../runtimeLine';

function group(kind: string, payload: Record<string, unknown> = {}) {
  const event = parseRuntimeEvent({ kind, tsMs: 1_000, payload });
  if (!event) throw new Error(`did not parse: ${kind}`);
  return groupRuntimeEvents([event])[0];
}

describe('runtime quiet line vocabulary', () => {
  it('truncates a source list to three names plus a remainder', () => {
    expect(compactSources([])).toBe('');
    expect(compactSources(['a', 'b'])).toBe('a, b');
    expect(compactSources(['a', 'b', 'c', 'd', 'e'])).toBe('a, b, c +2 more');
    expect(compactSources(['a', 'a', 'b'])).toBe('a, b');
  });

  it('reads the restart line from a resumed recovery', () => {
    expect(runtimeRowText(group('recovery.resumed', { run: 'r1' }))).toEqual({
      label: 'Recovery',
      summary: 'Continuing after restart',
    });
  });

  it('keeps the retry attempt and reads the wait deadline only when sent', () => {
    const retry = group('session.run.recovery', {
      session_id: 's1',
      kind: 'provider',
      attempt: 1,
      max_attempts: 3,
      wait_seconds: 4,
      timestamp: 10_000,
    });
    expect(runtimeRowText(retry)).toEqual({
      label: 'Recovery',
      summary: 'retrying model request · attempt 1/3',
    });
    expect(recoveryWaitUntil(retry.events[0])).toBe(14_000);
    expect(
      recoveryWaitUntil(group('session.run.recovery', { session_id: 's1', kind: 'provider' }).events[0]),
    ).toBeUndefined();
  });

  it('describes a model request without a provider name', () => {
    expect(runtimeRowText(group('session.provider.waiting', { attempt: 1, max_attempts: 4 }))).toEqual({
      label: 'Model',
      summary: 'request started · attempt 1/4',
    });
  });

  it('strips the duplicated label from ordinary lifecycle rows', () => {
    expect(runtimeRowText(group('ark.run.started', { status: 'running' }))).toEqual({
      label: 'Run',
      summary: 'running',
    });
    expect(runtimeRowText(group('quality.check.started', { scope: { type: 'changed_files' } })).label).toBe(
      'Quality gate',
    );
  });
});
