import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '../../transport';
import {
  dedupeOpenCodeModels,
  describeModelProviderError,
  filterModelsForProvider,
  invalidateProviderModelCatalog,
  isFreeModelId,
  modelIsOffered,
  modelLooksFree,
  modelPriceState,
  OPENCODE_GO_CONSOLE_URL,
  parseModelDeprecation,
  providerListModels,
  readModelWindow,
  subscribeToModelWindows,
  unsupportedModelReason,
  unsupportedModelRouteLabel,
  zenProviderIsUsable,
} from '../providers';
import { isRetiredPresetModel, presetModelsFor } from '../../providerModels';

vi.mock('../../transport', () => ({ invoke: vi.fn() }));

const invokeMock = vi.mocked(invoke);

describe('free model provider policy', () => {
  it('recognises free ids without matching unrelated names', () => {
    expect(isFreeModelId('cat-jam-free')).toBe(true);
    expect(isFreeModelId('qwen/free-tier')).toBe(true);
    expect(isFreeModelId('freeform-model')).toBe(false);
    expect(isFreeModelId('freedom')).toBe(false);
  });

  it('keeps a free model on either OpenCode provider', () => {
    const models = [{ id: 'cat-jam-free' }, { id: 'kimi-k3' }];
    // Go may list a free model now; the duplicate is resolved after merging.
    expect(filterModelsForProvider('opencode-go', models).map((m) => m.id)).toEqual([
      'cat-jam-free',
      'kimi-k3',
    ]);
    expect(filterModelsForProvider('opencode', models).map((m) => m.id)).toEqual([
      'cat-jam-free',
      'kimi-k3',
    ]);
  });

  it('keeps every row field through the provider filter', () => {
    const row = {
      id: 'rich-model',
      context: 128_000,
      supports_thinking: true,
      thinking_levels: ['low'],
      routes: [{ api: 'responses', supported: true, reasoning_field: 'reasoning_effort' }],
      metadata: {
        go: { included: true },
        modalities: ['text'],
        cost: { input: 0 },
        capabilities: { tools: true },
      },
      free: true,
      replacement: 'next-model',
    };
    expect(filterModelsForProvider('opencode', [row])[0]).toBe(row);
  });

  it('treats Zen as usable only when connected and available', () => {
    expect(
      zenProviderIsUsable({ provider: 'opencode', has_key: true, availability: 'available' }),
    ).toBe(true);
    expect(
      zenProviderIsUsable({ provider: 'opencode', has_key: false, availability: 'available' }),
    ).toBe(false);
    expect(
      zenProviderIsUsable({
        provider: 'opencode',
        has_key: true,
        availability: 'models_unavailable',
      }),
    ).toBe(false);
    expect(
      zenProviderIsUsable({ provider: 'opencode-go', has_key: true, availability: 'available' }),
    ).toBe(false);
  });

  it('prefers the Go row when both providers list the same free model and both are usable', () => {
    const rows = [
      { provider: 'opencode-go', model: { id: 'cat-jam-free', free: true } },
      { provider: 'opencode', model: { id: 'cat-jam-free', free: true } },
      { provider: 'opencode-go', model: { id: 'kimi-k3' } },
    ];
    expect(
      dedupeOpenCodeModels(rows, [
        { provider: 'opencode', has_key: true, availability: 'available' },
        { provider: 'opencode-go', has_key: true, availability: 'available' },
      ]),
    ).toEqual([
      { provider: 'opencode-go', model: { id: 'cat-jam-free', free: true }, alsoOn: 'opencode' },
      { provider: 'opencode-go', model: { id: 'kimi-k3' } },
    ]);
  });

  it('keeps the Go free row when Zen is disconnected', () => {
    const rows = [
      { provider: 'opencode-go', model: { id: 'subq-savant-1.4-free', free: true } },
      { provider: 'opencode', model: { id: 'subq-savant-1.4-free', free: true } },
    ];
    expect(
      dedupeOpenCodeModels(rows, [
        { provider: 'opencode', has_key: false, availability: 'available' },
      ]),
    ).toEqual([
      {
        provider: 'opencode-go',
        model: { id: 'subq-savant-1.4-free', free: true },
        alsoOn: 'opencode',
      },
    ]);
    // A connected-but-unavailable Zen suppresses the Go row just as little.
    expect(
      dedupeOpenCodeModels(rows, [
        { provider: 'opencode', has_key: true, availability: 'models_unavailable' },
      ]),
    ).toEqual([
      {
        provider: 'opencode-go',
        model: { id: 'subq-savant-1.4-free', free: true },
        alsoOn: 'opencode',
      },
    ]);
  });

  it('keeps the runnable Go copy when the Zen copy has no supported protocol', () => {
    const rows = [
      {
        provider: 'opencode',
        model: {
          id: 'muse-ember-1.1-free',
          free: true,
          routes: [{ api: 'interactions', supported: false }],
        },
      },
      {
        provider: 'opencode-go',
        model: {
          id: 'muse-ember-1.1-free',
          free: true,
          routes: [{ api: 'responses', supported: true }],
        },
      },
    ];
    expect(
      dedupeOpenCodeModels(rows, [
        { provider: 'opencode', has_key: true, availability: 'available' },
        { provider: 'opencode-go', has_key: true, availability: 'available' },
      ]),
    ).toEqual([
      {
        provider: 'opencode-go',
        model: {
          id: 'muse-ember-1.1-free',
          free: true,
          routes: [{ api: 'responses', supported: true }],
        },
        alsoOn: 'opencode',
      },
    ]);
  });

  it('keeps the Go copy when both copies can run, and the usable one when neither can', () => {
    const bothRunnable = [
      {
        provider: 'opencode',
        model: { id: 'cat-jam-free', free: true, routes: [{ api: 'messages' }] },
      },
      {
        provider: 'opencode-go',
        model: { id: 'cat-jam-free', free: true, routes: [{ api: 'responses' }] },
      },
    ];
    expect(
      dedupeOpenCodeModels(bothRunnable, [
        { provider: 'opencode', has_key: true, availability: 'available' },
        { provider: 'opencode-go', has_key: true, availability: 'available' },
      ]),
    ).toEqual([{ ...bothRunnable[1], alsoOn: 'opencode' }]);

    const neitherRunnable = [
      {
        provider: 'opencode',
        model: {
          id: 'cat-jam-free',
          free: true,
          routes: [{ api: 'interactions', supported: false }],
        },
      },
      {
        provider: 'opencode-go',
        model: {
          id: 'cat-jam-free',
          free: true,
          routes: [{ api: 'generate-content', supported: false }],
        },
      },
    ];
    // Zen is usable, so its copy survives with the reason the picker shows.
    expect(
      dedupeOpenCodeModels(neitherRunnable, [
        { provider: 'opencode', has_key: true, availability: 'available' },
        { provider: 'opencode-go', has_key: true, availability: 'available' },
      ]),
    ).toEqual([{ ...neitherRunnable[0], alsoOn: 'opencode-go' }]);
    // Zen is not usable, so the Go copy survives instead.
    expect(
      dedupeOpenCodeModels(neitherRunnable, [
        { provider: 'opencode', has_key: false, availability: 'available' },
        { provider: 'opencode-go', has_key: true, availability: 'available' },
      ]),
    ).toEqual([{ ...neitherRunnable[1], alsoOn: 'opencode' }]);
  });

  it('keeps duplicate rows apart when the price is unknown or not free', () => {
    const unknown = [
      { provider: 'opencode', model: { id: 'mystery-model' } },
      { provider: 'opencode-go', model: { id: 'mystery-model' } },
    ];
    expect(dedupeOpenCodeModels(unknown, true)).toEqual(unknown);

    // Known-free on one side and unknown on the other is still not merged.
    const mixed = [
      { provider: 'opencode', model: { id: 'mixed-model' } },
      { provider: 'opencode-go', model: { id: 'mixed-model', free: true } },
    ];
    expect(dedupeOpenCodeModels(mixed, true)).toEqual(mixed);

    const paid = [
      { provider: 'opencode', model: { id: 'paid-model', free: false } },
      { provider: 'opencode-go', model: { id: 'paid-model', free: false } },
    ];
    expect(dedupeOpenCodeModels(paid, true)).toEqual(paid);
  });

  it('leaves a third provider listing the same free id untouched', () => {
    const rows = [
      { provider: 'opencode', model: { id: 'cat-jam-free', free: true } },
      { provider: 'opencode-go', model: { id: 'cat-jam-free', free: true } },
      { provider: 'proxy', model: { id: 'cat-jam-free', free: true } },
    ];
    const deduped = dedupeOpenCodeModels(rows, true);
    expect(deduped.filter((row) => row.provider === 'proxy')).toHaveLength(1);
    // The two OpenCode copies still resolve to one.
    expect(deduped.filter((row) => row.provider !== 'proxy')).toHaveLength(1);
  });

  it('respects the plan gate on either OpenCode provider when merging', () => {
    const rows = [
      { provider: 'opencode', model: { id: 'cat-jam-free', free: true } },
      { provider: 'opencode-go', model: { id: 'cat-jam-free', free: true } },
    ];
    expect(
      dedupeOpenCodeModels(rows, [
        {
          provider: 'opencode',
          has_key: true,
          availability: 'available',
          availability_reason: 'plan_upgrade_required',
        },
        { provider: 'opencode-go', has_key: true, availability: 'available' },
      ]),
    ).toEqual([{ ...rows[1], alsoOn: 'opencode' }]);
  });

  it('keeps a free model only Zen lists under Zen', () => {
    const rows = [
      { provider: 'opencode-go', model: { id: 'subq-savant-1.4-free' } },
      { provider: 'opencode', model: { id: 'muse-ember-1.1-free' } },
    ];
    for (const zenUsability of [false, true] as const) {
      const deduped = dedupeOpenCodeModels(rows, zenUsability);
      const muse = deduped.find((row) => row.model.id === 'muse-ember-1.1-free');
      expect(muse?.provider).toBe('opencode');
      expect(
        deduped.some(
          (row) => row.provider === 'opencode-go' && row.model.id === 'muse-ember-1.1-free',
        ),
      ).toBe(false);
      expect(
        deduped.some(
          (row) => row.provider === 'opencode-go' && row.model.id === 'subq-savant-1.4-free',
        ),
      ).toBe(true);
    }
  });

  it('allows a Responses-only Go row and keeps an unsupported Go route reasoned', () => {
    const responsesOnly = {
      provider: 'opencode-go',
      model: {
        id: 'subq-savant-1.4-free',
        routes: [{ api: 'responses', supported: true }],
      },
    };
    const deduped = dedupeOpenCodeModels([responsesOnly], false);
    expect(deduped).toEqual([responsesOnly]);
    expect(unsupportedModelReason(responsesOnly.model)).toBeUndefined();

    const unsupported = {
      provider: 'opencode-go',
      model: {
        id: 'subq-savant-1.4-free',
        routes: [{ api: 'interactions', supported: false }],
      },
    };
    expect(dedupeOpenCodeModels([unsupported], false)).toEqual([unsupported]);
    expect(unsupportedModelReason(unsupported.model)).toBe(
      'Served only over interactions, which Aleph cannot run yet.',
    );
    expect(unsupportedModelRouteLabel(unsupported.model)).toBe('interactions');
  });

  it('reports a price only from the provider answer, never from the id', () => {
    expect(modelPriceState({})).toBe('unknown');
    expect(modelPriceState({ free: null })).toBe('unknown');
    expect(modelPriceState({ free: true })).toBe('free');
    expect(modelPriceState({ free: false })).toBe('paid');

    // An unknown price is not shown as free, even when the id looks free.
    expect(modelLooksFree({})).toBe(false);
    expect(modelLooksFree({ free: null })).toBe(false);
    expect(modelLooksFree({ free: true })).toBe(true);
    expect(modelLooksFree({ free: false })).toBe(false);
  });

  it('hides a row the provider marks retired', () => {
    const models = [
      { id: 'retired-model', deprecated: true },
      { id: 'served-model' },
    ];
    expect(filterModelsForProvider('opencode', models).map((m) => m.id)).toEqual([
      'served-model',
    ]);
    expect(modelIsOffered('opencode', models[0])).toBe(false);
    expect(modelIsOffered('opencode', models[1])).toBe(true);
  });

  it('filters retired ids out of the offline preset catalog', () => {
    expect(isRetiredPresetModel('opencode-go', 'glm-5.2')).toBe(true);
    expect(isRetiredPresetModel('opencode-go', 'kimi-k3')).toBe(false);
    const go = presetModelsFor('opencode-go');
    expect(go.some((model) => model.id === 'glm-5.2')).toBe(false);
  });

  it('explains a model whose only routes the harness cannot run', () => {
    expect(
      unsupportedModelReason({ routes: [{ api: 'responses', supported: true }] }),
    ).toBeUndefined();
    expect(
      unsupportedModelReason({ routes: [{ api: 'interactions', supported: false }] }),
    ).toBe('Served only over interactions, which Aleph cannot run yet.');
    // No route metadata: keep the row selectable for older payloads.
    expect(unsupportedModelReason({})).toBeUndefined();
    // The backend flag wins over the local route list when present.
    expect(
      unsupportedModelReason({ routes: [{ api: 'responses', supported: false }] }),
    ).toBe('Served only over responses, which Aleph cannot run yet.');
  });

  it('labels the unsupported routes for grouping', () => {
    expect(
      unsupportedModelRouteLabel({
        routes: [
          { api: 'generate-content', supported: false },
          { api: 'interactions', supported: false },
        ],
      }),
    ).toBe('generate-content / interactions');
    expect(
      unsupportedModelRouteLabel({ routes: [{ api: 'messages', supported: false }] }),
    ).toBe('messages');
    // A supported route (or no metadata) needs no unsupported label.
    expect(
      unsupportedModelRouteLabel({ routes: [{ api: 'responses', supported: true }] }),
    ).toBeUndefined();
    expect(unsupportedModelRouteLabel({})).toBeUndefined();
  });
});

describe('provider model errors', () => {
  it('reads a 410 ModelDeprecated replacement out of the provider body', () => {
    const error =
      'opencode-go returned HTTP 410: {"error":"ModelDeprecated","metadata":{"replacement":"kimi-k3","provider":"opencode-go"}}';
    expect(parseModelDeprecation(error)).toEqual({
      replacement: 'kimi-k3',
      provider: 'opencode-go',
      model: undefined,
    });
    expect(describeModelProviderError('opencode-go', error)).toMatchObject({
      kind: 'deprecated',
      replacement: 'kimi-k3',
      replacementProvider: 'opencode-go',
    });
  });

  it('keeps the reporting provider for a free replacement when the body names none', () => {
    const error =
      'opencode-go returned HTTP 410: {"error":"ModelDeprecated","metadata":{"replacement":"cat-jam-free"}}';
    expect(describeModelProviderError('opencode-go', error)).toMatchObject({
      kind: 'deprecated',
      replacement: 'cat-jam-free',
      replacementProvider: 'opencode-go',
    });
  });

  it('ignores a deprecation with no replacement', () => {
    expect(parseModelDeprecation('HTTP 410 ModelDeprecated')).toBeNull();
    expect(describeModelProviderError('openai', 'HTTP 410 ModelDeprecated')).toBeNull();
  });

  it('explains the Go entitlement error instead of echoing it', () => {
    const issue = describeModelProviderError(
      'opencode-go',
      "opencode-go returned HTTP 403: This model isn't included in OpenCode Go",
    );
    expect(issue?.kind).toBe('go-entitlement');
    expect(issue?.text).toContain('OpenCode Zen');
    expect(issue?.text).not.toContain('returned HTTP');
    expect(issue).toMatchObject({
      href: OPENCODE_GO_CONSOLE_URL,
      actionLabel: 'Open Go console',
    });
  });

  it('names inactive plan, empty balance and limit windows distinctly', () => {
    const cases = [
      [
        'opencode-go returned HTTP 403: OpenCode Go subscription is inactive',
        /inactive|not in the plan/i,
      ],
      ['opencode-go returned HTTP 402: insufficient balance', /balance/i],
      ['opencode-go returned HTTP 429: monthly limit reached', /limit/i],
    ] as const;
    for (const [error, copy] of cases) {
      const issue = describeModelProviderError('opencode-go', error);
      expect(issue, error).toMatchObject({
        kind: 'go-entitlement',
        href: OPENCODE_GO_CONSOLE_URL,
      });
      expect(issue?.text, error).toMatch(copy);
      expect(issue?.text, error).not.toContain('returned HTTP');
    }
  });

  it('leaves unrelated errors quiet so Command Code plan handling stays intact', () => {
    expect(describeModelProviderError('commandcode', 'commandcode returned HTTP 429')).toBeNull();
  });
});

describe('provider model catalog requests', () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invalidateProviderModelCatalog();
  });

  it('sends force only when the read is forced', async () => {
    invokeMock.mockResolvedValue({ models: [], source: 'live', error: null } as never);

    await providerListModels('opencode-go');
    expect(invokeMock).toHaveBeenLastCalledWith('provider_list_models', {
      provider: 'opencode-go',
      force: null,
    });

    await providerListModels('opencode-go', { force: true });
    expect(invokeMock).toHaveBeenLastCalledWith('provider_list_models', {
      provider: 'opencode-go',
      force: true,
    });
  });

  it('drops an in-flight response that lands after invalidation', async () => {
    let resolve!: (value: unknown) => void;
    invokeMock.mockImplementation(
      () =>
        new Promise((done) => {
          resolve = done;
        }) as never,
    );
    const listener = vi.fn();
    const unsubscribe = subscribeToModelWindows(listener);

    const pending = providerListModels('opencode-go');
    invalidateProviderModelCatalog('opencode-go');
    // Invalidation itself notifies subscribers once so they drop the stale
    // window immediately; the late response must not notify again.
    listener.mockClear();
    resolve({
      models: [
        { id: 'stale-model', context: 1000, supports_thinking: false, thinking_levels: [] },
      ],
      source: 'live',
      error: null,
    });
    await pending;

    expect(readModelWindow('opencode-go', 'stale-model')).toBeUndefined();
    expect(listener).not.toHaveBeenCalled();
    unsubscribe();
  });
});
