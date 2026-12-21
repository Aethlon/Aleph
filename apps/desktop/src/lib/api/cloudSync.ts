import { invoke } from '../transport';

export interface CloudSyncStatus {
  linked: boolean;
  endpoint: string;
  deviceId: string | null;
  cursor: string | null;
  lastSyncMs: number | null;
  lastError: string | null;
  pendingEntities: number;
  schemaVersion: number;
}

export interface CloudSyncResult {
  ok: boolean;
  cursor: string | null;
  pushedEntities: number;
  pulledEntities: number;
  status: CloudSyncStatus;
  response: unknown;
}

export function cloudSyncStatus(): Promise<CloudSyncStatus> {
  return invoke<CloudSyncStatus>('cloud_sync_status_cmd');
}

export function cloudSyncPush(): Promise<CloudSyncResult> {
  return invoke<CloudSyncResult>('cloud_sync_push');
}

export function cloudSyncPull(): Promise<CloudSyncResult> {
  return invoke<CloudSyncResult>('cloud_sync_pull');
}

export function cloudSyncSnapshot(): Promise<Record<string, unknown>> {
  return invoke<Record<string, unknown>>('cloud_sync_snapshot');
}
