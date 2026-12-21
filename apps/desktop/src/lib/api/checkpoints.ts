import { invoke } from '../transport';

export interface ThreadCheckpoint {
  id: string;
  thread_id: string;
  project_dir: string;
  worktree: string | null;
  branch: string | null;
  head: string;
  snapshot_ref: string;
  label: string;
  session_id: string | null;
  changed_files: number;
  created_at_ms: number;
}

export interface CheckpointRestoreResult {
  restored: number;
  removed: number;
  pre_restore_checkpoint_id: string;
  head: string;
}

export interface CheckpointDiffFile {
  path: string;
  status: string;
  additions: number;
  deletions: number;
  binary: boolean;
}

export interface CheckpointDiff {
  checkpoint_id: string;
  files: CheckpointDiffFile[];
  additions: number;
  deletions: number;
}

export interface CreateCheckpointOptions {
  threadId: string;
  projectDir: string;
  worktree?: string | null;
  sessionId?: string | null;
  label?: string;
}

/** A predictable label when the user does not type one. */
export function defaultCheckpointLabel(date = new Date()): string {
  return `Checkpoint ${date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}`;
}

export async function harnessCheckpointCreate(
  opts: CreateCheckpointOptions,
): Promise<ThreadCheckpoint> {
  return invoke<ThreadCheckpoint>('harness_checkpoint_create', {
    threadId: opts.threadId,
    projectDir: opts.projectDir,
    worktree: opts.worktree ?? null,
    sessionId: opts.sessionId ?? null,
    label: opts.label?.trim() ? opts.label.trim() : null,
  });
}

export async function harnessCheckpointList(threadId: string): Promise<ThreadCheckpoint[]> {
  return invoke<ThreadCheckpoint[]>('harness_checkpoint_list', { threadId });
}

export async function harnessCheckpointDiff(checkpointId: string): Promise<CheckpointDiff> {
  return invoke<CheckpointDiff>('harness_checkpoint_diff', { checkpointId });
}

export async function harnessCheckpointRestore(
  checkpointId: string,
): Promise<CheckpointRestoreResult> {
  return invoke<CheckpointRestoreResult>('harness_checkpoint_restore', { checkpointId });
}

export async function harnessCheckpointDelete(checkpointId: string): Promise<void> {
  return invoke<void>('harness_checkpoint_delete', { checkpointId });
}
