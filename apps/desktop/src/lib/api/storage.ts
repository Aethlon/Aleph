import { invoke } from '../transport';

export interface StorageEntry {
  id: string;
  label: string;
  bytes: number;
  path: string;
  detail: string;
}

export interface StorageReport {
  total_bytes: number;
  entries: StorageEntry[];
  log_path: string;
  app_data_path: string;
  measured_at_ms: number;
  from_cache: boolean;
}

export interface StorageCleanResult {
  freed_bytes: number;
  removed_logs: number;
  vacuumed_databases: number;
}

export async function storageReport(
  projectDirs: string[],
  refresh = false,
): Promise<StorageReport> {
  return invoke<StorageReport>('storage_report', { projectDirs, refresh });
}

export async function storageClean(
  projectDirs: string[],
  retentionDays: number,
): Promise<StorageCleanResult> {
  return invoke<StorageCleanResult>('storage_clean', { projectDirs, retentionDays });
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  const index = Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024)));
  const value = bytes / 1024 ** index;
  const shown = value >= 10 || index === 0 || Number.isInteger(value)
    ? Math.round(value)
    : value.toFixed(1);
  return `${shown} ${units[index]}`;
}
