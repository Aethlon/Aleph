/**
 * The claims poll runs every few seconds alongside world refreshes. Merging a
 * pre-await world snapshot back would resurrect agents/tasks/index that a
 * refresh already replaced, so the merge must read the current world.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { VantaWorldView } from '../../lib/api/vanta';

vi.mock('../../lib/api/vanta', () => ({
  vantaBootstrap: vi.fn(),
  vantaClaims: vi.fn(),
  vantaWorldState: vi.fn(),
}));

import { vantaClaims } from '../../lib/api/vanta';
import { useVantaStore } from '../vantaStore';

const claimsMock = vi.mocked(vantaClaims);

function world(over: Partial<VantaWorldView> = {}): VantaWorldView {
  return {
    root: 'C:/p',
    revision: 1,
    summary: '',
    agents: [],
    tasks: [],
    claims: [],
    conflicts: [],
    rules: [],
    index: { files: 0, symbols: 0, edges: 0, approx_bytes: 0, revision: 1 },
    event_histogram: {},
    recent_events: [],
    ...over,
  };
}

describe('vanta claims refresh', () => {
  beforeEach(() => {
    claimsMock.mockReset();
    useVantaStore.setState({ dir: 'C:/p', world: world(), loading: false, error: null });
  });

  it('merges claims into the current world, not the one captured before the await', async () => {
    let resolve!: (value: { claims: VantaWorldView['claims']; conflicts: VantaWorldView['conflicts'] }) => void;
    claimsMock.mockImplementation(() => new Promise((r) => { resolve = r; }));

    const pending = useVantaStore.getState().refreshClaims();
    // A world refresh lands while claims are in flight.
    useVantaStore.setState({ world: world({ revision: 2, agents: [{ agent_id: 'new' } as never] }) });
    resolve({ claims: [{ resource: 1, path: 'a.ts', agents: ['x'] }], conflicts: [] });
    await pending;

    const live = useVantaStore.getState().world!;
    expect(live.revision).toBe(2);
    expect(live.agents.map((a) => a.agent_id)).toEqual(['new']);
    expect(live.claims).toHaveLength(1);
  });

  it('ignores a claims answer for a project that is no longer open', async () => {
    let resolve!: (value: { claims: VantaWorldView['claims']; conflicts: VantaWorldView['conflicts'] }) => void;
    claimsMock.mockImplementation(() => new Promise((r) => { resolve = r; }));

    const pending = useVantaStore.getState().refreshClaims();
    useVantaStore.setState({ dir: 'C:/other', world: world({ root: 'C:/other' }) });
    resolve({ claims: [{ resource: 1, path: 'a.ts', agents: ['x'] }], conflicts: [] });
    await pending;

    expect(useVantaStore.getState().world!.claims).toHaveLength(0);
  });
});
