import { beforeEach, describe, expect, it } from 'vitest';
import {
  acquireThreadSend,
  isThreadSendInFlight,
  resetThreadSendGuardsForTests,
  threadSendKey,
} from '../sendGuard';

describe('thread send guard', () => {
  beforeEach(() => resetThreadSendGuardsForTests());

  it('lets exactly one send per project + thread through', () => {
    const first = acquireThreadSend('C:/work/a', 't1', 'do it');
    expect(first).not.toBeNull();
    expect(acquireThreadSend('C:/work/a', 't1', 'do it')).toBeNull();
    expect(acquireThreadSend('C:/work/a', 't1', 'different prompt')).toBeNull();
    expect(isThreadSendInFlight('C:/work/a', 't1')).toBe(true);

    first?.();
    expect(acquireThreadSend('C:/work/a', 't1', 'retry')).not.toBeNull();
  });

  it('does not serialize different projects or threads', () => {
    const a = acquireThreadSend('C:/work/a', 't1');
    expect(acquireThreadSend('C:/work/b', 't1')).not.toBeNull();
    expect(acquireThreadSend('C:/work/a', 't2')).not.toBeNull();
    a?.();
  });

  it('normalizes path case and separators so one thread has one key', () => {
    const release = acquireThreadSend('C:\\WORK\\A\\', 't1');
    expect(acquireThreadSend('c:/work/a', 't1')).toBeNull();
    expect(threadSendKey('C:\\WORK\\A\\', 't1')).toBe(threadSendKey('c:/work/a', 't1'));
    release?.();
  });

  it('ignores a double release', () => {
    const release = acquireThreadSend('C:/work/a', 't1');
    release?.();
    release?.();
    expect(isThreadSendInFlight('C:/work/a', 't1')).toBe(false);
    expect(acquireThreadSend('C:/work/a', 't1')).not.toBeNull();
  });
});
