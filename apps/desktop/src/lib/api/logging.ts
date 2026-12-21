import { invoke } from '../transport';

export async function getRecentLogs(lines?: number): Promise<string[]> {
  return (await invoke<string[] | null>('get_recent_logs', { lines })) ?? [];
}

export async function cleanupOldLogs(): Promise<number> {
  return invoke<number>('cleanup_old_logs');
}

export interface FrontendErrorPayload {
  message: string;
  stack?: string | null;
  url?: string | null;
  line?: number | null;
  col?: number | null;
  kind: 'error' | 'unhandledrejection';
  extra?: unknown;
}

export async function logFrontendError(error: FrontendErrorPayload): Promise<void> {
  return invoke('log_frontend_error', { error });
}

export async function getFrontendErrors(): Promise<string[]> {
  return (await invoke<string[] | null>('get_frontend_errors')) ?? [];
}

export async function clearFrontendErrors(): Promise<void> {
  return invoke('clear_frontend_errors');
}

export interface LogPathInfo {
  file: string;
  dir: string;
}

export async function getLogFilePath(): Promise<LogPathInfo> {
  return invoke<LogPathInfo>('get_log_file_path');
}

export const getRecentLogsPassthrough = getRecentLogs;
