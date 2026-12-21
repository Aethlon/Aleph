import {
  providerIsUsable,
  type DiscoveredProviderSource,
  type ProviderInfo,
} from '../../lib/api/providers';
import {
  describeProviderStatus,
  type ProviderStatus,
} from '../../components/settings/providerStatus';

/**
 * The first-run provider screen is intentionally small and local-first.
 *
 * It is not a second provider settings page: the tiles describe the supported
 * model providers, and the selected provider reuses the shared account card so
 * every credential flow stays in one place. The screen only decides whether the
 * person has a usable provider, and it never treats a saved-but-blocked key as
 * ready.
 */

export const FIRST_RUN_PROVIDER_STORAGE_KEY = 'haru:first-run-provider:v1';

export type FirstRunProviderOutcome = 'completed' | 'skipped';

export interface FirstRunProviderState {
  outcome: FirstRunProviderOutcome;
  at: number;
}

export interface FirstRunProviderDefinition {
  id: string;
  label: string;
  /** One sentence shown on the tile. */
  blurb: string;
  /** The honest detail shown beside the selected tile. */
  guidance: string;
  /** Real provider-owned destination, not a HARU help page. */
  link: { href: string; label: string };
}

/**
 * Order is deliberate: the two OpenCode options first, then the key-based
 * providers, then Copilot. A person only needs to pick one.
 */
export const FIRST_RUN_PROVIDERS: readonly FirstRunProviderDefinition[] = [
  {
    id: 'opencode',
    label: 'OpenCode',
    blurb: 'Sign in with your OpenCode account.',
    guidance:
      'Uses the OpenCode Console device sign-in, so the same account works here and in the desktop app. A separate Console account is not a Go subscription.',
    link: { href: 'https://opencode.ai/console', label: 'Open console' },
  },
  {
    id: 'opencode-go',
    label: 'OpenCode Go',
    blurb: 'Use a Go personal API key.',
    guidance:
      'Create the key under Account → Personal API keys. Workspace oc_sk_ keys are rejected by Go, and Go has no separate OAuth sign-in.',
    link: { href: 'https://opencode.ai/console/go', label: 'Open Go console' },
  },
  {
    id: 'commandcode',
    label: 'Command Code',
    blurb: 'Use a Command Code Provider key.',
    guidance:
      'Provider API access is separate from Go plan usage. Without credits or GOAT, the key is saved but models stay unavailable.',
    link: { href: 'https://commandcode.ai/settings/keys', label: 'Open API keys' },
  },
  {
    id: 'openai',
    label: 'OpenAI API',
    blurb: 'Use a Platform API key.',
    guidance:
      'This is an API key, not a ChatGPT subscription or ChatGPT sign-in. Create it in the OpenAI Platform.',
    link: { href: 'https://platform.openai.com/api-keys', label: 'Open API keys' },
  },
  {
    id: 'kimi-code',
    label: 'Kimi Code',
    blurb: 'Use a Kimi Code key.',
    guidance:
      'Kimi Code keys are separate from Moonshot platform keys and only work on the coding endpoint.',
    link: { href: 'https://www.kimi.com/code', label: 'Open Kimi Code' },
  },
  {
    id: 'fireworks',
    label: 'Fireworks AI',
    blurb: 'Use a Fireworks API key.',
    guidance:
      'Paste a Fireworks API key (fw_…) to use open models on the Fireworks inference API, including Nexus Auto routing (`auto`) on the same key.',
    link: { href: 'https://app.fireworks.ai/settings/users/api-keys', label: 'Open API keys' },
  },
  {
    id: 'glm-coding',
    label: 'GLM Coding',
    blurb: 'Use a Z.AI GLM Coding Plan key.',
    guidance:
      'The coding endpoint is separate from the general pay-as-you-go API key. Use the account that owns the Coding Plan.',
    link: { href: 'https://docs.z.ai/devpack/tool/others', label: 'Open setup guide' },
  },
  {
    id: 'github-copilot',
    label: 'GitHub Copilot',
    blurb: 'Use a fine-grained GitHub token.',
    guidance:
      'Classic ghp_ tokens are not supported. Create a fine-grained token with the Copilot Requests permission and an active Copilot seat.',
    link: { href: 'https://github.com/settings/personal-access-tokens/new', label: 'Create token' },
  },
];

export function firstRunProvider(
  provider: string,
): FirstRunProviderDefinition | undefined {
  return FIRST_RUN_PROVIDERS.find((entry) => entry.id === provider);
}

export function firstRunProviderRow(
  provider: string,
  rows: readonly ProviderInfo[],
): ProviderInfo | undefined {
  return rows.find((row) => row.provider === provider);
}

export function firstRunProviderStatus(
  provider: string,
  rows: readonly ProviderInfo[],
): ProviderStatus {
  return describeProviderStatus(provider, firstRunProviderRow(provider, rows));
}

/** One supported, actually usable provider is enough. */
export function hasUsableProvider(rows: readonly ProviderInfo[]): boolean {
  return rows.some(providerIsUsable);
}

/** The first usable row, which is the provider the READY state names. */
export function usableProviderRow(rows: readonly ProviderInfo[]): ProviderInfo | undefined {
  return rows.find(providerIsUsable);
}

/** Display name for a provider row, preferring the first-run tile's wording. */
export function firstRunProviderLabel(row: Pick<ProviderInfo, 'provider' | 'name'>): string {
  return firstRunProvider(row.provider)?.label ?? row.name ?? row.provider;
}

/**
 * The tile to select when the screen opens: a detected source that can be
 * imported (an existing login is the fastest path), otherwise the first tile.
 * Detection-only hints do not move the selection.
 */
export function preferredFirstRunProvider(
  detected: readonly Pick<DiscoveredProviderSource, 'provider' | 'usable'>[],
): string {
  const importable = detected.find((source) => source.usable);
  if (importable && firstRunProvider(importable.provider)) return importable.provider;
  return FIRST_RUN_PROVIDERS[0].id;
}

export function hasBlockedProvider(rows: readonly ProviderInfo[]): boolean {
  return rows.some(
    (row) => Boolean(firstRunProvider(row.provider)) && row.has_key && !providerIsUsable(row),
  );
}

export interface FirstRunProviderGateInput {
  hasOnboarded: boolean | undefined;
  providers: readonly ProviderInfo[];
  state: FirstRunProviderState | null;
}

/**
 * Existing installs and people who already have a working configuration are
 * never intercepted. A failed/plan-limited key does not count as configured.
 *
 * Only a positive fact hides the screen: a finished legacy onboarding
 * (`hasOnboarded === true`), a saved first-run outcome, or a usable provider.
 * An unknown flag (`undefined` - a brand-new profile before its first write)
 * is a first run, not a returning install. A failed provider read is also not
 * proof of a working setup; the screen stays up and offers Retry.
 */
export function shouldShowFirstRunProviderSetup({
  hasOnboarded,
  providers,
  state,
}: FirstRunProviderGateInput): boolean {
  if (hasOnboarded === true) return false;
  if (state) return false;
  return !hasUsableProvider(providers);
}

function storage(): Storage | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
}

export function readFirstRunProviderState(
  store: Storage | null = storage(),
): FirstRunProviderState | null {
  if (!store) return null;
  try {
    const raw = store.getItem(FIRST_RUN_PROVIDER_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<FirstRunProviderState> | null;
    if (
      parsed?.outcome !== 'completed' &&
      parsed?.outcome !== 'skipped'
    ) {
      return null;
    }
    return {
      outcome: parsed.outcome,
      at: typeof parsed.at === 'number' ? parsed.at : 0,
    };
  } catch {
    return null;
  }
}

export function markFirstRunProviderDone(
  outcome: FirstRunProviderOutcome,
  store: Storage | null = storage(),
): FirstRunProviderState {
  const state: FirstRunProviderState = { outcome, at: Date.now() };
  try {
    store?.setItem(FIRST_RUN_PROVIDER_STORAGE_KEY, JSON.stringify(state));
  } catch {
    /* A private/blocked storage area must not block the rest of the app. */
  }
  return state;
}

export function clearFirstRunProviderState(
  store: Storage | null = storage(),
): void {
  try {
    store?.removeItem(FIRST_RUN_PROVIDER_STORAGE_KEY);
  } catch {
    /* ignore */
  }
}
