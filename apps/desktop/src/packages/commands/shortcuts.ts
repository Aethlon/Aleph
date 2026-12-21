// Shortcut chord parsing and matching.
//
// One implementation for every consumer: the command registry stores chords as
// the same strings the settings store persists (`ctrl+shift+p`), and both the
// KeyboardShortcutProvider and the tests match them with `chordMatches`.

/** The subset of a keyboard event a chord needs. React and DOM events both fit. */
export interface ChordEvent {
  key: string;
  code?: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  altKey?: boolean;
}

const MODIFIER_PARTS = new Set(['ctrl', 'control', 'cmd', 'meta', 'shift', 'alt', 'win']);

/** Normalised, lower-case chord parts (`Ctrl + Shift + P` -> `ctrl+shift+p`). */
export function normalizeChord(chord: string): string {
  return chord
    .trim()
    .toLowerCase()
    .split('+')
    .map((part) => part.trim())
    .filter(Boolean)
    .join('+');
}

/**
 * True when `event` presses `chord`.
 *
 * Layout handling mirrors the shell dispatcher: `ctrl`/`cmd`/`meta` are one
 * modifier, and the key is compared against both `event.key` and the
 * letter/digit form of `event.code` so a chord still matches when the layout
 * changes what `key` reports.
 */
export function chordMatches(event: ChordEvent, chord: string): boolean {
  const normalized = normalizeChord(chord);
  if (!normalized) return false;
  const parts = normalized.split('+');
  const needCtrl = parts.includes('ctrl') || parts.includes('cmd') || parts.includes('meta');
  const needShift = parts.includes('shift');
  const needAlt = parts.includes('alt');
  const targetKey = parts.filter((part) => !MODIFIER_PARTS.has(part)).join('+');

  const hasCtrl = Boolean(event.ctrlKey || event.metaKey);
  if (hasCtrl !== needCtrl) return false;
  if (Boolean(event.shiftKey) !== needShift) return false;
  if (Boolean(event.altKey) !== needAlt) return false;

  const eventKey = event.key ? event.key.toLowerCase() : '';
  const eventCode = event.code
    ? event.code
        .toLowerCase()
        .replace(/^key/, '')
        .replace(/^digit/, '')
    : '';

  if (targetKey === '`' || targetKey === '~' || targetKey === 'backquote' || targetKey === '') {
    return eventKey === '`' || eventKey === '~' || eventCode === 'backquote' || event.code === 'Backquote';
  }
  if (targetKey === 'tab') return eventKey === 'tab' || event.code === 'Tab';
  if (targetKey === 'escape' || targetKey === 'esc') {
    return eventKey === 'escape' || event.code === 'Escape';
  }

  return eventKey === targetKey || eventCode === targetKey;
}

/**
 * Turn a key press into the same chord spelling the registry stores, or null
 * for a modifier pressed alone. Mirrors `chordMatches`: ctrl/cmd/meta are one
 * modifier and named keys are normalised the way the matcher expects.
 */
export function chordFromKeyEvent(event: ChordEvent): string | null {
  const key = event.key.toLowerCase();
  if (['control', 'shift', 'alt', 'meta'].includes(key)) return null;
  const parts: string[] = [];
  if (event.ctrlKey || event.metaKey) parts.push('ctrl');
  if (event.altKey) parts.push('alt');
  if (event.shiftKey) parts.push('shift');
  const named: Record<string, string> = {
    ' ': 'space',
    arrowup: 'up',
    arrowdown: 'down',
    arrowleft: 'left',
    arrowright: 'right',
    escape: 'escape',
    enter: 'enter',
  };
  parts.push(named[key] ?? key);
  return normalizeChord(parts.join('+'));
}

/**
 * Human-readable chord (`ctrl+shift+p` -> `Ctrl Shift P`) for a `.haru-kbd` chip.
 */
export function formatChord(chord: string): string {
  if (!chord) return 'unset';
  return normalizeChord(chord)
    .split('+')
    .map((part) => {
      if (part === 'ctrl' || part === 'cmd' || part === 'meta') return 'Ctrl';
      if (part === 'shift') return 'Shift';
      if (part === 'alt') return 'Alt';
      return part.length === 1 ? part.toUpperCase() : part;
    })
    .join(' ');
}
