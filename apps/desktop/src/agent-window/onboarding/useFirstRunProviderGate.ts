import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useStore } from '../../store';
import { useAgentWindowStore } from '../agentStore';
import { providerList, type ProviderInfo } from '../../lib/api/providers';
import { requestSettingsTab } from '../../components/settings/settingsNav';
import {
  SETUP_STEPS,
  setupComplete,
  setupIsComplete,
  setupStateGet,
  setupStepSet,
  setupStepSettled,
} from '../../lib/setupState';
import { evoCrossProjectSharing } from '../evo/api';
import {
  hasUsableProvider,
  markFirstRunProviderDone,
  readFirstRunProviderState,
  shouldShowFirstRunProviderSetup,
} from './firstRunProvider';

export type FirstRunProviderPhase = 'checking' | 'visible' | 'hidden';
export type FirstRunOnboardingStep = 'theme' | 'model' | 'crew' | 'ready';

/**
 * Owns the one-time provider gate for the agent window.
 *
 * The window is HARU's launch surface, so the check belongs here rather than in
 * HomeView. Only a finished onboarding (`hasOnboarded === true`), a saved
 * first-run outcome, or a usable provider hides it; an unknown profile flag is
 * a brand-new install. A saved key whose plan blocks model calls is not
 * "usable". Once the screen is up it stays up until Continue or Skip.
 */
export function useFirstRunProviderGate() {
  const hasOnboarded = useStore((s) => s.profile?.hasOnboarded);
  const setProfile = useStore((s) => s.setProfile);
  const setSettingsOpen = useAgentWindowStore((s) => s.setSettingsOpen);
  const settingsOpen = useAgentWindowStore((s) => s.settingsOpen);

  const [phase, setPhase] = useState<FirstRunProviderPhase>(() => {
    if (hasOnboarded === true) return 'hidden';
    if (readFirstRunProviderState()) return 'hidden';
    return 'checking';
  });
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [loadFailed, setLoadFailed] = useState(false);
  const [checking, setChecking] = useState(phase === 'checking');
  const [sharing, setSharing] = useState(false);
  const [initialStep, setInitialStep] = useState<FirstRunOnboardingStep>('theme');
  const loadedRef = useRef(false);
  const settingsWasOpen = useRef(false);

  const refresh = useCallback(async () => {
    // Only the first read gets the "checking" treatment. Focus/re-open refreshes
    // update the status quietly instead of disabling Continue for a moment.
    if (!loadedRef.current) setChecking(true);
    try {
      const rows = await providerList();
      setProviders(rows);
      setLoadFailed(false);
      setPhase((current) => {
        // Once the first-run screen is up, keep it up until the person chooses
        // Continue or Skip. A background refresh should only make its status
        // truthful; it must not yank the surface away mid-interaction.
        if (current === 'visible') return current;
        return shouldShowFirstRunProviderSetup({
          hasOnboarded,
          providers: rows,
          state: readFirstRunProviderState(),
        })
          ? 'visible'
          : 'hidden';
      });
    } catch {
      // Keep the last known rows: a transient network/backend failure should
      // not turn a blocked provider into an empty list. A failed read is
      // unknown, not "configured", so the first-run surface stays up with
      // Retry rather than silently skipping a brand-new profile.
      setLoadFailed(true);
      setPhase((current) => (current === 'hidden' ? 'hidden' : 'visible'));
    } finally {
      loadedRef.current = true;
      setChecking(false);
    }
  }, [hasOnboarded]);

  useEffect(() => {
    if (hasOnboarded === true) {
      setPhase('hidden');
      return;
    }
    if (readFirstRunProviderState()) {
      setPhase('hidden');
      return;
    }
    void refresh();
  }, [hasOnboarded, refresh]);

  // The backend record is authoritative: a settled provider step or a completed
  // setup hides the gate even when this webview's storage was cleared. Existing
  // installs are migrated once from the legacy flags.
  useEffect(() => {
    let cancelled = false;
    void setupStateGet()
      .then((state) => {
        if (cancelled || !state) return;
        const appearanceSettled = setupStepSettled(state, SETUP_STEPS.appearance);
        const providerSettled = setupStepSettled(state, SETUP_STEPS.provider);
        const crewSettled = setupStepSettled(state, SETUP_STEPS.crew);
        const legacyProviderOnly = providerSettled && !appearanceSettled && !crewSettled;
        if (
          setupIsComplete(state) ||
          (appearanceSettled && providerSettled && crewSettled) ||
          legacyProviderOnly
        ) {
          setPhase('hidden');
          return;
        }
        setInitialStep(
          !appearanceSettled
            ? 'theme'
            : !providerSettled
              ? 'model'
              : !crewSettled
                ? 'crew'
                : 'ready',
        );
        if (hasOnboarded === true || readFirstRunProviderState() !== null) {
          void setupComplete().catch(() => {});
          setPhase('hidden');
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [hasOnboarded]);

  // The provider settings overlay is a separate surface in this window. Only a
  // close after it was actually open triggers a re-read, so mounting this hook
  // does not make a second status call.
  useEffect(() => {
    if (settingsOpen) {
      settingsWasOpen.current = true;
      return;
    }
    if (settingsWasOpen.current && phase === 'visible') {
      settingsWasOpen.current = false;
      void refresh();
    }
  }, [settingsOpen, phase, refresh]);

  // A key can be added by the CLI or another window while this one is open.
  useEffect(() => {
    if (phase !== 'visible') return;
    const onFocus = () => void refresh();
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [phase, refresh]);

  const finish = useCallback(
    (outcome: 'completed' | 'skipped') => {
      markFirstRunProviderDone(outcome);
      // Durable, resumable record first; legacy mirrors after.
      void setupStepSet(SETUP_STEPS.appearance, 'done').catch(() => {});
      void setupStepSet(
        SETUP_STEPS.provider,
        outcome === 'completed' ? 'done' : 'skipped',
      ).catch(() => {});
      void setupStepSet(SETUP_STEPS.crew, 'done').catch(() => {});
      void setupStepSet(
        SETUP_STEPS.capabilities,
        sharing ? 'done' : 'skipped',
      ).catch(() => {});
      void evoCrossProjectSharing(sharing).catch(() => {});
      void setupComplete().catch(() => {});
      setPhase('hidden');
      // First-run belongs to the product, not one window. Marking the profile
      // keeps the legacy IDE onboarding from asking for a provider again when
      // the person opens the secondary window.
      setProfile({ hasOnboarded: true });
    },
    [setProfile, sharing],
  );

  const complete = useCallback(() => {
    if (!hasUsableProvider(providers)) return;
    finish('completed');
  }, [finish, providers]);

  const skip = useCallback(() => finish('skipped'), [finish]);

  const openProviderSettings = useCallback(() => {
    requestSettingsTab('providers');
    setSettingsOpen(true);
  }, [setSettingsOpen]);

  return useMemo(
    () => ({
      phase,
      providers,
      loading: checking,
      loadFailed,
      sharing,
      setSharing,
      initialStep,
      refresh,
      complete,
      skip,
      openProviderSettings,
    }),
    [
      phase,
      providers,
      checking,
      loadFailed,
      sharing,
      initialStep,
      refresh,
      complete,
      skip,
      openProviderSettings,
    ],
  );
}
