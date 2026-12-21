import { describe, expect, it } from 'vitest';
import {
  CREW_ONBOARDING_STORAGE_KEY,
  clampStep,
  forgetOnboarding,
  moveStep,
  onboardingDone,
  readOnboardingRecord,
  rememberOnboarding,
  type CrewOnboardingStorage,
} from '../onboarding';

function memoryStorage(): CrewOnboardingStorage & { data: Map<string, string> } {
  const data = new Map<string, string>();
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => {
      data.set(key, value);
    },
    removeItem: (key) => {
      data.delete(key);
    },
  };
}

describe('onboarding memory', () => {
  it('starts not seen and remembers a completed flow', () => {
    const storage = memoryStorage();
    expect(onboardingDone(storage)).toBe(false);
    const record = rememberOnboarding('completed', storage, 1234);
    expect(record).toEqual({ outcome: 'completed', at: 1234 });
    expect(onboardingDone(storage)).toBe(true);
    expect(readOnboardingRecord(storage)?.outcome).toBe('completed');
    expect(storage.data.has(CREW_ONBOARDING_STORAGE_KEY)).toBe(true);
  });

  it('treats a skip as done too', () => {
    const storage = memoryStorage();
    rememberOnboarding('skipped', storage);
    expect(onboardingDone(storage)).toBe(true);
    expect(readOnboardingRecord(storage)?.outcome).toBe('skipped');
  });

  it('ignores a malformed or unknown record instead of crashing', () => {
    const storage = memoryStorage();
    storage.data.set(CREW_ONBOARDING_STORAGE_KEY, '{ not json');
    expect(readOnboardingRecord(storage)).toBeNull();
    storage.data.set(CREW_ONBOARDING_STORAGE_KEY, JSON.stringify({ outcome: 'maybe' }));
    expect(onboardingDone(storage)).toBe(false);
  });

  it('can be forgotten (the dev/reset path)', () => {
    const storage = memoryStorage();
    rememberOnboarding('completed', storage);
    forgetOnboarding(storage);
    expect(onboardingDone(storage)).toBe(false);
  });

  it('survives a storage that throws', () => {
    const hostile: CrewOnboardingStorage = {
      getItem: () => {
        throw new Error('denied');
      },
      setItem: () => {
        throw new Error('quota');
      },
      removeItem: () => {
        throw new Error('denied');
      },
    };
    expect(readOnboardingRecord(hostile)).toBeNull();
    expect(() => rememberOnboarding('skipped', hostile)).not.toThrow();
    expect(() => forgetOnboarding(hostile)).not.toThrow();
  });
});

describe('onboarding steps', () => {
  it('clamps and moves within the flow', () => {
    expect(clampStep(-3, 3)).toBe(0);
    expect(clampStep(1.4, 3)).toBe(1);
    expect(clampStep(99, 3)).toBe(2);
    expect(clampStep(Number.NaN, 3)).toBe(0);
    expect(clampStep(0, 0)).toBe(0);
    expect(moveStep(0, -1, 3)).toBe(0);
    expect(moveStep(0, 1, 3)).toBe(1);
    expect(moveStep(2, 1, 3)).toBe(2);
  });
});
