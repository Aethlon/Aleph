import { invoke } from '../transport';

/** Default Aleph dashboard origin used when the backend does not send one. */
export const ALEPH_DASHBOARD_URL = 'https://aleph.aethlon.xyz';

/** A pending desktop-initiated device link. The code/link expire after ~10 min. */
export interface AethlonPendingLink {
  code: string;
  expires_at: string;
  link_url: string;
}

export type AethlonConnection =
  | 'disconnected'
  | 'connecting'
  | 'connected'
  | 'reconnecting'
  | (string & {});

export interface AethlonLinkStatus {
  linked: boolean;
  pending: AethlonPendingLink | null;
  device_name: string | null;
  relay_url: string | null;
  relay_device_id: string | null;
  dashboard_device_id: string | null;
  connection: AethlonConnection;
  service_registered: boolean;
  daemon_running: boolean;
  last_error: string | null;
}

type RawRecord = Record<string, unknown>;

function asRecord(value: unknown): RawRecord {
  return value && typeof value === 'object' && !Array.isArray(value) ? (value as RawRecord) : {};
}

function pickString(obj: RawRecord, keys: string[]): string | null {
  for (const key of keys) {
    const value = obj[key];
    if (typeof value === 'string' && value.trim()) return value;
    if (typeof value === 'number' && Number.isFinite(value)) return String(value);
  }
  return null;
}

function pickBool(obj: RawRecord, keys: string[], fallback = false): boolean {
  for (const key of keys) {
    const value = obj[key];
    if (typeof value === 'boolean') return value;
    if (typeof value === 'number') return value !== 0;
    if (typeof value === 'string') {
      if (value === 'true' || value === '1') return true;
      if (value === 'false' || value === '0') return false;
    }
  }
  return fallback;
}

function normalizePending(raw: unknown): AethlonPendingLink | null {
  const obj = asRecord(raw);
  const code = pickString(obj, ['code']);
  if (!code) return null;
  return {
    code,
    expires_at: pickString(obj, ['expires_at', 'expiresAt']) ?? '',
    link_url: pickString(obj, ['link_url', 'linkUrl']) ?? '',
  };
}

/** Tolerant of both snake_case (Rust) and camelCase payloads. */
export function normalizeAethlonLinkStatus(raw: unknown): AethlonLinkStatus {
  const obj = asRecord(raw);
  const pending = normalizePending(obj.pending);
  return {
    linked: pickBool(obj, ['linked']),
    pending,
    device_name: pickString(obj, ['device_name', 'deviceName']),
    relay_url: pickString(obj, ['relay_url', 'relayUrl']),
    relay_device_id: pickString(obj, ['relay_device_id', 'relayDeviceId']),
    dashboard_device_id: pickString(obj, ['dashboard_device_id', 'dashboardDeviceId']),
    connection: pickString(obj, ['connection']) ?? 'disconnected',
    service_registered: pickBool(obj, ['service_registered', 'serviceRegistered']),
    daemon_running: pickBool(obj, ['daemon_running', 'daemonRunning']),
    last_error: pickString(obj, ['last_error', 'lastError']),
  };
}

export function normalizeAethlonPendingLink(raw: unknown): AethlonPendingLink {
  const pending = normalizePending(raw);
  if (!pending) throw new Error('The linking response did not include a code.');
  return pending;
}

export function alephDashboardBase(linkUrl?: string | null): string {
  if (linkUrl) {
    try {
      const parsed = new URL(linkUrl);
      if (parsed.protocol === 'https:' || parsed.protocol === 'http:') return parsed.origin;
    } catch {
      /* fall back to the production dashboard origin */
    }
  }
  return ALEPH_DASHBOARD_URL;
}

export function alephDashboardDevicesUrl(linkUrl?: string | null): string {
  return `${alephDashboardBase(linkUrl).replace(/\/+$/, '')}/dashboard/devices`;
}

/** Create a one-time linking code and dashboard URL on this device. */
export async function aethlonLinkBegin(deviceName: string): Promise<AethlonPendingLink> {
  const raw = await invoke<unknown>('aethlon_link_begin', { deviceName });
  return normalizeAethlonPendingLink(raw);
}

/** Poll the dashboard for approval. Call every ~2 s while a link is pending. */
export async function aethlonLinkPoll(): Promise<AethlonLinkStatus> {
  const raw = await invoke<unknown>('aethlon_link_poll');
  return normalizeAethlonLinkStatus(raw);
}

/** Read the current linked/pending/connector state without polling. */
export async function aethlonLinkStatus(): Promise<AethlonLinkStatus> {
  const raw = await invoke<unknown>('aethlon_link_status');
  return normalizeAethlonLinkStatus(raw);
}

/** Discard the pending linking code (does not unlink an already-linked device). */
export async function aethlonLinkCancel(): Promise<void> {
  await invoke<void>('aethlon_link_cancel');
}

/** Stop the connector and delete the stored Aleph link credentials. */
export async function aethlonUnlink(): Promise<void> {
  await invoke<void>('aethlon_unlink');
}
