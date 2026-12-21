import { describe, expect, it } from 'vitest';
import {
  SETUP_STEPS,
  setupIsComplete,
  setupStepSettled,
  type SetupState,
} from '../setupState';

const state = (
  steps: Record<string, 'pending' | 'done' | 'skipped'>,
  completed: number | null = null,
): SetupState => ({ version: 1, steps, completed_at_ms: completed });

describe('setup state', () => {
  it('treats a missing step as pending', () => {
    expect(setupStepSettled(state({}), SETUP_STEPS.provider)).toBe(false);
    expect(setupStepSettled(null, SETUP_STEPS.provider)).toBe(false);
    expect(setupStepSettled(undefined, SETUP_STEPS.provider)).toBe(false);
  });

  it('settles both done and skipped steps', () => {
    expect(
      setupStepSettled(state({ [SETUP_STEPS.provider]: 'skipped' }), SETUP_STEPS.provider),
    ).toBe(true);
    expect(
      setupStepSettled(state({ [SETUP_STEPS.capabilities]: 'done' }), SETUP_STEPS.capabilities),
    ).toBe(true);
    expect(
      setupStepSettled(state({ [SETUP_STEPS.provider]: 'pending' }), SETUP_STEPS.provider),
    ).toBe(false);
  });

  it('is complete only with a completion timestamp', () => {
    expect(setupIsComplete(state({}, null))).toBe(false);
    expect(setupIsComplete(state({}, 123))).toBe(true);
    expect(setupIsComplete(undefined)).toBe(false);
  });
});
