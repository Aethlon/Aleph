/**
 * The bridge is the single Tauri subscriber for harness events. Its table is
 * bus-name keyed now, and the transport owns the wire spelling - this pins that
 * names whose wire form keeps an underscore are not "prettified" into a
 * listener that never fires.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('../../../transport', () => ({
  getTransport: () => ({ isAvailable: () => true }),
  invoke: vi.fn().mockResolvedValue([]),
  listen: vi.fn().mockResolvedValue(() => {}),
}));

import { listen } from '../../../transport';
import { destroyHarnessBridge, initHarnessBridge } from '../harness-bridge';

const listenMock = vi.mocked(listen);

afterEach(() => {
  destroyHarnessBridge();
  listenMock.mockClear();
});

describe('harness bridge subscriptions', () => {
  it('subscribes with bus names the transport can normalise', async () => {
    await initHarnessBridge();
    const names = listenMock.mock.calls.map(([name]) => name);
    expect(names).toContain('session.tool.approval_pending');
    expect(names).toContain('session.tool.approval_resolved');
    expect(names).toContain('remote.credential_required');
    expect(names).toContain('session.subagent.started');
    // The old hand-written wire spellings silently never fired.
    expect(names).not.toContain('session-tool-approval-pending');
    expect(names).not.toContain('remote-credential-required');
  });
});
