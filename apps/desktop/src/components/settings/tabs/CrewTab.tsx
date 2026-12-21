/**
 * Settings > Crew: the HARU server address and bearer token used by the Crew
 * window, plus the Bug Hunter crew member toggle. The server form is the same
 * component the Crew window shows when it is not configured yet, so both
 * places behave identically.
 */

import { useCallback, useEffect, useState } from 'react';
import { Section, SettingRow, Switch } from '../../../packages/settings/shared';
import { CrewSettingsForm } from '../../../packages/crew/CrewSettingsForm';
import {
  bugHunterSetEnabled,
  bugHunterState,
  type BugHunterState,
} from '../../../lib/api/bugHunter';

export default function CrewTab() {
  const [hunter, setHunter] = useState<BugHunterState | null>(null);
  const [hunterBusy, setHunterBusy] = useState(false);
  const [hunterError, setHunterError] = useState<string | null>(null);
  const [hunterUnavailable, setHunterUnavailable] = useState(false);

  const loadHunter = useCallback(async () => {
    try {
      const state = await bugHunterState();
      setHunter(state && typeof state === 'object' ? state : null);
      setHunterUnavailable(!state || typeof state !== 'object');
      setHunterError(null);
    } catch {
      setHunter(null);
      setHunterUnavailable(true);
    }
  }, []);

  useEffect(() => {
    void loadHunter();
  }, [loadHunter]);

  const toggleHunter = useCallback(async () => {
    if (hunterBusy || !hunter) return;
    setHunterBusy(true);
    setHunterError(null);
    try {
      const next = await bugHunterSetEnabled(!hunter.enabled);
      setHunter(next && typeof next === 'object' ? next : { ...hunter, enabled: !hunter.enabled });
      window.dispatchEvent(new Event('haru:bots-changed'));
    } catch (cause) {
      setHunterError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setHunterBusy(false);
    }
  }, [hunter, hunterBusy]);

  return (
    <div style={{ paddingBottom: 24 }}>
      <Section title="Bug Hunter">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <SettingRow
            label="Enable Bug Hunter crew member"
            hint="Adds Bug Hunter to your Crew roster and turns on the background watcher for repeated loops, recovery failures, tool failures and provider error storms. Findings appear on Home."
          >
            {hunter ? (
              <Switch
                on={hunter.enabled}
                label="Enable Bug Hunter crew member"
                onToggle={() => void toggleHunter()}
              />
            ) : (
              <span
                style={{
                  color: 'var(--text-dim)',
                  fontFamily: 'var(--font-sans)',
                  fontSize: 'var(--font-2xs)',
                }}
              >
                {hunterUnavailable ? 'Unavailable' : 'Checking…'}
              </span>
            )}
          </SettingRow>
          {hunter && (
            <p
              style={{
                margin: 0,
                color: 'var(--text-dim)',
                fontFamily: 'var(--font-sans)',
                fontSize: 'var(--font-2xs)',
                lineHeight: 1.5,
              }}
            >
              {hunter.bot_name} is a Crew member{hunter.dir ? ` scoped to ${hunter.dir}` : ''}.
              You can also turn it on or off from the Crew management panel.
            </p>
          )}
          {hunterError && (
            <p
              role="alert"
              style={{
                margin: 0,
                color: 'var(--danger)',
                fontFamily: 'var(--font-sans)',
                fontSize: 'var(--font-2xs)',
                lineHeight: 1.5,
              }}
            >
              Could not update Bug Hunter: {hunterError}
            </p>
          )}
        </div>
      </Section>
      <Section title="Aleph server">
        <CrewSettingsForm />
      </Section>
      <Section title="What uses this">
        <p
          style={{
            margin: 0,
            maxWidth: 640,
            fontFamily: 'var(--font-sans)',
            fontSize: 'var(--font-xs)',
            lineHeight: 1.55,
            color: 'var(--text-dim)',
          }}
        >
          The Crew window manages the headless bots a Aleph server runs: agent profiles,
          their task history, live events and the triggers that fire them. The address is
          saved as configuration; the token is encrypted with this app's key and stays on
          the Rust side - it is never shown in any window.
        </p>
      </Section>
    </div>
  );
}
