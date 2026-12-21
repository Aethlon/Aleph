import { useStore } from '../../../store';
import { useAgentPrefs } from '../../../agent-window/prefs';
import {
  Section,
  SettingRow,
  NumberSlider,
  GhostButton,
  KbdList,
} from '../../../packages/settings/shared';
import { APP_ZOOM_MIN, APP_ZOOM_MAX, APP_ZOOM_RESET } from '../../../store/uiStore';
import type { KeyboardShortcuts } from '../../../store/types';
import { formatChord } from '../../../packages/commands';

/**
 * The shortcuts the app actually binds.
 *
 * Read from the persisted `shortcuts` map rather than hardcoded, because a
 * customised binding and a hardcoded list disagree silently - and a settings page
 * that quotes a key the app does not listen for is worse than one that lists
 * fewer. Only keys an AppShell keydown handler matches are listed; `newSessionTab`
 * and friends exist in the map but are bound nowhere, so advertising them here
 * was the original defect.
 */
const BOUND: { label: string; key: keyof KeyboardShortcuts }[] = [
  { label: 'Open the command palette', key: 'commandPalette' },
  { label: 'Quick open a file', key: 'quickOpen' },
  { label: 'Focus the agent input', key: 'commandDeck' },
  { label: 'Switch theme', key: 'themePicker' },
  { label: 'Toggle the terminal', key: 'toggleTerminal' },
  { label: 'Toggle the file panel', key: 'toggleLeftSidebar' },
  { label: 'Toggle the right panel', key: 'toggleRightPanel' },
  { label: 'Toggle the Git view', key: 'toggleGit' },
  { label: 'Toggle the file tree', key: 'toggleFileTree' },
  { label: 'Clear the active terminal', key: 'clearTerm' },
];

export default function GeneralTab() {
  const appZoom = useStore((s) => s.appZoom);
  const setAppZoom = useStore((s) => s.setAppZoom);
  const shortcuts = useStore((s) => s.shortcuts);
  const followUpDelivery = useAgentPrefs((s) => s.followUpDelivery);
  const setFollowUpDelivery = useAgentPrefs((s) => s.setFollowUpDelivery);

  return (
    <div style={{ color: 'var(--text-main)', fontFamily: 'var(--font-sans)' }}>
      <Section title="Window">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <SettingRow
            label="Window zoom"
            hint={`Scales the whole application, ${Math.round(APP_ZOOM_MIN * 100)}% to ${Math.round(APP_ZOOM_MAX * 100)}%. Applies immediately.`}
          >
            <NumberSlider
              ariaLabel="App zoom"
              value={appZoom}
              min={APP_ZOOM_MIN}
              max={APP_ZOOM_MAX}
              step={0.05}
              suffix="%"
              inputScale={100}
              onChange={setAppZoom}
            />
          </SettingRow>
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <GhostButton
              onClick={() => setAppZoom(APP_ZOOM_RESET)}
              title="Back to 100%"
            >
              Reset zoom
            </GhostButton>
          </div>
          <p style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: 'var(--font-sans)', lineHeight: 1.5, margin: 0 }}>
            Text size is a separate setting in Appearance; the two compose.
          </p>
        </div>
      </Section>

      <Section title="Agent">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <SettingRow
            label="Follow-up while a run is live"
            hint="Steer folds the message into the running turn; Queue runs it after the current turn settles."
          >
            <select
              aria-label="Follow-up delivery"
              value={followUpDelivery}
              onChange={(event) =>
                setFollowUpDelivery(event.target.value === 'queue' ? 'queue' : 'steer')
              }
              style={{
                height: 32,
                padding: '0 10px',
                border: '1px solid var(--border-subtle)',
                borderRadius: 8,
                background: 'var(--bg-surface)',
                color: 'var(--text-main)',
                fontFamily: 'var(--font-sans)',
                fontSize: 12.5,
              }}
            >
              <option value="steer">Steer</option>
              <option value="queue">Queue</option>
            </select>
          </SettingRow>
        </div>
      </Section>

      <Section title="Keyboard Shortcuts">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <KbdList items={BOUND.map(({ label, key }) => ({ label, keys: formatChord(shortcuts?.[key] ?? '') }))} />
          <p style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: 'var(--font-sans)', lineHeight: 1.5, margin: '2px 0 0' }}>
            Read from your Haru config. Editor keys are listed in the Editor tab.
          </p>
        </div>
      </Section>
    </div>
  );
}
