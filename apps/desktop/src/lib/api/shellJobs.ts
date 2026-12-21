import { invoke } from '../transport';

/** A guarded background shell job (see backend/src/background/shell.rs). */
export type ShellJobStatus = 'running' | 'completed' | 'failed' | 'timed_out' | 'cancelled';

export interface ShellJob {
  job_id: string;
  command: string;
  pid: number;
  log_path: string;
  status: ShellJobStatus;
  approval: 'auto' | 'confirmed' | 'blocked';
  timeout_secs: number;
  started_at: number;
  ended_at?: number | null;
  exit_code?: number | null;
  /** Harness session that started the job; absent for terminal-started jobs. */
  owner_session?: string | null;
}

export function shellJobList(): Promise<ShellJob[]> {
  return invoke<ShellJob[]>('shell_job_list');
}

export function shellJobStatus(jobId: string): Promise<ShellJob | null> {
  return invoke<ShellJob | null>('shell_job_status', { jobId });
}

export function shellJobCancel(jobId: string): Promise<ShellJob> {
  return invoke<ShellJob>('shell_job_cancel', { jobId });
}
