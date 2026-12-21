// The PTY lease is what makes terminal creation idempotent at the *process*
// level: a `tabId` may hold at most one backend PTY, no matter how many times
// its effect is set up (React 19 StrictMode runs every setup twice).
import { describe, it, expect, beforeEach, vi } from 'vitest';
import {
  _acquirePtyLease,
  _releasePtyLease,
  _resetPtyLeases,
  attachThenCreate,
  terminalErrorMessage,
} from '../TerminalInstance';

const { terminalKillMock } = vi.hoisted(() => ({ terminalKillMock: vi.fn() }));

vi.mock('../../../lib/api/sessions', () => ({
  terminalCreate: vi.fn(),
  terminalWrite: vi.fn(),
  terminalResize: vi.fn(),
  terminalKill: terminalKillMock,
  terminalGetLines: vi.fn(() => Promise.resolve([])),
}));

vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('xterm', () => ({ Terminal: class {} }));
vi.mock('xterm-addon-fit', () => ({ FitAddon: class {} }));
vi.mock('xterm-addon-search', () => ({ SearchAddon: class {} }));
vi.mock('xterm-addon-serialize', () => ({ SerializeAddon: class {} }));
vi.mock('xterm-addon-webgl', () => ({ WebglAddon: class {} }));
vi.mock('@xterm/addon-web-links', () => ({ WebLinksAddon: class {} }));

/** A create whose resolution the test controls, plus a call counter. */
function deferredCreate() {
  let resolve!: (id: string) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<string>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  let calls = 0;
  return {
    promise,
    resolve,
    reject,
    create: () => {
      calls += 1;
      return promise;
    },
    calls: () => calls,
  };
}

const flush = () => new Promise<void>((r) => setTimeout(r, 0));

beforeEach(() => {
  _resetPtyLeases();
  terminalKillMock.mockReset();
  terminalKillMock.mockResolvedValue(undefined);
});

describe('PTY lease - at most one create per tabId', () => {
  it('a second acquire for the same tab joins the first and does NOT spawn again', async () => {
    const d = deferredCreate();
    const a = _acquirePtyLease('tab-1', d.create);
    const b = _acquirePtyLease('tab-1', d.create);
    expect(b).toBe(a);
    expect(d.calls()).toBe(1);
    d.resolve('pty-1');
    expect(await a.promise).toBe('pty-1');
    expect(await b.promise).toBe('pty-1');
  });

  it('different tabIds get independent leases', () => {
    const d = deferredCreate();
    const a = _acquirePtyLease('tab-1', d.create);
    const b = _acquirePtyLease('tab-2', d.create);
    expect(a).not.toBe(b);
    expect(d.calls()).toBe(2);
  });

  it('the StrictMode shape - setup, cleanup, setup - spawns exactly one PTY', async () => {
    const d = deferredCreate();
    // setup #1
    const first = _acquirePtyLease('tab-1', d.create);
    // cleanup #1 fires while the spawn is still in flight
    _releasePtyLease('tab-1', first);
    // setup #2 re-acquires: it must JOIN, not create a second shell
    const second = _acquirePtyLease('tab-1', d.create);
    expect(second).toBe(first);
    expect(d.calls()).toBe(1);
    d.resolve('pty-1');
    expect(await second.promise).toBe('pty-1');
    // Still alive: the second holder has not let go.
    expect(terminalKillMock).not.toHaveBeenCalled();
  });

  it('an orphaned in-flight create is killed as soon as it resolves', async () => {
    const d = deferredCreate();
    const lease = _acquirePtyLease('tab-1', d.create);
    _releasePtyLease('tab-1', lease);
    d.resolve('pty-1');
    await lease.promise;
    await flush();
    expect(terminalKillMock).toHaveBeenCalledExactlyOnceWith('pty-1');
  });

  it('the PTY is killed only when the last holder releases', async () => {
    const d = deferredCreate();
    const first = _acquirePtyLease('tab-1', d.create);
    const second = _acquirePtyLease('tab-1', d.create);
    d.resolve('pty-1');
    await first.promise;

    _releasePtyLease('tab-1', first);
    await flush();
    expect(terminalKillMock).not.toHaveBeenCalled(); // second holder still needs it

    _releasePtyLease('tab-1', second);
    await flush();
    expect(terminalKillMock).toHaveBeenCalledExactlyOnceWith('pty-1');
  });

  it('a duplicate release never double-kills (no quota double-release)', async () => {
    const d = deferredCreate();
    const lease = _acquirePtyLease('tab-1', d.create);
    d.resolve('pty-1');
    await lease.promise;

    _releasePtyLease('tab-1', lease);
    _releasePtyLease('tab-1', lease);
    _releasePtyLease('tab-1', lease);
    await flush();
    expect(terminalKillMock).toHaveBeenCalledTimes(1);
  });

  it('a failed create drops the lease so a retry gets a fresh spawn', async () => {
    const d = deferredCreate();
    const lease = _acquirePtyLease('tab-1', d.create);
    d.reject(new Error('Too many open terminals (12). Close some and retry.'));
    await expect(lease.promise).rejects.toThrow('Too many open terminals');
    expect(terminalKillMock).not.toHaveBeenCalled();

    // Retry: a brand new create is allowed (the old lease is gone).
    const retry = _acquirePtyLease('tab-1', () => Promise.resolve('pty-2'));
    expect(retry).not.toBe(lease);
    expect(await retry.promise).toBe('pty-2');
  });

  it('a rejected create is not an unhandled rejection', async () => {
    const d = deferredCreate();
    const lease = _acquirePtyLease('tab-1', d.create);
    d.reject(new Error('boom'));
    await expect(lease.promise).rejects.toThrow('boom');
    await flush(); // would surface as an unhandled rejection warning
  });
});

describe('attachThenCreate - listener before spawn', () => {
  it('subscribes with the same id it then spawns, and in that order', async () => {
    const order: string[] = [];
    const id = await attachThenCreate(
      'pty-order',
      async (ptyId) => { order.push(`attach:${ptyId}`); },
      async (ptyId) => { order.push(`create:${ptyId}`); return ptyId; },
    );
    expect(id).toBe('pty-order');
    expect(order).toEqual(['attach:pty-order', 'create:pty-order']);
  });

  it('never spawns when the pane unmounted while subscribing', async () => {
    const create = vi.fn(async () => 'pty-1');
    await expect(attachThenCreate(
      'pty-abort',
      async () => {},
      create,
      () => true,
    )).rejects.toThrow('terminal unmounted before spawn');
    expect(create).not.toHaveBeenCalled();
  });

  it('propagates a create failure to the caller', async () => {
    await expect(attachThenCreate(
      'pty-fail',
      async () => {},
      async () => { throw new Error('Too many open terminals (12)'); },
    )).rejects.toThrow('Too many open terminals');
  });
});

describe('terminalErrorMessage', () => {
  it('extracts the real reason from every shape a Tauri error arrives in', () => {
    expect(terminalErrorMessage('Too many open terminals (12)')).toBe('Too many open terminals (12)');
    expect(terminalErrorMessage(new Error('Failed to spawn shell'))).toBe('Failed to spawn shell');
    expect(terminalErrorMessage({ message: 'from an object' })).toBe('from an object');
    expect(terminalErrorMessage(404)).toBe('404');
    expect(terminalErrorMessage(undefined)).toBe('undefined');
  });
});
