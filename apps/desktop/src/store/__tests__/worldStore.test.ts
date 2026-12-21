/**
 * The world mirror is rebuilt from snapshots plus deltas. Two overlapping
 * `world_get_state` reads must land in request order: a slow answer for a
 * project the user already left cannot merge into the new one.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../../lib/transport', () => ({
  invoke: vi.fn(),
  listen: vi.fn(),
  getTransport: () => ({ isAvailable: () => false }),
}));

import { invoke } from '../../lib/transport';
import { WORLD_SESSION_CAP, boundWorldEntries, useWorldStore, type WorldEntry, type WorldSnapshot } from '../worldStore';

const invokeMock = vi.mocked(invoke);

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => { resolve = r; });
  return { promise, resolve };
}

describe('world store refresh ordering', () => {
  beforeEach(() => {
    invokeMock.mockReset();
    useWorldStore.setState({ activeDir: '', sessions: {}, dags: {} });
  });

  it('drops a snapshot that resolves after a newer refresh', async () => {
    const first = deferred<WorldSnapshot>();
    const second = deferred<WorldSnapshot>();
    invokeMock
      .mockImplementationOnce(() => first.promise as Promise<never>)
      .mockImplementationOnce(() => second.promise as Promise<never>);

    const p1 = useWorldStore.getState().refresh('C:/a');
    const p2 = useWorldStore.getState().refresh('C:/b');

    second.resolve({ sessions: [{ session_id: 'b', dir: 'C:/b' }] });
    await p2;
    first.resolve({ sessions: [{ session_id: 'a', dir: 'C:/a' }] });
    await p1;

    const ids = Object.keys(useWorldStore.getState().sessions);
    expect(ids).toEqual(['b']);
  });
});

describe('world store bounds', () => {
  it('evicts the oldest entries beyond the cap', () => {
    const entries: Record<string, WorldEntry> = {};
    for (let index = 0; index < WORLD_SESSION_CAP + 5; index += 1) {
      entries[`s${index}`] = { session_id: `s${index}` };
    }
    const bounded = boundWorldEntries(entries, WORLD_SESSION_CAP);
    expect(Object.keys(bounded)).toHaveLength(WORLD_SESSION_CAP);
    expect(bounded['s0']).toBeUndefined();
    expect(bounded[`s${WORLD_SESSION_CAP + 4}`]).toBeTruthy();
  });

  it('keeps the active project rows even when they are the oldest', () => {
    const entries: Record<string, WorldEntry> = {
      keep: { session_id: 'keep', dir: 'C:/active' },
      old: { session_id: 'old', dir: 'C:/other' },
    };
    const bounded = boundWorldEntries(entries, 1, 'C:/active');
    expect(bounded.keep).toBeTruthy();
    expect(bounded.old).toBeUndefined();
  });

  it('bounds a whole-world refresh snapshot', async () => {
    useWorldStore.setState({ activeDir: '', sessions: {}, dags: {} });
    invokeMock.mockResolvedValueOnce({
      sessions: Array.from({ length: WORLD_SESSION_CAP + 10 }, (_, index) => ({ session_id: `s${index}` })),
    });
    await useWorldStore.getState().refresh('');
    expect(Object.keys(useWorldStore.getState().sessions)).toHaveLength(WORLD_SESSION_CAP);
  });
});
