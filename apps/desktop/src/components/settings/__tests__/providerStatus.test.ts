import { describe, expect, it } from 'vitest';
import {
  COMMAND_CODE_BILLING_URL,
  COMMAND_CODE_KEYS_URL,
  describeProviderStatus,
  isProviderUsable,
} from '../providerStatus';
import type { ProviderInfo } from '../../../lib/api/providers';

function info(overrides: Partial<ProviderInfo> = {}): ProviderInfo {
  return {
    provider: 'commandcode',
    name: 'Command Code',
    has_key: true,
    base_url: 'https://api.commandcode.ai/provider/v1',
    model: 'deepseek/deepseek-v4.1-flash',
    availability: 'available',
    ...overrides,
  };
}

describe('provider availability fixtures', () => {
  it('available is selectable and reports Connected', () => {
    const row = info();
    expect(isProviderUsable(row)).toBe(true);
    expect(describeProviderStatus('commandcode', row)).toMatchObject({
      kind: 'available',
      label: 'Connected',
      tone: 'success',
    });
  });

  it('plan-blocked Command Code keeps the key but is not selectable', () => {
    const row = info({
      availability: 'models_unavailable',
      availability_reason: 'plan_upgrade_required',
    });
    expect(isProviderUsable(row)).toBe(false);
    const status = describeProviderStatus('commandcode', row);
    expect(status.label).toBe('Connected · Models unavailable');
    expect(status.detail).toContain('Add credits or upgrade to GOAT');
    expect(status.canRetest).toBe(true);
    expect(status.actions).toEqual([
      { label: 'Open billing', href: COMMAND_CODE_BILLING_URL },
      { label: 'Open API keys', href: COMMAND_CODE_KEYS_URL },
    ]);
  });

  it('invalid credential stays distinct and is not selectable', () => {
    const row = info({
      availability: 'invalid_credential',
      availability_reason: 'credential_rejected',
    });
    expect(isProviderUsable(row)).toBe(false);
    const status = describeProviderStatus('commandcode', row);
    expect(status.kind).toBe('invalid_credential');
    expect(status.label).toBe('Key rejected');
    expect(status.detail).not.toContain('Add credits');
  });

  it('network failure stays distinct and is not selectable', () => {
    const row = info({
      availability: 'network_unavailable',
      availability_reason: 'network_error',
    });
    expect(isProviderUsable(row)).toBe(false);
    expect(describeProviderStatus('commandcode', row)).toMatchObject({
      kind: 'network_unavailable',
      label: 'Key saved · Network unavailable',
    });
  });

  it('a disconnected row is not selectable', () => {
    const row = info({ has_key: false });
    expect(isProviderUsable(row)).toBe(false);
    expect(describeProviderStatus('commandcode', row).kind).toBe('not_connected');
  });
});
