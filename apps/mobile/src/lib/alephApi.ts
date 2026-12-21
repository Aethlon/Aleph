import { ALEPH_DASHBOARD_URL } from './alephConfig';

const REQUEST_TIMEOUT_MS = 20_000;

export class AlephApiError extends Error {
  readonly status: number;
  readonly code?: string;

  constructor(status: number, message: string, code?: string) {
    super(message);
    this.name = 'AlephApiError';
    this.status = status;
    this.code = code;
  }
}

export interface AlephRegisteredService {
  name: string;
  protocol?: string;
  state?: string;
}

export interface AlephDevice {
  id: string;
  name: string;
  os?: string | null;
  arch?: string | null;
  connector_version?: string | null;
  service_name?: string;
  state: string;
  online: boolean;
  last_seen_at?: string | null;
  created_at?: string;
  updated_at?: string;
  revoked_at?: string | null;
  connected_at?: string | null;
  registered_services?: AlephRegisteredService[];
  external_device_id?: string;
  relay_device_id?: string | null;
}

export interface AlephDevicesResponse {
  devices: AlephDevice[];
  relayOk?: boolean;
  relayError?: string | null;
}

export interface AlephConnectResponse {
  ok?: boolean;
  access_url: string;
  tunnel_id?: string;
  session_id?: string;
  expires_at?: string | null;
}

export interface AlephPendingLink {
  code: string;
  device_id: string;
  device_name: string;
  os?: string | null;
  arch?: string | null;
  connector_version?: string | null;
  expires_at: string;
  expires_in_seconds: number;
}

export interface AlephApproveLinkResponse {
  ok?: boolean;
  device?: AlephDevice;
}

async function dashboardRequest<T>(
  accessToken: string,
  path: string,
  init: RequestInit = {},
): Promise<T> {
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), REQUEST_TIMEOUT_MS);
  try {
    const res = await fetch(`${ALEPH_DASHBOARD_URL}${path}`, {
      ...init,
      signal: controller.signal,
      headers: {
        Authorization: `Bearer ${accessToken}`,
        ...(init.body ? { 'Content-Type': 'application/json' } : {}),
        ...(init.headers || {}),
      },
    });
    const text = await res.text();
    let payload: unknown = null;
    if (text) {
      try {
        payload = JSON.parse(text);
      } catch {
        payload = text;
      }
    }
    if (!res.ok) {
      const obj =
        payload && typeof payload === 'object'
          ? (payload as { error?: unknown; code?: unknown; message?: unknown })
          : null;
      const message =
        (typeof obj?.error === 'string' && obj.error) ||
        (typeof obj?.message === 'string' && obj.message) ||
        (typeof payload === 'string' && payload) ||
        `Aleph dashboard request failed (${res.status}).`;
      const code = typeof obj?.code === 'string' ? obj.code : undefined;
      throw new AlephApiError(res.status, message, code);
    }
    return payload as T;
  } catch (err) {
    if (err instanceof AlephApiError) throw err;
    if ((err as Error)?.name === 'AbortError') {
      throw new AlephApiError(0, 'Aleph dashboard request timed out.');
    }
    throw new AlephApiError(
      0,
      err instanceof Error && err.message
        ? `Cannot reach Aleph dashboard: ${err.message}`
        : 'Cannot reach Aleph dashboard.',
    );
  } finally {
    clearTimeout(timeout);
  }
}

export function listDevices(accessToken: string): Promise<AlephDevicesResponse> {
  return dashboardRequest<AlephDevicesResponse>(accessToken, '/api/devices', { method: 'GET' });
}

export function connectDeviceApi(
  accessToken: string,
  deviceId: string,
): Promise<AlephConnectResponse> {
  return dashboardRequest<AlephConnectResponse>(
    accessToken,
    `/api/devices/${encodeURIComponent(deviceId)}/connect`,
    { method: 'POST' },
  );
}

export function lookupLinkApi(
  accessToken: string,
  code: string,
): Promise<AlephPendingLink> {
  return dashboardRequest<AlephPendingLink>(accessToken, '/api/devices/link/lookup', {
    method: 'POST',
    body: JSON.stringify({ code }),
  });
}

export function approveLinkApi(
  accessToken: string,
  code: string,
): Promise<AlephApproveLinkResponse> {
  return dashboardRequest<AlephApproveLinkResponse>(accessToken, '/api/devices/link/approve', {
    method: 'POST',
    body: JSON.stringify({ code }),
  });
}

export function denyLinkApi(
  accessToken: string,
  code: string,
): Promise<{ ok?: boolean; status?: string }> {
  return dashboardRequest<{ ok?: boolean; status?: string }>(
    accessToken,
    '/api/devices/link/deny',
    {
      method: 'POST',
      body: JSON.stringify({ code }),
    },
  );
}
