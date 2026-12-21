import {
  providerIsUsable,
  type ProviderAvailability,
  type ProviderInfo,
} from '../../lib/api/providers';

export const COMMAND_CODE_KEYS_URL = 'https://commandcode.ai/settings/keys';
export const COMMAND_CODE_BILLING_URL = 'https://commandcode.ai/billing';

export type ProviderStatusKind =
  | 'not_connected'
  | 'available'
  | 'models_unavailable'
  | 'invalid_credential'
  | 'network_unavailable';

export interface ProviderStatusAction {
  label: string;
  href: string;
}

export interface ProviderStatus {
  kind: ProviderStatusKind;
  label: string;
  detail: string;
  tone: 'neutral' | 'success' | 'warning' | 'danger';
  canRetest: boolean;
  actions: ProviderStatusAction[];
}

export function providerAvailability(info: Pick<ProviderInfo, 'availability'>): ProviderAvailability {
  return info.availability ?? 'available';
}

/** Model pickers and automatic failover use only usable providers. */
export const isProviderUsable = providerIsUsable;

const PLAN_DETAIL =
  'Your key was accepted, but Provider API access is not included in this plan. Add credits or upgrade to GOAT.';
const INVALID_DETAIL = 'The provider rejected this key. Reconnect with a new key.';
const NETWORK_DETAIL = 'The provider could not be reached. Retest when the network is back.';
const RATE_LIMIT_DETAIL = 'The provider is rate limiting this account. Retest later.';
const SERVICE_DETAIL = 'The provider could not serve the test request. Retest later.';

/**
 * Turn the persisted non-secret availability into one quiet status line.
 * The backend's typed reason selects our own static copy; no provider response
 * body is ever rendered.
 */
export function describeProviderStatus(
  provider: string,
  info: Pick<
    ProviderInfo,
    'has_key' | 'availability' | 'availability_reason' | 'model' | 'name'
  > | null | undefined,
): ProviderStatus {
  if (!info || !info.has_key) {
    return {
      kind: 'not_connected',
      label: 'Not connected',
      detail: 'Connect this provider to use its models in Aleph.',
      tone: 'neutral',
      canRetest: false,
      actions: [],
    };
  }

  const availability = providerAvailability(info);
  if (availability === 'available') {
    return {
      kind: 'available',
      label: 'Connected',
      detail: info.model ? `Selected model: ${info.model}` : 'Ready for model selection.',
      tone: 'success',
      canRetest: true,
      actions: [],
    };
  }

  if (availability === 'models_unavailable') {
    const planBlocked = provider === 'commandcode' && info.availability_reason === 'plan_upgrade_required';
    return {
      kind: 'models_unavailable',
      label: planBlocked ? 'Connected · Models unavailable' : 'Key saved · Models unavailable',
      detail: planBlocked ? PLAN_DETAIL : 'This account cannot call the provider API right now.',
      tone: 'warning',
      canRetest: true,
      actions: planBlocked
        ? [
            { label: 'Open billing', href: COMMAND_CODE_BILLING_URL },
            { label: 'Open API keys', href: COMMAND_CODE_KEYS_URL },
          ]
        : [],
    };
  }

  if (availability === 'invalid_credential') {
    return {
      kind: 'invalid_credential',
      label: 'Key rejected',
      detail: INVALID_DETAIL,
      tone: 'danger',
      canRetest: true,
      actions: [],
    };
  }

  return {
    kind: 'network_unavailable',
    label: 'Key saved · Network unavailable',
    detail:
      info.availability_reason === 'rate_limited'
        ? RATE_LIMIT_DETAIL
        : info.availability_reason === 'service_unavailable'
          ? SERVICE_DETAIL
          : NETWORK_DETAIL,
    tone: 'warning',
    canRetest: true,
    actions: [],
  };
}
