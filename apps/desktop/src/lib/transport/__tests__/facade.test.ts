/**
 * The public facade (`index.ts`).
 *
 * `invoke` is deliberately the shim's implementation, so the first test pins
 * that identity: if someone reintroduces a second copy, the 30 test files that
 * mock `@tauri-apps/api/core` stop intercepting facade call sites and fail
 * as "the store never loaded". `listen`/`once` are exercised against a stub
 * transport so the payload contract (bare payload, no Tauri envelope) is
 * asserted without a runtime.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  capabilities,
  convertFileSrc,
  emitTo,
  invoke,
  listen,
  once,
  sandboxRoot,
  setTransport,
} from '../index';
import { invoke as shimInvoke } from '../shim-core';
import type { HaruTransport } from '../types';

afterEach(() => {
  setTransport(null);
});

function stubTransport(over: Partial<HaruTransport> = {}): HaruTransport {
  return {
    id: 'mock',
    capabilities: { windowControl: false, windowCreation: false, dialog: false, pluginPassthrough: false },
    isAvailable: () => true,
    invoke: vi.fn().mockResolvedValue(null),
    listen: vi.fn().mockResolvedValue(() => {}),
    emitTo: vi.fn().mockResolvedValue(undefined),
    sandboxRoot: vi.fn().mockResolvedValue(null),
    ...over,
  };
}

describe('the facade export surface', () => {
  it('exposes the seam as functions', () => {
    for (const fn of [invoke, listen, once, emitTo, convertFileSrc, sandboxRoot, capabilities]) {
      expect(typeof fn).toBe('function');
    }
  });

  it('invoke is the shim implementation, not a second copy', () => {
    // Same resolved module, so `vi.mock('@tauri-apps/api/core')` reaches it.
    expect(invoke).toBe(shimInvoke);
  });

  it('delegates listen to the selected transport', async () => {
    const transport = stubTransport();
    setTransport(transport);
    const cb = vi.fn();

    const off = await listen('session.finish', cb);
    expect(transport.listen).toHaveBeenCalledWith('session.finish', cb);
    expect(typeof off).toBe('function');
  });
});

describe('once', () => {
  it('resolves with the first payload and detaches', async () => {
    let handler: ((payload: unknown) => void) | undefined;
    const unlisten = vi.fn();
    const transport = stubTransport({
      listen: vi.fn(async (_busName: string, cb: (payload: unknown) => void) => {
        handler = cb;
        return unlisten;
      }) as HaruTransport['listen'],
    });
    setTransport(transport);

    const pending = once<{ n: number }>('session.finish');
    // Two events before the listen promise settles: the second must not
    // re-resolve, and the subscription must still be detached exactly once.
    handler?.({ n: 1 });
    handler?.({ n: 2 });

    await expect(pending).resolves.toEqual({ n: 1 });
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it('rejects when the transport cannot listen', async () => {
    setTransport('daemon-ipc');
    await expect(once('session.finish')).rejects.toThrow(/transport unavailable/);
  });
});
