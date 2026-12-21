import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { openUrl } from '@tauri-apps/plugin-opener';
import ModelPicker from '../ModelPicker';
import { useStore } from '../../../../store';
import { useAgentWindowStore } from '../../../../agent-window/agentStore';
import { useAgentPrefs } from '../../../../agent-window/prefs';
import {
  OPENCODE_GO_CONSOLE_URL,
  type ProviderInfo,
} from '../../../../lib/api/providers';

const { listMock, listModelsMock, setModelMock, catalog } = vi.hoisted(() => ({
  listMock: vi.fn(),
  listModelsMock: vi.fn(),
  setModelMock: vi.fn(),
  catalog: { revision: 0, invalidate: vi.fn() },
}));

vi.mock('../../../../lib/api/providers', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../../lib/api/providers')>();
  return {
    ...actual,
    providerList: () => listMock(),
    providerListModels: (provider: string, options?: { force?: boolean }) =>
      listModelsMock(provider, options),
    providerSetModel: (provider: string, model?: string, mode?: string, level?: string) =>
      setModelMock(provider, model, mode, level),
    providerModelCatalogRevision: () => catalog.revision,
    invalidateProviderModelCatalog: catalog.invalidate,
  };
});

beforeAll(() => {
  if (!Element.prototype.hasPointerCapture) Element.prototype.hasPointerCapture = () => false;
  if (!Element.prototype.setPointerCapture) Element.prototype.setPointerCapture = () => {};
  if (!Element.prototype.releasePointerCapture) Element.prototype.releasePointerCapture = () => {};
  if (!Element.prototype.scrollIntoView) Element.prototype.scrollIntoView = () => {};
  if (!globalThis.ResizeObserver) {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
});

afterEach(() => cleanup());

const rows: ProviderInfo[] = [
  {
    provider: 'openai',
    name: 'OpenAI',
    has_key: true,
    base_url: 'https://api.openai.com/v1',
    model: 'gpt-4.1',
    availability: 'available',
  },
  {
    provider: 'commandcode',
    name: 'Command Code',
    has_key: true,
    base_url: 'https://api.commandcode.ai/provider/v1',
    model: 'deepseek/deepseek-v4.1-flash',
    availability: 'models_unavailable',
    availability_reason: 'plan_upgrade_required',
  },
];

const openaiModels = [
  {
    id: 'gpt-4.1',
    name: 'GPT-4.1',
    context: 128_000,
    supports_thinking: false,
    thinking_levels: [],
  },
  {
    id: 'gpt-5.6-sol',
    name: 'GPT-5.6 Sol',
    context: 400_000,
    supports_thinking: true,
    thinking_levels: ['low', 'high'],
  },
];

const openUrlMock = vi.mocked(openUrl);

/** Shared mock reset for both picker hosts (popover and bottom sheet). */
function resetModelPickerMocks() {
  listMock.mockReset();
  listModelsMock.mockReset();
  setModelMock.mockReset();
  catalog.invalidate.mockReset();
  openUrlMock.mockReset();
  openUrlMock.mockResolvedValue(undefined);
  // Each test gets a fresh catalog key so the module-level model cache
  // cannot leak a previous test's provider response.
  catalog.revision += 1;
  // Recent picks persist in localStorage; never leak them across tests.
  localStorage.removeItem('haru:model-picker-recent');
  listMock.mockResolvedValue(rows);
  listModelsMock.mockImplementation((provider: string) =>
    Promise.resolve(
      provider === 'openai'
        ? { models: openaiModels, source: 'live', error: null }
        : { models: [], source: 'unavailable', error: null },
    ),
  );
  setModelMock.mockResolvedValue(undefined);
  useStore.setState({
    profile: {
      ...(useStore.getState().profile ?? {}),
      aiEditApiProvider: 'openai',
      aiModel: 'gpt-4.1',
    },
  } as never);
  useAgentPrefs.setState({
    favouriteModels: [],
    executionMode: 'work',
    autoApprovePlans: false,
  });
}

describe('ModelPicker', () => {
  beforeEach(resetModelPickerMocks);

  it('groups usable models by provider and shows blocked providers without options', async () => {
    const user = userEvent.setup();
    render(<ModelPicker />);
    const trigger = await screen.findByRole('button', { name: 'Model and provider' });
    await user.click(trigger);
    expect(await screen.findByRole('option', { name: /GPT-4.1/ })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: /GPT-5.6 Sol/ })).toHaveTextContent('400K');
    expect(screen.getByRole('option', { name: /GPT-4.1/ })).toHaveTextContent('128K');
    expect(screen.getAllByText('Connected · Models unavailable').length).toBeGreaterThan(0);
    expect(screen.getByRole('button', { name: /Manage providers/ })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: /deepseek/i })).toBeNull();
    // The blocked provider is never a selectable option.
    expect(screen.getAllByRole('option')).toHaveLength(2);
  });

  it('filters provider/model labels and chooses with the keyboard', async () => {
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
    const search = await screen.findByRole('combobox', { name: 'Search models and providers' });
    await user.type(search, 'sol');
    expect(screen.getByRole('option', { name: /GPT-5.6 Sol/ })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: /GPT-4.1/ })).toBeNull();
    await user.keyboard('{Enter}');
    await waitFor(() =>
      expect(setModelMock).toHaveBeenCalledWith('openai', 'gpt-5.6-sol', 'on', 'low'),
    );
    expect(screen.queryByRole('listbox')).toBeNull();
  });

  it('opens Providers from the blocked status', async () => {
    const user = userEvent.setup();
    const opened = vi.fn();
    window.addEventListener('haru:open-settings', opened);
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
    await user.click(await screen.findByRole('button', { name: /Manage providers/ }));
    expect(opened).toHaveBeenCalledTimes(1);
    expect(useAgentWindowStore.getState().settingsOpen).toBe(true);
    window.removeEventListener('haru:open-settings', opened);
  });

  it('reloads discovery when provider credentials change', async () => {
    render(<ModelPicker />);
    await waitFor(() => expect(listMock).toHaveBeenCalled());
    const before = listMock.mock.calls.length;
    await act(async () => {
      window.dispatchEvent(
        new CustomEvent('haru:provider-models-invalidated', { detail: { provider: 'openai' } }),
      );
    });
    await waitFor(() => expect(listMock.mock.calls.length).toBeGreaterThan(before));
  });

  it('shows the last sync time and refreshes the catalog on demand', async () => {
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    const sync = await screen.findByTestId('model-picker-sync');
    await waitFor(() => expect(sync).toHaveTextContent(/Synced \d{2}:\d{2}/));
    expect(sync).not.toHaveTextContent(/Zen/);

    const before = listModelsMock.mock.calls.length;
    await user.click(within(sync).getByRole('button', { name: /Refresh/ }));
    await waitFor(() => expect(listModelsMock.mock.calls.length).toBeGreaterThan(before));
    // Manual refresh asks the backend to re-probe, not to answer from cache.
    expect(listModelsMock).toHaveBeenLastCalledWith('openai', { force: true });
    await waitFor(() => expect(sync).toHaveTextContent(/Synced \d{2}:\d{2}/));
  });

  it('does not show a sync time when the catalog read fails', async () => {
    listModelsMock.mockResolvedValue({
      models: [],
      source: 'error',
      error: 'network down',
    });
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    const sync = await screen.findByTestId('model-picker-sync');
    await waitFor(() => expect(sync).toHaveTextContent('Not synced'));
  });

  it('opens when an external signal asks for the picker', async () => {
    const { rerender } = render(<ModelPicker openSignal={0} />);
    await waitFor(() => expect(listMock).toHaveBeenCalled());
    expect(screen.queryByRole('listbox')).toBeNull();
    rerender(<ModelPicker openSignal={1} />);
    expect(
      await screen.findByRole('combobox', { name: 'Search models and providers' }),
    ).toBeInTheDocument();
  });

  const model = (id: string, extra: Record<string, unknown> = {}) => ({
    id,
    name: id,
    context: 128_000,
    supports_thinking: false,
    thinking_levels: [],
    ...extra,
  });
  const openRow = (provider: string, hasKey = true): ProviderInfo => ({
    provider,
    has_key: hasKey,
    base_url: null,
    model: null,
    availability: 'available',
  });

  it('shows a Go free row when Zen does not list the same model', async () => {
    listMock.mockResolvedValue([openRow('opencode-go')]);
    listModelsMock.mockImplementation((provider: string) =>
      Promise.resolve(
        provider === 'opencode-go'
          ? {
              models: [
                model('muse-ember-1.1-free', { free: true }),
                model('hungerg-free', { free: true }),
                model('kimi-k3'),
              ],
              source: 'live',
              error: null,
            }
          : { models: [], source: 'unavailable', error: null },
      ),
    );
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    const free = await screen.findByRole('option', { name: /hungerg-free/ });
    expect(free).toHaveTextContent('free');
    const group = free.closest('.haru-model-picker__group');
    expect(group?.textContent).toContain('OpenCode Go');
    // The paid Go model is still offered.
    expect(screen.getByRole('option', { name: /kimi-k3/ })).toBeInTheDocument();

    // No hardcoded Zen-only allowlist: Go publishes Muse Ember, so Go offers it.
    const muse = screen.getByRole('option', { name: /muse-ember/ });
    expect(muse).not.toHaveAttribute('aria-disabled');
    expect(screen.queryByText('Zen free quota (1)')).toBeNull();
    await user.click(muse);
    expect(setModelMock.mock.calls[setModelMock.mock.calls.length - 1]?.slice(0, 2)).toEqual([
      'opencode-go',
      'muse-ember-1.1-free',
    ]);
  });

  it('keeps the Go row when both OpenCode providers list the same free model', async () => {
    listMock.mockResolvedValue([openRow('opencode-go'), openRow('opencode')]);
    listModelsMock.mockImplementation((provider: string) =>
      Promise.resolve(
        provider === 'opencode-go'
          ? {
              models: [
                model('cat-jam-free', { free: true }),
                model('kimi-k3'),
              ],
              source: 'live',
              error: null,
            }
          : {
              models: [
                model('cat-jam-free', { free: true }),
                model('tidepool-alpha-free', { free: true }),
              ],
              source: 'live',
              error: null,
            },
      ),
    );
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    const freeOptions = await screen.findAllByRole('option', { name: /cat-jam-free/ });
    expect(freeOptions).toHaveLength(1);
    // One row, with the dropped Zen listing hinted instead of silent.
    expect(freeOptions[0].title).toContain('also on Zen');
    expect(freeOptions[0]).toHaveTextContent('free');
    const group = freeOptions[0].closest('.haru-model-picker__group');
    expect(group?.textContent).toContain('OpenCode Go');
    // The paid Go model is still offered.
    expect(screen.getByRole('option', { name: /kimi-k3/ })).toBeInTheDocument();
  });

  it('keeps a Responses-only Go free row visible when Zen is disconnected', async () => {
    listMock.mockResolvedValue([openRow('opencode-go'), openRow('opencode', false)]);
    listModelsMock.mockImplementation((provider: string) =>
      Promise.resolve(
        provider === 'opencode-go'
          ? {
              models: [
                {
                  ...model('subq-savant-1.4-free', { free: true }),
                  routes: [{ api: 'responses', supported: true }],
                },
                model('kimi-k3'),
              ],
              source: 'live',
              error: null,
            }
          : {
              models: [model('subq-savant-1.4-free'), model('muse-ember-1.1-free')],
              source: 'live',
              error: null,
            },
      ),
    );
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    const subq = await screen.findByRole('option', { name: /subq-savant-1.4-free/ });
    expect(subq).toHaveTextContent('free');
    expect(subq).not.toHaveAttribute('aria-disabled');
    // Unfiltered rows carry their provider in the metadata line.
    expect(subq).toHaveTextContent('OpenCode Go');
    // Zen is disconnected, so its catalog is not loaded at all: the free
    // model only Zen lists never appears under Go.
    expect(screen.queryByRole('option', { name: /muse-ember-1\.1-free/ })).toBeNull();
    expect(screen.getAllByRole('option', { name: /subq-savant-1\.4-free/ })).toHaveLength(1);

    await user.click(subq);
    expect(setModelMock.mock.calls[setModelMock.mock.calls.length - 1]?.slice(0, 2)).toEqual([
      'opencode-go',
      'subq-savant-1.4-free',
    ]);
  });

  it('shows a Go free model on an unsupported route disabled with its reason', async () => {
    listMock.mockResolvedValue([openRow('opencode-go')]);
    listModelsMock.mockResolvedValue({
      models: [
        model('kimi-k3'),
        {
          ...model('subq-savant-1.4-free', { free: true }),
          routes: [{ api: 'interactions', supported: false }],
        },
      ],
      source: 'live',
      error: null,
    });
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    expect(await screen.findByRole('option', { name: /kimi-k3/ })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: /subq-savant-1\.4-free/ })).toBeNull();
    await user.click(
      screen.getByRole('button', { name: /1 model not supported by this harness/ }),
    );
    const disabled = screen.getByRole('option', { name: /subq-savant-1\.4-free/ });
    expect(disabled).toHaveAttribute('aria-disabled', 'true');
    expect(disabled).toHaveTextContent('OpenCode Go');
    expect(disabled).toHaveTextContent('free');
    expect(screen.getAllByText(/Served only over interactions/)).toHaveLength(1);
    const callsBefore = setModelMock.mock.calls.length;
    await user.click(disabled);
    expect(setModelMock.mock.calls.length).toBe(callsBefore);
  });

  it('offers a Responses-only model and disables an unsupported route with a reason', async () => {
    listMock.mockResolvedValue([openRow('opencode')]);
    listModelsMock.mockResolvedValue({
      models: [
        {
          ...model('subq-savant-1.4-free'),
          supports_thinking: true,
          thinking_levels: ['low', 'high'],
          routes: [
            {
              api: 'responses',
              base_url: 'https://opencode.ai/inference/openai/v1',
              supported: true,
            },
          ],
        },
        {
          ...model('interactions-only'),
          routes: [{ api: 'interactions', supported: false }],
        },
      ],
      source: 'live',
      error: null,
    });
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    // The Responses route is selectable and listed first.
    const subq = await screen.findByRole('option', { name: /subq-savant-1.4-free/ });
    expect(subq).not.toHaveAttribute('aria-disabled');

    // The unsupported route is collapsed into the one bottom section, not a
    // normal row among the usable models.
    expect(
      screen.getByRole('button', { name: /1 model not supported by this harness/ }),
    ).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('option', { name: /interactions-only/ })).toBeNull();

    // Expanding shows the model name and provider first, the short route as
    // secondary text, and the full reason + Docs link once for the group.
    await user.click(
      screen.getByRole('button', { name: /1 model not supported by this harness/ }),
    );
    const disabled = screen.getByRole('option', { name: /interactions-only/ });
    expect(disabled).toHaveAttribute('aria-disabled', 'true');
    expect(disabled).toHaveTextContent('interactions-only');
    expect(disabled).toHaveTextContent('OpenCode');
    expect(disabled).toHaveTextContent('interactions');
    expect(disabled).not.toHaveTextContent(/Served only over/);
    expect(screen.getAllByText(/Served only over interactions/)).toHaveLength(1);
    expect(screen.getAllByRole('button', { name: /Docs/ })).toHaveLength(1);
    // Usable rows stay ahead of the unsupported section.
    expect(screen.getAllByRole('option')[0]).toBe(subq);

    const callsBefore = setModelMock.mock.calls.length;
    await user.click(disabled);
    expect(setModelMock.mock.calls.length).toBe(callsBefore);

    await user.click(screen.getByRole('button', { name: /Docs/ }));
    expect(openUrlMock).toHaveBeenCalledWith('https://opencode.ai/docs/providers');

    await user.click(subq);
    expect(setModelMock).toHaveBeenCalledWith(
      'opencode',
      'subq-savant-1.4-free',
      'on',
      'low',
    );
  });

  it('collapses unsupported models into one counted section grouped by route', async () => {
    const gc = {
      routes: [
        { api: 'generate-content', supported: false },
        { api: 'interactions', supported: false },
      ],
    };
    const msg = { routes: [{ api: 'messages', supported: false }] };
    listMock.mockResolvedValue([openRow('opencode'), openRow('openai')]);
    listModelsMock.mockImplementation((provider: string) =>
      Promise.resolve(
        provider === 'openai'
          ? {
              models: [
                model('usable-openai'),
                { ...model('openai-gc-only'), ...gc },
              ],
              source: 'live',
              error: null,
            }
          : {
              models: [
                model('usable-zen'),
                { ...model('zen-gc-only'), ...gc },
                { ...model('zen-msg-only'), ...msg },
                { ...model('zen-msg-free', { free: true }), ...msg },
              ],
              source: 'live',
              error: null,
            },
      ),
    );
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    expect(await screen.findByRole('option', { name: /usable-zen/ })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: /usable-openai/ })).toBeInTheDocument();
    // One collapsed section carries the total, not a row per unsupported model.
    const toggle = screen.getByRole('button', {
      name: /4 models not supported by this harness/,
    });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('option', { name: /zen-gc-only/ })).toBeNull();
    expect(screen.queryByRole('option', { name: /zen-msg-only/ })).toBeNull();

    await user.click(toggle);

    // Grouped by route/reason with counts, one Docs link per group, and the
    // full reason sentence stated once per group (never per row).
    expect(screen.getByText('generate-content / interactions (2)')).toBeInTheDocument();
    expect(screen.getByText('messages (2)')).toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: /Docs/ })).toHaveLength(2);
    expect(
      screen.getAllByText(
        'Served only over generate-content, interactions, which Aleph cannot run yet.',
      ),
    ).toHaveLength(1);
    expect(
      screen.getAllByText('Served only over messages, which Aleph cannot run yet.'),
    ).toHaveLength(1);

    // Every expanded row identifies itself: name first, then its provider.
    for (const name of ['openai-gc-only', 'zen-gc-only', 'zen-msg-only', 'zen-msg-free']) {
      const row = screen.getByRole('option', { name: new RegExp(name) });
      expect(row).toHaveAttribute('aria-disabled', 'true');
      expect(row).not.toHaveTextContent(/Served only over/);
    }
    expect(screen.getByRole('option', { name: /openai-gc-only/ })).toHaveTextContent('OpenAI');
    expect(screen.getByRole('option', { name: /zen-gc-only/ })).toHaveTextContent('OpenCode');
    expect(screen.getByRole('option', { name: /zen-msg-free/ })).toHaveTextContent('free');
    // Usable models remain the first options in the list.
    const options = screen.getAllByRole('option');
    expect(options[0]).toHaveTextContent(/usable/);
    expect(options[1]).toHaveTextContent(/usable/);
  });

  it('bounds the expanded unsupported list behind show more', async () => {
    const unsupported = Array.from({ length: 25 }, (_, index) => ({
      ...model(`gc-bounded-${index}`),
      routes: [{ api: 'generate-content', supported: false }],
    }));
    listMock.mockResolvedValue([openRow('opencode')]);
    listModelsMock.mockResolvedValue({
      models: [model('usable-only'), ...unsupported],
      source: 'live',
      error: null,
    });
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    expect(await screen.findByRole('option', { name: /usable-only/ })).toBeInTheDocument();
    await user.click(
      screen.getByRole('button', { name: /25 models not supported by this harness/ }),
    );
    // First page only: the usable row plus 20 unsupported rows.
    expect(screen.getAllByRole('option')).toHaveLength(21);
    expect(screen.getByRole('option', { name: /gc-bounded-0/ })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: /gc-bounded-24/ })).toBeNull();

    await user.click(screen.getByRole('button', { name: /Show more \(5 more\)/ }));
    expect(screen.getAllByRole('option')).toHaveLength(26);
    expect(screen.getByRole('option', { name: /gc-bounded-24/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Show more/ })).toBeNull();
  });

  it('labels unsupported matches when searching and never selects them', async () => {
    listMock.mockResolvedValue([openRow('opencode')]);
    listModelsMock.mockResolvedValue({
      models: [
        model('usable-zen'),
        {
          ...model('searchable-gemini'),
          routes: [{ api: 'generate-content', supported: false }],
        },
      ],
      source: 'live',
      error: null,
    });
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
    const search = await screen.findByRole('combobox', {
      name: 'Search models and providers',
    });
    await user.type(search, 'searchable');

    // The match is surfaced under the unsupported label, not as a normal row.
    const toggle = screen.getByRole('button', {
      name: /1 model not supported by this harness/,
    });
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    const row = screen.getByRole('option', { name: /searchable-gemini/ });
    expect(row).toHaveAttribute('aria-disabled', 'true');
    expect(row).toHaveTextContent('OpenCode');
    expect(row).toHaveTextContent('generate-content');
    expect(screen.queryByRole('option', { name: /usable-zen/ })).toBeNull();

    const callsBefore = setModelMock.mock.calls.length;
    await user.keyboard('{Enter}');
    expect(setModelMock.mock.calls.length).toBe(callsBefore);
  });

  it('keeps usable models first and skips disabled rows by keyboard', async () => {
    listMock.mockResolvedValue([openRow('opencode')]);
    listModelsMock.mockResolvedValue({
      models: [
        {
          ...model('dead-one'),
          routes: [{ api: 'interactions', supported: false }],
        },
        model('usable-a'),
        {
          ...model('dead-two'),
          routes: [{ api: 'messages', supported: false }],
        },
        model('usable-b'),
      ],
      source: 'live',
      error: null,
    });
    useStore.setState({
      profile: {
        ...(useStore.getState().profile ?? {}),
        aiEditApiProvider: 'opencode',
        aiModel: 'usable-a',
      },
    } as never);
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
    await screen.findByRole('combobox', { name: 'Search models and providers' });

    // Only usable rows are options, in list order, despite interleaving.
    const visible = screen.getAllByRole('option');
    expect(visible).toHaveLength(2);
    expect(visible[0]).toHaveTextContent('usable-a');
    expect(visible[1]).toHaveTextContent('usable-b');

    const search = screen.getByRole('combobox', { name: 'Search models and providers' });
    await user.click(search);
    // Active starts on the selected usable-a; stepping must skip dead-two
    // and land on usable-b, never on a disabled row.
    await user.keyboard('{ArrowDown}');
    const callsBefore = setModelMock.mock.calls.length;
    await user.keyboard('{Enter}');
    expect(setModelMock.mock.calls.length).toBe(callsBefore + 1);
    expect(setModelMock.mock.calls[setModelMock.mock.calls.length - 1]?.slice(0, 2)).toEqual([
      'opencode',
      'usable-b',
    ]);
  });

  it('hides a model the provider marks retired', async () => {
    listMock.mockResolvedValue([openRow('openai')]);
    listModelsMock.mockResolvedValue({
      models: [
        ...openaiModels,
        {
          ...model('retired-model'),
          deprecated: true,
          replacement: 'gpt-5.6-sol',
        },
      ],
      source: 'live',
      error: null,
    });
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    await screen.findByRole('option', { name: /GPT-4.1/ });
    expect(screen.queryByRole('option', { name: /retired-model/ })).toBeNull();
  });

  it('never offers rows from an errored provider response', async () => {
    listMock.mockResolvedValue([openRow('openai')]);
    listModelsMock.mockResolvedValue({
      models: [model('should-not-show')],
      source: 'error',
      error: 'network down',
    });
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    await screen.findByRole('combobox', { name: 'Search models and providers' });
    await waitFor(() =>
      expect(screen.queryByRole('option', { name: /should-not-show/ })).toBeNull(),
    );
  });

  it('does not ask for Zen sign-in when Go itself lists the free model', async () => {
    listMock.mockResolvedValue([openRow('opencode-go')]);
    listModelsMock.mockResolvedValue({
      models: [model('cat-jam-free'), model('kimi-k3')],
      source: 'live',
      error: null,
    });
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    expect(await screen.findByRole('option', { name: /cat-jam-free/ })).toBeInTheDocument();
    expect(
      screen.queryByText('Sign in to OpenCode to use free models'),
    ).toBeNull();
  });

  it('offers a one-click switch to a deprecated model replacement', async () => {
    listModelsMock.mockImplementation((provider: string) =>
      Promise.resolve(
        provider === 'openai'
          ? {
              models: openaiModels,
              source: 'preset',
              error:
                'openai returned HTTP 410: {"error":"ModelDeprecated","metadata":{"replacement":"gpt-5.6-sol"}}',
            }
          : { models: [], source: 'unavailable', error: null },
      ),
    );
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    // A 410 drops the stale catalog before the user acts, so the retired row
    // cannot survive behind the switch prompt.
    await waitFor(() => expect(catalog.invalidate).toHaveBeenCalledWith('openai'));
    await user.click(await screen.findByRole('button', { name: /Switch to gpt-5.6-sol/ }));
    await waitFor(() =>
      expect(
        setModelMock.mock.calls.some(
          ([provider, id]) => provider === 'openai' && id === 'gpt-5.6-sol',
        ),
      ).toBe(true),
    );
    expect(catalog.invalidate).toHaveBeenCalledWith('openai');
  });

  it('explains an OpenCode Go entitlement error instead of showing it raw', async () => {
    listMock.mockResolvedValue([openRow('opencode-go')]);
    listModelsMock.mockResolvedValue({
      models: [],
      source: 'error',
      error: "opencode-go returned HTTP 403: This model isn't included in OpenCode Go",
    });
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    expect(await screen.findByText(/Use OpenCode Zen/)).toBeInTheDocument();
    // Zen is not connected, so the free-model sign-in hint is useful here.
    expect(
      screen.getByText('Sign in to OpenCode to use free models'),
    ).toBeInTheDocument();
    expect(screen.queryByText(/returned HTTP 403/)).toBeNull();

    await user.click(screen.getByRole('button', { name: /Open Go console/ }));
    expect(openUrlMock).toHaveBeenCalledWith(OPENCODE_GO_CONSOLE_URL);
  });

  it('keeps the Go copy when Zen lists the same free model over an unsupported protocol', async () => {
    listMock.mockResolvedValue([openRow('opencode-go'), openRow('opencode')]);
    listModelsMock.mockImplementation((provider: string) =>
      Promise.resolve(
        provider === 'opencode-go'
          ? {
              models: [
                {
                  ...model('cat-jam-free', { free: true }),
                  routes: [{ api: 'chat-completions', supported: true }],
                },
                model('kimi-k3'),
              ],
              source: 'live',
              error: null,
            }
          : {
              models: [
                {
                  ...model('cat-jam-free', { free: true }),
                  routes: [{ api: 'interactions', supported: false }],
                },
              ],
              source: 'live',
              error: null,
            },
      ),
    );
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    // One row, on the provider whose protocol can actually run it.
    const free = await screen.findByRole('option', { name: /cat-jam-free/ });
    expect(free).not.toHaveAttribute('aria-disabled');
    expect(free.title).toContain('also on Zen');
    expect(screen.getAllByRole('option', { name: /cat-jam-free/ })).toHaveLength(1);
    // The kept Go copy names its provider in the metadata line.
    expect(free).toHaveTextContent('OpenCode Go');

    await user.click(free);
    expect(setModelMock.mock.calls[setModelMock.mock.calls.length - 1]?.slice(0, 2)).toEqual([
      'opencode-go',
      'cat-jam-free',
    ]);
  });

  it('marks the selected model with a check', async () => {
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    const selected = await screen.findByRole('option', { name: /GPT-4.1/ });
    expect(selected).toHaveAttribute('aria-selected', 'true');
    expect(selected.querySelector('.haru-model-picker__check svg')).not.toBeNull();
    const other = screen.getByRole('option', { name: /GPT-5.6 Sol/ });
    expect(other).toHaveAttribute('aria-selected', 'false');
    expect(other.querySelector('.haru-model-picker__check svg')).toBeNull();
  });

  it('keeps favourites before recent without duplicating a model or changing keyboard order', async () => {
    localStorage.setItem('haru:model-picker-recent', JSON.stringify({ openai: ['gpt-4.1', 'gpt-5.6-sol'] }));
    useAgentPrefs.setState({ favouriteModels: ['openai:gpt-5.6-sol'] });
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
    const options = await screen.findAllByRole('option');
    expect(options).toHaveLength(2);
    expect(options[0]).toHaveTextContent('GPT-5.6 Sol');
    expect(options[0].closest('.haru-model-picker__group')).toHaveTextContent('Favourites');
    expect(options[1].closest('.haru-model-picker__group')).toHaveTextContent('Recent');
    await user.keyboard('{ArrowUp}{Enter}');
    expect(setModelMock).toHaveBeenLastCalledWith('openai', 'gpt-5.6-sol', 'on', 'low');
  });

  it('lifts recently picked models for the provider into Recent and persists them', async () => {
    const user = userEvent.setup();
    render(<ModelPicker />);
    const trigger = await screen.findByRole('button', { name: 'Model and provider' });
    await user.click(trigger);
    await user.click(await screen.findByRole('option', { name: /GPT-5.6 Sol/ }));

    expect(JSON.parse(localStorage.getItem('haru:model-picker-recent') ?? '{}')).toEqual({
      openai: ['gpt-5.6-sol'],
    });

    await user.click(trigger);
    const sol = await screen.findByRole('option', { name: /GPT-5.6 Sol/ });
    // Recent leads the list and the row is not duplicated in All models.
    expect(screen.getAllByRole('option', { name: /GPT-5.6 Sol/ })).toHaveLength(1);
    expect(screen.getAllByRole('option')[0]).toBe(sol);
    expect(
      sol
        .closest('.haru-model-picker__group')
        ?.querySelector('.haru-model-picker__group-label')?.textContent,
    ).toContain('Recent');
    expect(screen.getByText('All models')).toBeInTheDocument();
  });

  it('caps Recent at the last three stored picks for the provider', async () => {
    localStorage.setItem(
      'haru:model-picker-recent',
      JSON.stringify({ openai: ['gpt-5.6-sol', 'gpt-4.1', 'missing-a', 'missing-b'] }),
    );
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    const sol = await screen.findByRole('option', { name: /GPT-5.6 Sol/ });
    expect(
      sol
        .closest('.haru-model-picker__group')
        ?.querySelector('.haru-model-picker__group-label')?.textContent,
    ).toContain('Recent');
    // Both usable models are recent, so there is no All models group.
    expect(screen.getAllByRole('option')).toHaveLength(2);
    expect(screen.queryByText('All models')).toBeNull();
  });

  it('searches globally after browsing a provider and routes a single click', async () => {
    listMock.mockResolvedValue([openRow('openai'), openRow('opencode')]);
    listModelsMock.mockImplementation(async (provider: string) => ({
      models: provider === 'openai' ? openaiModels : [model('zen-model')], source: 'live', error: null,
    }));
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
    const rail = within(await screen.findByRole('group', { name: 'Filter by provider' }));
    expect(rail.getAllByRole('button')[0]).toHaveTextContent('All3');
    await user.click(rail.getByRole('button', { name: 'OpenAI' }));
    expect(screen.queryByRole('option', { name: /zen-model/ })).toBeNull();
    await user.keyboard('zen');
    expect(rail.getByRole('button', { name: 'All providers' })).toHaveAttribute('aria-pressed', 'true');
    await user.click(screen.getByRole('option', { name: /zen-model/ }));
    expect(setModelMock.mock.lastCall?.slice(0, 2)).toEqual(['opencode', 'zen-model']);
    expect(screen.queryByRole('listbox')).toBeNull();
  });

  it('scrolls the active option into view on keyboard navigation', async () => {
    const scrollIntoView = vi.fn();
    const original = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = scrollIntoView as typeof Element.prototype.scrollIntoView;
    try {
      const user = userEvent.setup();
      render(<ModelPicker />);
      await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
      const search = await screen.findByRole('combobox', {
        name: 'Search models and providers',
      });
      await user.click(search);
      scrollIntoView.mockClear();
      await user.keyboard('{ArrowDown}');
      await waitFor(() =>
        expect(scrollIntoView).toHaveBeenCalledWith({ block: 'nearest' }),
      );
      expect(
        screen.getByRole('option', { name: /GPT-5.6 Sol/ }),
      ).toHaveAttribute('data-active', 'true');
    } finally {
      Element.prototype.scrollIntoView = original;
    }
  });

  it('resets the list scroll offset when the provider filter changes', async () => {
    listMock.mockResolvedValue([...rows, openRow('opencode')]);
    listModelsMock.mockImplementation((provider: string) =>
      Promise.resolve(
        provider === 'openai'
          ? { models: openaiModels, source: 'live', error: null }
          : provider === 'opencode'
            ? { models: [model('zen-model')], source: 'live', error: null }
            : { models: [], source: 'unavailable', error: null },
      ),
    );
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
    await screen.findByRole('option', { name: /GPT-4.1/ });

    const list = document.querySelector<HTMLElement>('.haru-model-picker__list');
    expect(list).not.toBeNull();
    if (list) list.scrollTop = 40;
    await user.click(screen.getByRole('button', { name: 'OpenCode' }));
    expect(screen.getByRole('option', { name: /zen-model/ })).toBeInTheDocument();
    expect(list?.scrollTop).toBe(0);
  });

  it('filters from the provider rail and clears back to all models', async () => {
    listMock.mockResolvedValue([...rows, openRow('opencode')]);
    listModelsMock.mockImplementation((provider: string) =>
      Promise.resolve(
        provider === 'openai'
          ? { models: openaiModels, source: 'live', error: null }
          : provider === 'opencode'
            ? { models: [model('zen-model')], source: 'live', error: null }
            : { models: [], source: 'unavailable', error: null },
      ),
    );
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
    await screen.findByRole('option', { name: /GPT-4.1/ });

    // Only providers that published a model get a rail mark; the blocked
    // Command Code provider does not.
    expect(screen.queryByRole('button', { name: 'Command Code' })).toBeNull();

    await user.click(screen.getByRole('button', { name: 'OpenCode' }));
    expect(screen.getByRole('option', { name: /zen-model/ })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: /GPT-4.1/ })).toBeNull();

    await user.click(screen.getByRole('button', { name: 'All providers' }));
    expect(await screen.findByRole('option', { name: /GPT-4.1/ })).toBeInTheDocument();
  });

  it('pins a model, persists it and keeps favourites bounded', async () => {
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    await user.click(await screen.findByRole('button', { name: 'Favourite GPT-4.1' }));
    expect(useAgentPrefs.getState().favouriteModels).toEqual(['openai:gpt-4.1']);
    expect(screen.getByRole('button', { name: 'Unfavourite GPT-4.1' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    await waitFor(() =>
      expect(
        JSON.parse(localStorage.getItem('haru-agent-storage') ?? '{}').state.favouriteModels,
      ).toEqual(['openai:gpt-4.1']),
    );

    await act(async () => {
      for (let index = 0; index < 25; index += 1) {
        useAgentPrefs.getState().toggleFavouriteModel(`openai:extra-${index}`);
      }
    });
    const pinned = useAgentPrefs.getState().favouriteModels;
    expect(pinned).toHaveLength(20);
    expect(pinned).toContain('openai:extra-24');
    expect(pinned).not.toContain('openai:extra-0');
  });

  it('applies thinking levels without tier chips', async () => {
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    const sol = await screen.findByRole('option', { name: /GPT-5.6 Sol/ });
    expect(sol.querySelector('.haru-model-picker__badge')).toBeNull();

    await user.click(sol);
    // Picking it derives the thinking level exactly as before.
    expect(setModelMock).toHaveBeenLastCalledWith('openai', 'gpt-5.6-sol', 'on', 'low');
  });

  it('shows counted provider filters without shortcut hints', async () => {
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    expect(screen.queryByText(/navigate|⌘K/)).toBeNull();

    const all = screen.getByRole('button', { name: 'All providers' });
    const openai = screen.getByRole('button', { name: 'OpenAI' });
    expect(all).toHaveAttribute('aria-pressed', 'true');
    expect(openai).toHaveAttribute('aria-pressed', 'false');
    expect(openai).toHaveTextContent('OpenAI2');

    await user.click(openai);
    expect(openai).toHaveAttribute('aria-pressed', 'true');
    expect(all).toHaveAttribute('aria-pressed', 'false');
  });

  it('traps Tab inside the popover and closes with Escape from search', async () => {
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    const search = await screen.findByRole('combobox', {
      name: 'Search models and providers',
    });
    expect(search).toHaveFocus();

    // Tab is trapped: shift-tab from the first control wraps to the last.
    await user.tab({ shift: true });
    expect(screen.getByRole('button', { name: /Refresh/ })).toHaveFocus();

    await user.click(search);
    expect(search).toHaveFocus();
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('listbox')).toBeNull());
  });

  it('shows an empty state when a search matches nothing', async () => {
    listMock.mockResolvedValue([openRow('openai')]);
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
    const search = await screen.findByRole('combobox', {
      name: 'Search models and providers',
    });
    await user.type(search, 'zzz-no-model');
    expect(screen.getByText(/No models match/)).toBeInTheDocument();
    expect(screen.queryByRole('option')).toBeNull();
  });
});

describe('ModelPicker bottom sheet (narrow)', () => {
  function setWidth(width: number) {
    Object.defineProperty(window, 'innerWidth', {
      configurable: true,
      writable: true,
      value: width,
    });
    window.dispatchEvent(new Event('resize'));
  }

  beforeEach(resetModelPickerMocks);

  afterEach(() => setWidth(1024));

  it('renders the same picker as a bottom sheet at phone width, not a popover', async () => {
    setWidth(390);
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    const sheet = await screen.findByTestId('model-picker-sheet');
    expect(sheet).toHaveClass('haru-model-picker-sheet');
    expect(sheet).toHaveAttribute('aria-modal', 'true');
    expect(screen.getByRole('dialog', { name: 'Choose a model' })).toBe(sheet);
    // The anchored desktop popover host is not mounted at this width.
    expect(document.querySelector('.haru-model-picker-popover')).toBeNull();
    expect(screen.getByTestId('model-picker-sheet-backdrop')).toBeInTheDocument();
    // Same content: search, provider chips and the grouped model list.
    expect(
      await screen.findByRole('combobox', { name: 'Search models and providers' }),
    ).toBeInTheDocument();
    expect(screen.getByRole('option', { name: /GPT-4.1/ })).toBeInTheDocument();
    expect(screen.getByText('All models')).toBeInTheDocument();
    // The desktop keyboard hint stays out of the touch sheet.
    expect(screen.queryByText(/navigate/)).toBeNull();
    expect(screen.getByRole('button', { name: 'Close model picker' })).toBeInTheDocument();
  });

  it('closes the sheet with Escape from the grabber and restores the trigger', async () => {
    setWidth(390);
    const user = userEvent.setup();
    render(<ModelPicker />);
    const trigger = await screen.findByRole('button', { name: 'Model and provider' });
    await user.click(trigger);
    await screen.findByTestId('model-picker-sheet');

    screen.getByRole('button', { name: 'Close model picker' }).focus();
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByTestId('model-picker-sheet')).toBeNull());
    expect(trigger).toHaveFocus();
  });

  it('closes the sheet from the backdrop', async () => {
    setWidth(390);
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
    await screen.findByTestId('model-picker-sheet');

    await user.click(screen.getByTestId('model-picker-sheet-backdrop'));
    await waitFor(() => expect(screen.queryByTestId('model-picker-sheet')).toBeNull());
  });

  it('traps Tab focus inside the sheet', async () => {
    setWidth(390);
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));
    await screen.findByTestId('model-picker-sheet');

    const grabber = screen.getByRole('button', { name: 'Close model picker' });
    const refresh = screen.getByRole('button', { name: /Refresh/ });
    grabber.focus();
    await user.tab({ shift: true });
    expect(refresh).toHaveFocus();
    await user.tab();
    expect(grabber).toHaveFocus();
  });

  it('keeps the anchored popover at desktop width', async () => {
    setWidth(1280);
    const user = userEvent.setup();
    render(<ModelPicker />);
    await user.click(await screen.findByRole('button', { name: 'Model and provider' }));

    expect(await screen.findByRole('option', { name: /GPT-4.1/ })).toBeInTheDocument();
    expect(document.querySelector('.haru-model-picker-popover')).not.toBeNull();
    expect(screen.queryByTestId('model-picker-sheet')).toBeNull();
    expect(screen.queryByTestId('model-picker-sheet-backdrop')).toBeNull();
  });
});
