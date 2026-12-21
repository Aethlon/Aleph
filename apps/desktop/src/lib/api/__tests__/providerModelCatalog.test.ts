import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '../../transport';
import {
  invalidateProviderModelCatalog,
  providerListModels,
} from '../providers';

vi.mock('../../transport', () => ({ invoke: vi.fn() }));

const invokeMock = vi.mocked(invoke);

describe('provider model catalog refresh', () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invalidateProviderModelCatalog();
  });

  it('coalesces concurrent list requests for one provider', async () => {
    let resolve!: (value: unknown) => void;
    invokeMock.mockImplementation(
      () =>
        new Promise((done) => {
          resolve = done;
        }) as never,
    );

    const first = providerListModels('opencode-go');
    const second = providerListModels('opencode-go');
    expect(invokeMock).toHaveBeenCalledTimes(1);

    resolve({
      models: [{ id: 'kimi-k3', supports_thinking: false, thinking_levels: [] }],
      source: 'live',
      error: null,
    });
    await expect(first).resolves.toMatchObject({ source: 'live' });
    await expect(second).resolves.toMatchObject({ source: 'live' });
  });

  it('starts a new request after the catalog is invalidated', async () => {
    let resolveFirst!: (value: unknown) => void;
    invokeMock.mockImplementationOnce(
      () =>
        new Promise((done) => {
          resolveFirst = done;
        }) as never,
    );
    invokeMock.mockResolvedValue({ models: [], source: 'live', error: null } as never);

    const first = providerListModels('opencode');
    expect(invokeMock).toHaveBeenCalledTimes(1);

    invalidateProviderModelCatalog('opencode');
    const second = providerListModels('opencode');
    expect(invokeMock).toHaveBeenCalledTimes(2);

    resolveFirst({ models: [], source: 'live', error: null });
    await first;
    await second;
  });
});
