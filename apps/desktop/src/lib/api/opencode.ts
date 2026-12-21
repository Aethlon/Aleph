import { invoke } from '../transport';

export interface OpenCodeDeviceStart {
  flow_id: string;
  user_code: string;
  verification_url: string;
  interval: number;
  expires_in: number;
}

export interface OpenCodeAccount {
  connected: boolean;
  email: string | null;
  org_name: string | null;
  expires_at: number | null;
}

export interface OpenCodeDevicePoll {
  status: 'pending' | 'connected' | 'expired' | 'error';
  account: OpenCodeAccount | null;
  error: string | null;
}

export function openCodeAuthStart(): Promise<OpenCodeDeviceStart> {
  return invoke<OpenCodeDeviceStart>('opencode_auth_start');
}

export function openCodeAuthPoll(flowId: string): Promise<OpenCodeDevicePoll> {
  return invoke<OpenCodeDevicePoll>('opencode_auth_poll', { flowId });
}

export function openCodeAuthStatus(): Promise<OpenCodeAccount> {
  return invoke<OpenCodeAccount>('opencode_auth_status');
}

export interface OpenCodeUsageWindow {
  id: string;
  label: string;
  percent: number;
  limited: boolean;
  resets_at_ms: number | null;
}

export interface OpenCodeUsageLimits {
  available: boolean;
  source: string | null;
  windows: OpenCodeUsageWindow[];
  error: string | null;
}

export function openCodeUsageLimits(): Promise<OpenCodeUsageLimits> {
  return invoke<OpenCodeUsageLimits>('opencode_usage_limits');
}

export function openCodeAuthLogout(): Promise<void> {
  return invoke<void>('opencode_auth_logout');
}
