/**
 * First-run onboarding state.
 *
 * The flow is three steps (welcome -> connect -> first bot) and it is
 * skippable. Completion is remembered in localStorage so the window opens on
 * the crew itself after the first visit; a malformed record is treated as "not
 * seen yet" rather than crashing the boot.
 */

export const CREW_ONBOARDING_STORAGE_KEY = 'haru-crew-onboarding';

export type CrewOnboardingOutcome = 'completed' | 'skipped';

export interface CrewOnboardingRecord {
  outcome: CrewOnboardingOutcome;
  /** Epoch milliseconds, for anyone debugging the stored blob. */
  at: number;
}

/** The two storage calls this module needs; `localStorage` satisfies it. */
export interface CrewOnboardingStorage {
  getItem: (key: string) => string | null;
  setItem: (key: string, value: string) => void;
  removeItem?: (key: string) => void;
}

function defaultStorage(): CrewOnboardingStorage | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
}

export function readOnboardingRecord(
  storage: CrewOnboardingStorage | null = defaultStorage(),
): CrewOnboardingRecord | null {
  if (!storage) return null;
  try {
    const raw = storage.getItem(CREW_ONBOARDING_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<CrewOnboardingRecord> | null;
    if (!parsed || (parsed.outcome !== 'completed' && parsed.outcome !== 'skipped')) return null;
    return { outcome: parsed.outcome, at: typeof parsed.at === 'number' ? parsed.at : 0 };
  } catch {
    return null;
  }
}

/** True once the flow has been completed or deliberately skipped. */
export function onboardingDone(
  storage: CrewOnboardingStorage | null = defaultStorage(),
): boolean {
  return readOnboardingRecord(storage) !== null;
}

export function rememberOnboarding(
  outcome: CrewOnboardingOutcome,
  storage: CrewOnboardingStorage | null = defaultStorage(),
  now: number = Date.now(),
): CrewOnboardingRecord {
  const record: CrewOnboardingRecord = { outcome, at: now };
  try {
    storage?.setItem(CREW_ONBOARDING_STORAGE_KEY, JSON.stringify(record));
  } catch {
    // A full or unavailable store must not break the flow.
  }
  return record;
}

export function forgetOnboarding(
  storage: CrewOnboardingStorage | null = defaultStorage(),
): void {
  try {
    storage?.removeItem?.(CREW_ONBOARDING_STORAGE_KEY);
  } catch {
    // Nothing to do.
  }
}

/** Clamp a step index into `[0, count)`; an empty flow is step 0. */
export function clampStep(index: number, count: number): number {
  if (count <= 0) return 0;
  if (!Number.isFinite(index)) return 0;
  return Math.min(count - 1, Math.max(0, Math.round(index)));
}

/** Index after a back/next move, clamped to the flow. */
export function moveStep(index: number, direction: -1 | 1, count: number): number {
  return clampStep(index + direction, count);
}
