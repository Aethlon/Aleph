import { invoke } from '../transport';

/**
 * Unified provider account linking.
 *
 * The backend owns the flow state machine and the provider driver. The client
 * only renders `ProviderAuthState` and posts responses; credential values and
 * device codes are never stored in this module.
 */

export type ProviderAuthPhase =
  | 'idle'
  | 'starting'
  | 'waiting'
  | 'verifying'
  | 'succeeded'
  | 'failed'
  | 'cancelled';

export type ProviderAuthMethodKind = 'api_key' | 'oauth' | 'device' | 'external';

export interface AuthField {
  name: string;
  label: string;
  secret: boolean;
}

export interface ProviderAuthMethod {
  id: string;
  name: string;
  description: string;
  kind: ProviderAuthMethodKind;
  fields: AuthField[];
  can_remove: boolean;
  account_email: string | null;
  help_url?: string | null;
}

export type ProviderAuthInteraction =
  | { type: 'browser'; id: string; url: string; accepts_callback: boolean }
  | { type: 'device_code'; id: string; url: string; user_code: string }
  | { type: 'credentials'; id: string; fields: AuthField[] }
  | { type: 'terminal'; id: string; output: string };

export interface ProviderAuthState {
  instance_id: string;
  phase: ProviderAuthPhase;
  flow_id: string | null;
  authorization_url: string | null;
  message: string | null;
  methods: ProviderAuthMethod[];
  interaction: ProviderAuthInteraction | null;
  account: string | null;
}

export type ProviderAuthResponse =
  | { type: 'browser'; accept: boolean }
  | { type: 'credentials'; values: Record<string, string> }
  | { type: 'terminal'; data: string };

export function providerAuthStatus(provider: string): Promise<ProviderAuthState> {
  return invoke<ProviderAuthState>('provider_auth_status', { provider });
}

export function providerAuthStart(
  provider: string,
  methodId?: string,
): Promise<ProviderAuthState> {
  return invoke<ProviderAuthState>('provider_auth_start', {
    provider,
    methodId: methodId ?? null,
  });
}

export function providerAuthPoll(
  provider: string,
  flowId: string,
): Promise<ProviderAuthState> {
  return invoke<ProviderAuthState>('provider_auth_poll', { provider, flowId });
}

export function providerAuthRespond(
  provider: string,
  flowId: string,
  interactionId: string,
  response: ProviderAuthResponse,
): Promise<ProviderAuthState> {
  return invoke<ProviderAuthState>('provider_auth_respond', {
    provider,
    flowId,
    interactionId,
    response,
  });
}

export function providerAuthCancel(
  provider: string,
  flowId: string,
): Promise<ProviderAuthState> {
  return invoke<ProviderAuthState>('provider_auth_cancel', { provider, flowId });
}

export function providerAuthLogout(provider: string): Promise<ProviderAuthState> {
  return invoke<ProviderAuthState>('provider_auth_logout', { provider });
}
