import { invoke } from '../transport';

// The `retrieve_context` / `plan_task` payloads are backend structs with no
// TypeScript mirror, so they cross the bridge as untyped JSON.
export async function retrieveContext(
  dir: string,
  query: string,
  activeFile?: string,
  openFiles?: string[],
  recentCommands?: string[],
): Promise<unknown> {
  return invoke('retrieve_context', { dir, query, activeFile, openFiles, recentCommands });
}

export async function planTask(context: unknown): Promise<unknown> {
  return invoke('plan_task', { context });
}

export async function executeStep(
  sandboxRoot: string,
  step: unknown,
  patchContent?: string,
  customCommand?: string,
  startLine?: number,
  endLine?: number,
): Promise<{ success: boolean; output: string; error?: string }> {
  return invoke('execute_step', { sandboxRoot, step, patchContent, customCommand, startLine, endLine });
}

export async function runOrchestratedPlan(
  sandboxRoot: string,
  plan: unknown,
  patchContent?: string,
  customCommand?: string,
): Promise<number> {
  return invoke<number>('run_orchestrated_plan', { sandboxRoot, plan, patchContent, customCommand });
}

export async function generateRepoContext(dir: string): Promise<string> {
  return invoke<string>('generate_repo_context', { dir });
}

export async function runCommandBackground(
  dir: string,
  command: string,
  msgId: number,
  sshHostId?: string,
  allowDangerous?: boolean,
  sandboxMode?: boolean,
): Promise<void> {
  return invoke('run_command_background', { dir, command, msgId, sshHostId, allowDangerous, sandboxMode });
}
