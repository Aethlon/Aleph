import { invoke } from '@tauri-apps/api/core';

/**
 * Backend-owned setup state.
 *
 * One record decides whether first-run setup is done, so the agent window and
 * the IDE cannot disagree. Each step is written as it is settled, which makes
 * the flow resumable after a crash or restart. Keep `.catch()` on every write:
 * setup must never block the app when the backend is unavailable.
 */

export type SetupStepStatus = 'pending' | 'done' | 'skipped';

export interface SetupState {
  version: number;
  steps: Record<string, SetupStepStatus>;
  completed_at_ms: number | null;
}

export const SETUP_STEPS = {
  provider: 'provider',
  capabilities: 'capabilities',
  workspace: 'workspace',
  appearance: 'appearance',
  crew: 'crew',
  subAgents: 'sub_agents',
} as const;

export function setupStepSettled(
  state: SetupState | null | undefined,
  step: string,
): boolean {
  const status = state?.steps?.[step];
  return status === 'done' || status === 'skipped';
}

export function setupIsComplete(state: SetupState | null | undefined): boolean {
  return state?.completed_at_ms != null;
}

/**
 * Tolerates a test environment with no Tauri backend: the call rejects and
 * callers catch, instead of throwing synchronously from `invoke`.
 */
function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return Promise.resolve(invoke<T>(command, args));
  } catch (error) {
    return Promise.reject(error);
  }
}

export function setupStateGet(): Promise<SetupState> {
  return call<SetupState>('setup_state_get');
}

export function setupStepSet(
  step: string,
  status: Exclude<SetupStepStatus, 'pending'>,
): Promise<SetupState> {
  return call<SetupState>('setup_step_set', { step, status });
}

export function setupComplete(): Promise<SetupState> {
  return call<SetupState>('setup_complete');
}

export function setupReset(): Promise<SetupState> {
  return call<SetupState>('setup_reset');
}
