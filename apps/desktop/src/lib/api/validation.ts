import { invoke } from '../transport';

/** One entry of `run_workspace_validation`'s `errors` / `warnings` (both are
 *  `validator::DiagnosticError` on the Rust side). */
export interface ValidationDiagnostic {
  kind: string;
  file?: string;
  line?: number;
  col?: number;
  code?: string;
  message: string;
  source: string;
}

export async function runWorkspaceValidation(
  dir: string,
  profile: string,
): Promise<{
  success: boolean;
  errors: ValidationDiagnostic[];
  warnings: ValidationDiagnostic[];
  raw_output: string;
  profile: string;
}> {
  return invoke('run_workspace_validation', { dir, profile });
}

export async function createWorkspaceSnapshot(
  dir: string,
  label?: string,
): Promise<{ label: string; key: string; backend: string }> {
  return invoke('create_workspace_snapshot', { dir, label });
}

export async function restoreWorkspaceSnapshot(
  dir: string,
  handle: { label: string; key: string; backend: string },
): Promise<void> {
  return invoke('restore_workspace_snapshot', { dir, handle });
}

export async function dryRunPatchPreview(
  filePath: string,
  patchText: string,
): Promise<{ removals: string[]; additions: string[]; diff_preview: string; confidence: string }> {
  return invoke('dry_run_patch_preview', { filePath, patchText });
}
