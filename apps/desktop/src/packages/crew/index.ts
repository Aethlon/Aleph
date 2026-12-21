/**
 * Crew package entry.
 *
 * The Crew window (`src/crew-window/boot.tsx`) and the Settings section both
 * import from here; nothing outside the package reaches into its files.
 */

export { CrewWindow } from './CrewWindow';
export { CrewView } from './CrewView';
export { CrewSettingsForm } from './CrewSettingsForm';
export * from './client';
export * from './config';
export * from './local';
export * from './types';
export {
  CREW_MEMBERS,
  memberById,
  memberForAgent,
  prefersReducedMotion,
  type CrewMember,
  type CrewMemberId,
} from './members';
export {
  CREW_ONBOARDING_STORAGE_KEY,
  clampStep,
  forgetOnboarding,
  moveStep,
  onboardingDone,
  readOnboardingRecord,
  rememberOnboarding,
  type CrewOnboardingOutcome,
  type CrewOnboardingRecord,
} from './onboarding';
export { formatClock, formatRelative, formatTimestamp, statusTone } from './format';
export {
  LOCAL_TASK_POLL_MS,
  useCrewAgents,
  useCrewEvents,
  useCrewSettings,
  useCrewTasks,
  useCrewTriggers,
  useLocalCrewAgents,
  useLocalCrewTasks,
  useNow,
} from './useCrew';
