// Keyboard shortcuts: one editable table for every global binding.
//
// This is deliberately data-driven from `KeyboardShortcuts` rather than a set of
// bespoke rows. A shortcut that exists in the dispatcher but not here is
// undiscoverable; a row that exists here but not in the dispatcher is a lie.
// The labels below are the only copy, and the conflict check is derived from the
// live store, so changing a chord can never produce two commands on one key
// without the user seeing it.

import { useMemo, useState } from 'react';
import { useStore } from '../../../store';
import type { KeyboardShortcuts } from '../../../store/types';
import { DEFAULT_SHORTCUTS } from '../../../lib/keybindings/defaults';
import { chordFromKeyEvent, formatChord } from '../../../packages/commands';
import { Section, SettingRow, GhostButton } from '../../../packages/settings/shared';

interface BindingMeta {
  key: keyof KeyboardShortcuts;
  label: string;
  hint: string;
  group: 'navigation' | 'editing' | 'terminal';
}

const BINDINGS: BindingMeta[] = [
  { key: 'quickOpen', label: 'Quick open', hint: 'Search files, recent tabs, symbols and commands', group: 'navigation' },
  { key: 'commandPalette', label: 'Command palette', hint: 'Run any Aleph command', group: 'navigation' },
  { key: 'search', label: 'Search in files', hint: 'Open workspace search and replace', group: 'navigation' },
  { key: 'problems', label: 'Problems', hint: 'Open the diagnostics panel', group: 'navigation' },
  { key: 'settings', label: 'Settings', hint: 'Open this window', group: 'navigation' },
  { key: 'toggleFileTree', label: 'Files panel', hint: 'Show or focus the file explorer', group: 'navigation' },
  { key: 'toggleGit', label: 'Git panel', hint: 'Show or focus source control', group: 'navigation' },
  { key: 'toggleLeftSidebar', label: 'Toggle sidebar', hint: 'Collapse the activity rail and sidebar', group: 'navigation' },
  { key: 'toggleTerminal', label: 'Toggle terminal', hint: 'Show or hide the bottom dock', group: 'navigation' },
  { key: 'toggleRightPanel', label: 'Toggle right panel', hint: 'Show or hide the chat / context panel', group: 'navigation' },
  { key: 'nextTab', label: 'Next tab', hint: 'Move to the next editor tab', group: 'navigation' },
  { key: 'prevTab', label: 'Previous tab', hint: 'Move to the previous editor tab', group: 'navigation' },
  { key: 'closeTab', label: 'Close tab', hint: 'Close the active editor tab', group: 'navigation' },
  { key: 'newTab', label: 'New file', hint: 'Create an untitled file', group: 'navigation' },
  { key: 'newSessionTab', label: 'New session', hint: 'Start a new agent session', group: 'navigation' },

  { key: 'copy', label: 'Copy', hint: 'Copy the selection or terminal selection', group: 'editing' },
  { key: 'paste', label: 'Paste', hint: 'Paste into the editor or terminal', group: 'editing' },
  { key: 'selectAll', label: 'Select all', hint: 'Select the whole document or terminal buffer', group: 'editing' },
  { key: 'commandDeck', label: 'Focus agent input', hint: 'Jump to the chat composer', group: 'editing' },
  { key: 'themePicker', label: 'Theme picker', hint: 'Choose one of the 16 themes', group: 'editing' },
  { key: 'reload', label: 'Reload window', hint: 'Reload the webview', group: 'editing' },

  { key: 'listShells', label: 'List shells', hint: 'Choose a shell profile for the active terminal', group: 'terminal' },
  { key: 'clearTerm', label: 'Clear terminal', hint: 'Clear the active terminal (terminal focus only)', group: 'terminal' },
];

const GROUP_LABEL: Record<BindingMeta['group'], string> = {
  navigation: 'Navigation',
  editing: 'Editing',
  terminal: 'Terminal',
};

function Keycap({ chord }: { chord: string }) {
  return (
    <span
      style={{
        display: 'inline-flex', alignItems: 'center', gap: 3, flexWrap: 'wrap',
        padding: '2px 7px', borderRadius: 5,
        background: 'var(--bg-card)', border: '1px solid var(--border)',
        color: 'var(--text-main)', fontFamily: 'var(--font-mono)',
        fontSize: 'var(--font-3xs)', lineHeight: 1.5,
      }}
    >
      {formatChord(chord).split(' ').map((part) => (
        <kbd key={part} style={{ font: 'inherit' }}>{part}</kbd>
      ))}
    </span>
  );
}

export default function KeyboardTab() {
  const shortcuts = useStore((s) => s.shortcuts);
  const updateShortcut = useStore((s) => s.updateShortcut);
  const [query, setQuery] = useState('');
  const [recording, setRecording] = useState<keyof KeyboardShortcuts | null>(null);

  const conflicts = useMemo(() => {
    const byChord = new Map<string, Array<keyof KeyboardShortcuts>>();
    for (const [key, chord] of Object.entries(shortcuts) as Array<[keyof KeyboardShortcuts, string]>) {
      if (!chord) continue;
      const list = byChord.get(chord) ?? [];
      list.push(key);
      byChord.set(chord, list);
    }
    const out = new Map<keyof KeyboardShortcuts, string[]>();
    for (const [key, chord] of Object.entries(shortcuts) as Array<[keyof KeyboardShortcuts, string]>) {
      const peers = (byChord.get(chord) ?? []).filter((k) => k !== key);
      if (peers.length > 0) out.set(key, peers);
    }
    return out;
  }, [shortcuts]);

  const filter = query.trim().toLowerCase();
  const visible = BINDINGS.filter((b) =>
    !filter || b.label.toLowerCase().includes(filter) || b.hint.toLowerCase().includes(filter) ||
    (shortcuts[b.key] ?? '').toLowerCase().includes(filter),
  );

  return (
    <div style={{ color: 'var(--text-main)', fontFamily: 'var(--font-sans)' }}>
      <Section title="Keyboard shortcuts">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 12, maxWidth: 760 }}>
          <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search commands or keys…"
              aria-label="Search keyboard shortcuts"
              style={{
                flex: 1, minWidth: 0, padding: '7px 10px', borderRadius: 7,
                border: '1px solid var(--border)', background: 'var(--bg-base)',
                color: 'var(--text-main)', fontFamily: 'var(--font-sans)',
                fontSize: 'var(--font-xs)', outline: 'none',
              }}
            />
            <GhostButton
              onClick={() => {
                for (const b of BINDINGS) updateShortcut(b.key, DEFAULT_SHORTCUTS[b.key]);
              }}
              title="Put every shortcut back to Aleph's default"
            >
              Reset all
            </GhostButton>
          </div>
          <p style={{ margin: 0, color: 'var(--text-dim)', fontSize: 'var(--font-2xs)', lineHeight: 1.6 }}>
            Click a shortcut, then press the new chord. Esc cancels. Conflicts are shown under the row and
            the last edit wins.
          </p>

          {(['navigation', 'editing', 'terminal'] as const).map((group) => {
            const rows = visible.filter((b) => b.group === group);
            if (rows.length === 0) return null;
            return (
              <div key={group} style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                <div style={{ fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-dim)', textTransform: 'uppercase', letterSpacing: '0.08em' }}>
                  {GROUP_LABEL[group]}
                </div>
                {rows.map((b) => {
                  const chord = shortcuts[b.key] ?? '';
                  const peers = conflicts.get(b.key) ?? [];
                  return (
                    <SettingRow key={b.key} label={b.label} hint={b.hint}>
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                        <button
                          type="button"
                          onClick={() => setRecording(recording === b.key ? null : b.key)}
                          onKeyDown={(e) => {
                            if (recording !== b.key) return;
                            e.preventDefault();
                            e.stopPropagation();
                            if (e.key === 'Escape') { setRecording(null); return; }
                            const next = chordFromKeyEvent(e);
                            if (!next) return;
                            updateShortcut(b.key, next);
                            setRecording(null);
                          }}
                          aria-label={`Record shortcut for ${b.label}`}
                          style={{
                            minWidth: 150, padding: '5px 9px', borderRadius: 6,
                            border: `1px solid ${recording === b.key ? 'var(--accent)' : 'var(--border)'}`,
                            background: recording === b.key ? 'color-mix(in srgb, var(--accent) 12%, transparent)' : 'var(--bg-card)',
                            cursor: 'pointer', textAlign: 'left',
                          }}
                        >
                          {recording === b.key ? (
                            <span style={{ color: 'var(--text-dim)', fontSize: 'var(--font-2xs)' }}>Press a chord…</span>
                          ) : (
                            <Keycap chord={chord || 'unbound'} />
                          )}
                        </button>
                        <GhostButton
                          onClick={() => updateShortcut(b.key, DEFAULT_SHORTCUTS[b.key])}
                          disabled={chord === DEFAULT_SHORTCUTS[b.key]}
                          title={`Reset ${b.label} to ${DEFAULT_SHORTCUTS[b.key]}`}
                        >
                          Reset
                        </GhostButton>
                      </div>
                      {peers.length > 0 && (
                        <div style={{ marginTop: 4, color: 'var(--warning)', fontSize: 'var(--font-3xs)' }}>
                          Also used by {peers.join(', ')}.
                        </div>
                      )}
                    </SettingRow>
                  );
                })}
              </div>
            );
          })}
        </div>
      </Section>
    </div>
  );
}
