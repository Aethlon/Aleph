import { describe, expect, it } from 'vitest';
import {
  backgroundUpdateLabel,
  isBackgroundUpdate,
} from '../backgroundContinuation';

const NOTICE = `Background update from HARU: a background command you started has finished.

Background command failed
Job sh_123. Log: C:/tmp/job.log
Background command exited with code 1.

Review this update and continue the task if it changes what should happen next; otherwise reply briefly and stop.`;

describe('background continuation notices', () => {
  it('recognises the harness marker', () => {
    expect(isBackgroundUpdate(NOTICE)).toBe(true);
    expect(isBackgroundUpdate(`  ${NOTICE}`)).toBe(true);
  });

  it('does not treat normal prompts as notices', () => {
    expect(isBackgroundUpdate('hey launch the dev server please')).toBe(false);
    expect(isBackgroundUpdate('')).toBe(false);
  });

  it('lifts the notice title out of the payload', () => {
    expect(backgroundUpdateLabel(NOTICE)).toBe('Background command failed');
  });

  it('falls back when the payload has no title line', () => {
    expect(backgroundUpdateLabel('Background update from HARU:')).toMatch(/woken/);
  });
});
