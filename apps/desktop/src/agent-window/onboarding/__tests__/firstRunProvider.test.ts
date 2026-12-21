import { describe, expect, it } from 'vitest';
import type { ProviderInfo } from '../../../lib/api/providers';
import {
  FIRST_RUN_PROVIDERS,
  FIRST_RUN_PROVIDER_STORAGE_KEY,
  clearFirstRunProviderState,
  firstRunProviderLabel,
  firstRunProviderStatus,
  hasUsableProvider,
  markFirstRunProviderDone,
  preferredFirstRunProvider,
  readFirstRunProviderState,
  shouldShowFirstRunProviderSetup,
  usableProviderRow,
} from '../firstRunProvider';

function memoryStorage(initial: Record<string, string> = {}): Storage {
  const data = new Map(Object.entries(initial));
  return {
    get length() {
      return data.size;
    },
    clear: () => data.clear(),
    getItem: (key: string) => data.get(key) ?? null,
    key: (index: number) => Array.from(data.keys())[index] ?? null,
    removeItem: (key: string) => {
      data.delete(key);
    },
    setItem: (key: string, value: string) => {
      data.set(key, value);
    },
  };
}

const available: ProviderInfo = {
  provider: 'openai',
  name: 'OpenAI',
  has_key: true,
  base_url: 'https://api.openai.com/v1',
  model: 'gpt-5.6-sol',
  availability: 'available',
};

const planBlocked: ProviderInfo = {
  provider: 'commandcode',
  name: 'Command Code',
  has_key: true,
  base_url: 'https://api.commandcode.ai/provider/v1',
  model: 'deepseek/deepseek-v4.1-flash',
  availability: 'models_unavailable',
  availability_reason: 'plan_upgrade_required',
};

const invalid: ProviderInfo = {
  provider: 'kimi-code',
  name: 'Kimi Code',
  has_key: true,
  base_url: 'https://api.kimi.com/coding/v1',
  model: 'kimi-for-coding',
  availability: 'invalid_credential',
};

describe('first-run provider gate', () => {
  it('opens for a new install with no provider', () => {
    expect(
      shouldShowFirstRunProviderSetup({
        hasOnboarded: false,
        providers: [],
        state: null,
      }),
    ).toBe(true);
  });

  it('opens when the profile has no onboarding flag yet', () => {
    // A brand-new profile is `undefined` until its first write; that must not
    // be mistaken for a returning install.
    expect(
      shouldShowFirstRunProviderSetup({
        hasOnboarded: undefined,
        providers: [],
        state: null,
      }),
    ).toBe(true);
  });

  it('never intercepts an existing install', () => {
    expect(
      shouldShowFirstRunProviderSetup({
        hasOnboarded: true,
        providers: [],
        state: null,
      }),
    ).toBe(false);
  });

  it('never intercepts an already usable configuration', () => {
    expect(
      shouldShowFirstRunProviderSetup({
        hasOnboarded: false,
        providers: [available],
        state: null,
      }),
    ).toBe(false);
    expect(hasUsableProvider([available])).toBe(true);
  });

  it('does not count a plan-limited or rejected key as ready', () => {
    for (const row of [planBlocked, invalid]) {
      expect(hasUsableProvider([row])).toBe(false);
      expect(
        shouldShowFirstRunProviderSetup({
          hasOnboarded: false,
          providers: [row],
          state: null,
        }),
      ).toBe(true);
    }
  });

  it('does not open after Skip or Continue', () => {
    const skipped = { outcome: 'skipped' as const, at: 1 };
    const completed = { outcome: 'completed' as const, at: 2 };
    for (const state of [skipped, completed]) {
      expect(
        shouldShowFirstRunProviderSetup({
          hasOnboarded: false,
          providers: [],
          state,
        }),
      ).toBe(false);
    }
  });

  it('round-trips the one-time outcome and ignores corrupt values', () => {
    const store = memoryStorage();
    expect(readFirstRunProviderState(store)).toBeNull();
    const saved = markFirstRunProviderDone('skipped', store);
    expect(saved.outcome).toBe('skipped');
    expect(readFirstRunProviderState(store)).toMatchObject({
      outcome: 'skipped',
      at: expect.any(Number),
    });

    store.setItem(FIRST_RUN_PROVIDER_STORAGE_KEY, '{not json');
    expect(readFirstRunProviderState(store)).toBeNull();
    store.setItem(FIRST_RUN_PROVIDER_STORAGE_KEY, '{"outcome":"later"}');
    expect(readFirstRunProviderState(store)).toBeNull();

    clearFirstRunProviderState(store);
    expect(readFirstRunProviderState(store)).toBeNull();
  });

  it('ships real provider-owned destinations and honest blocked status', () => {
    const byId = new Map(FIRST_RUN_PROVIDERS.map((entry) => [entry.id, entry]));
    expect(byId.get('opencode')?.link.href).toBe('https://opencode.ai/console');
    expect(byId.get('opencode-go')?.link.href).toBe('https://opencode.ai/console/go');
    expect(byId.get('commandcode')?.link.href).toBe('https://commandcode.ai/settings/keys');
    expect(byId.get('openai')?.link.href).toBe('https://platform.openai.com/api-keys');
    expect(byId.get('kimi-code')?.link.href).toBe('https://www.kimi.com/code');
    expect(byId.get('fireworks')?.link.href).toBe(
      'https://app.fireworks.ai/settings/users/api-keys',
    );
    expect(byId.get('glm-coding')?.link.href).toContain('docs.z.ai');
    expect(byId.get('github-copilot')?.link.href).toBe(
      'https://github.com/settings/personal-access-tokens/new',
    );

    const status = firstRunProviderStatus('commandcode', [planBlocked]);
    expect(status.kind).toBe('models_unavailable');
    expect(status.tone).toBe('warning');
    expect(status.detail).toMatch(/plan|credits/i);
  });

  it('preselects a detected importable source, otherwise the first tile', () => {
    expect(preferredFirstRunProvider([])).toBe(FIRST_RUN_PROVIDERS[0].id);
    expect(
      preferredFirstRunProvider([{ provider: 'openai', usable: true }]),
    ).toBe('openai');
    // A detection-only hint never moves the selection.
    expect(
      preferredFirstRunProvider([{ provider: 'openai', usable: false }]),
    ).toBe(FIRST_RUN_PROVIDERS[0].id);
    // A source HARU has no tile for falls back to the first tile.
    expect(
      preferredFirstRunProvider([{ provider: 'anthropic', usable: true }]),
    ).toBe(FIRST_RUN_PROVIDERS[0].id);
  });

  it('finds the first usable row and labels it for the ready state', () => {
    expect(usableProviderRow([planBlocked, available])?.provider).toBe('openai');
    expect(usableProviderRow([planBlocked, invalid])).toBeUndefined();
    expect(firstRunProviderLabel(available)).toBe('OpenAI API');
    expect(firstRunProviderLabel({ provider: 'custom-endpoint', name: 'Custom' })).toBe(
      'Custom',
    );
    expect(firstRunProviderLabel({ provider: 'custom-endpoint' })).toBe('custom-endpoint');
  });
});
