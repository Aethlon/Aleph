import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { listModelsMock, catalog } = vi.hoisted(() => ({
  listModelsMock: vi.fn(),
  catalog: { revision: 0 },
}));

vi.mock('../api/providers', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../api/providers')>();
  return {
    ...actual,
    providerListModels: (provider: string, options?: { force?: boolean }) =>
      listModelsMock(provider, options),
    providerModelCatalogRevision: () => catalog.revision,
  };
});

import { presetModelsFor, useProviderModels } from '../providerModels';

describe('useProviderModels', () => {
  beforeEach(() => {
    listModelsMock.mockReset();
    // A fresh catalog key keeps the module-level cache from leaking between
    // tests.
    catalog.revision += 1;
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('does not substitute presets when the Go plan rejects the request', async () => {
    listModelsMock.mockResolvedValue({
      models: [],
      source: 'error',
      error: 'opencode-go returned HTTP 429: OpenCode Go limit reached',
    });
    const { result } = renderHook(() => useProviderModels('opencode-go'));

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.models).toEqual([]);
    expect(result.current.issue?.kind).toBe('go-entitlement');
  });

  it('keeps an empty authenticated list empty instead of showing static rows', async () => {
    listModelsMock.mockResolvedValue({ models: [], source: 'live', error: null });
    const { result } = renderHook(() => useProviderModels('opencode'));

    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.models).toEqual([]);
    expect(result.current.source).toBe('live');
  });

  it('never falls back to static rows when the read itself fails', async () => {
    // A resolved provider error is covered above (the Go plan test); a
    // rejected invoke must not bring the static catalog back either.
    listModelsMock.mockRejectedValue(new Error('offline'));
    const { result } = renderHook(() => useProviderModels('opencode'));
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.models).toEqual([]);
    expect(result.current.source).toBe('error');
  });

  it('keeps every metadata field the provider sent on the rows', async () => {
    const row = {
      id: 'rich-model',
      name: 'Rich Model',
      context: 200_000,
      max_output: 64_000,
      supports_thinking: true,
      thinking_levels: ['low', 'high'],
      routes: [
        {
          api: 'responses',
          base_url: 'https://opencode.ai/inference/openai/v1',
          supported: true,
          reasoning_field: 'reasoning_effort',
        },
      ],
      metadata: {
        go: { included: true },
        modalities: ['text', 'image'],
        cost: { input: 0, output: 0 },
        capabilities: { tools: true },
      },
      free: true,
      replacement: 'next-model',
    };
    listModelsMock.mockResolvedValue({ models: [row], source: 'live', error: null });
    const { result } = renderHook(() => useProviderModels('opencode'));

    await waitFor(() => expect(result.current.models).toHaveLength(1));
    expect(result.current.models[0]).toMatchObject(row);
    expect(result.current.lastSyncedAt).toBeGreaterThan(0);
  });

  it('hides a deprecated row from the live list', async () => {
    listModelsMock.mockResolvedValue({
      models: [
        { id: 'retired-model', supports_thinking: false, thinking_levels: [], deprecated: true },
        { id: 'served-model', supports_thinking: false, thinking_levels: [] },
      ],
      source: 'live',
      error: null,
    });
    const { result } = renderHook(() => useProviderModels('opencode'));

    await waitFor(() =>
      expect(result.current.models.map((model) => model.id)).toEqual(['served-model']),
    );
  });

  it('does not invent a price or routes in the offline preset mapping', () => {
    const presets = presetModelsFor('opencode-go');
    expect(presets.length).toBeGreaterThan(0);
    expect(presets.every((model) => model.free === undefined)).toBe(true);
    expect(presets.every((model) => model.routes === undefined)).toBe(true);
  });

  it('reuses the cache inside the TTL and refetches when forced', async () => {
    listModelsMock.mockResolvedValue({
      models: [{ id: 'one', supports_thinking: false, thinking_levels: [] }],
      source: 'live',
      error: null,
    });
    const { result } = renderHook(() => useProviderModels('opencode'));
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(listModelsMock).toHaveBeenCalledTimes(1);

    await act(async () => {
      await result.current.refresh();
    });
    expect(listModelsMock).toHaveBeenCalledTimes(1);

    await act(async () => {
      await result.current.refresh(true);
    });
    expect(listModelsMock).toHaveBeenCalledTimes(2);
    expect(listModelsMock).toHaveBeenLastCalledWith('opencode', { force: true });
  });

  it('only advances lastSyncedAt on a successful fresh fetch', async () => {
    let clock = 1_000;
    vi.spyOn(Date, 'now').mockImplementation(() => clock);
    listModelsMock.mockResolvedValue({
      models: [{ id: 'one', supports_thinking: false, thinking_levels: [] }],
      source: 'live',
      error: null,
    });
    const { result } = renderHook(() => useProviderModels('opencode'));
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.lastSyncedAt).toBe(1_000);

    // A cache hit does not advance it.
    clock = 2_000;
    await act(async () => {
      await result.current.refresh();
    });
    expect(result.current.lastSyncedAt).toBe(1_000);

    // An error does not advance it either.
    listModelsMock.mockResolvedValue({
      models: [],
      source: 'error',
      error: 'boom',
    });
    clock = 3_000;
    await act(async () => {
      await result.current.refresh(true);
    });
    expect(result.current.lastSyncedAt).toBe(1_000);

    // The next successful fresh fetch does.
    listModelsMock.mockResolvedValue({
      models: [{ id: 'two', supports_thinking: false, thinking_levels: [] }],
      source: 'live',
      error: null,
    });
    clock = 4_000;
    await act(async () => {
      await result.current.refresh(true);
    });
    expect(result.current.lastSyncedAt).toBe(4_000);
  });

  it('ignores a stale response that lands after a forced refresh', async () => {
    const pending: Array<(value: unknown) => void> = [];
    listModelsMock.mockImplementation(
      () =>
        new Promise((resolve) => {
          pending.push(resolve);
        }),
    );
    const { result } = renderHook(() => useProviderModels('opencode'));
    await waitFor(() => expect(pending).toHaveLength(1));

    let forced!: Promise<void>;
    act(() => {
      forced = result.current.refresh(true);
    });
    await waitFor(() => expect(pending).toHaveLength(2));

    await act(async () => {
      pending[1]({
        models: [{ id: 'fresh', supports_thinking: false, thinking_levels: [] }],
        source: 'live',
        error: null,
      });
      await forced;
    });
    await act(async () => {
      pending[0]({
        models: [{ id: 'stale', supports_thinking: false, thinking_levels: [] }],
        source: 'live',
        error: null,
      });
    });
    expect(result.current.models.map((model) => model.id)).toEqual(['fresh']);
  });

  it('refreshes on focus only once the cached entry is stale', async () => {
    let clock = 1_000_000;
    vi.spyOn(Date, 'now').mockImplementation(() => clock);
    listModelsMock.mockResolvedValue({
      models: [{ id: 'one', supports_thinking: false, thinking_levels: [] }],
      source: 'live',
      error: null,
    });
    const { result } = renderHook(() => useProviderModels('opencode'));
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(listModelsMock).toHaveBeenCalledTimes(1);

    act(() => {
      window.dispatchEvent(new Event('focus'));
    });
    expect(listModelsMock).toHaveBeenCalledTimes(1);

    clock += 61_000;
    await act(async () => {
      window.dispatchEvent(new Event('focus'));
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(listModelsMock).toHaveBeenCalledTimes(2);
  });
});
