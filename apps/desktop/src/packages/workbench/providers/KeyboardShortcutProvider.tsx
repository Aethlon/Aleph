import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';

/**
 * Declarative keyboard shortcuts for a shell.
 *
 * It is a registration surface, not a replacement for a shell's existing
 * handler: the IDE's precedence chain stays in `AppShell`. This provider is the
 * shared contract a surface can use for its own bindings (and a future ADE
 * equivalent): parse a chord once, match it against the event, and run the
 * first registered handler whose `when` allows it.
 */

export interface ParsedChord {
  ctrl: boolean;
  meta: boolean;
  shift: boolean;
  alt: boolean;
  key: string;
}

const MODIFIERS = new Set(['ctrl', 'control', 'cmd', 'meta', 'shift', 'alt', 'option', 'mod', 'win']);

function normalizeKey(key: string): string {
  const value = key.trim().toLowerCase();
  if (value === 'esc') return 'escape';
  if (value === ' ' || value === 'space') return ' ';
  return value;
}

/** `ctrl+shift+p` / `mod+k` / `escape` -> a structured chord. */
export function parseChord(chord: string): ParsedChord {
  const parts = chord
    .split('+')
    .map((part) => part.trim().toLowerCase())
    .filter(Boolean);
  const parsed: ParsedChord = { ctrl: false, meta: false, shift: false, alt: false, key: '' };
  for (const part of parts) {
    if (!MODIFIERS.has(part)) {
      parsed.key = normalizeKey(part);
      continue;
    }
    if (part === 'ctrl' || part === 'control') parsed.ctrl = true;
    else if (part === 'cmd' || part === 'meta' || part === 'win') parsed.meta = true;
    else if (part === 'shift') parsed.shift = true;
    else if (part === 'alt' || part === 'option') parsed.alt = true;
    else if (part === 'mod') {
      // `mod` is the platform's primary modifier: cmd on macOS, ctrl elsewhere.
      const isMac = typeof navigator !== 'undefined' && /mac|iphone|ipad/i.test(navigator.platform);
      if (isMac) parsed.meta = true;
      else parsed.ctrl = true;
    }
  }
  return parsed;
}

function eventKey(event: KeyboardEvent): string {
  if (event.key === ' ') return ' ';
  return normalizeKey(event.key || '');
}

function eventCodeKey(event: KeyboardEvent): string {
  // Fallback for layouts where `event.key` is not the Latin glyph: "KeyP" -> p.
  return event.code
    .toLowerCase()
    .replace(/^key/, '')
    .replace(/^digit/, '');
}

/** Exact modifier match plus key (or physical code) match. */
export function chordMatches(event: KeyboardEvent, chord: ParsedChord): boolean {
  if (event.ctrlKey !== chord.ctrl) return false;
  if (event.metaKey !== chord.meta) return false;
  if (event.shiftKey !== chord.shift) return false;
  if (event.altKey !== chord.alt) return false;
  if (!chord.key) return false;
  const key = eventKey(event);
  return key === chord.key || eventCodeKey(event) === chord.key;
}

export function isEditableTarget(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null;
  if (!element) return false;
  const tag = element.tagName?.toLowerCase();
  return tag === 'input' || tag === 'textarea' || tag === 'select' || element.isContentEditable === true;
}

export interface KeyboardShortcut {
  id: string;
  /** Chord string, e.g. `ctrl+shift+p`. */
  chord: string;
  handler: (event: KeyboardEvent) => void;
  /** Only fires while this returns true. */
  when?: () => boolean;
  /** Fire even while a text field has focus. Default false. */
  allowInInput?: boolean;
  description?: string;
}

export interface KeyboardShortcutsApi {
  register: (shortcut: KeyboardShortcut) => () => void;
  shortcuts: KeyboardShortcut[];
}

const KeyboardShortcutsContext = createContext<KeyboardShortcutsApi | null>(null);

export interface KeyboardShortcutProviderProps {
  children: ReactNode;
  /** Initial bindings, registered on mount and kept in sync by id. */
  shortcuts?: KeyboardShortcut[];
  /** Capture phase, for chords that must beat a focused widget. Default true. */
  capture?: boolean;
}

export function KeyboardShortcutProvider({
  children,
  shortcuts: initial = [],
  capture = true,
}: KeyboardShortcutProviderProps) {
  const [shortcuts, setShortcuts] = useState<KeyboardShortcut[]>(initial);
  const shortcutsRef = useRef(shortcuts);
  useEffect(() => {
    shortcutsRef.current = shortcuts;
  });

  // Re-sync declarative bindings by id, preserving imperative registrations.
  useEffect(() => {
    setShortcuts((prev) => {
      const declared = new Set(initial.map((shortcut) => shortcut.id));
      const kept = prev.filter((shortcut) => !declared.has(shortcut.id));
      return [...kept, ...initial];
    });
  }, [initial]);

  const register = useCallback((shortcut: KeyboardShortcut) => {
    setShortcuts((prev) => [...prev.filter((item) => item.id !== shortcut.id), shortcut]);
    return () => setShortcuts((prev) => prev.filter((item) => item.id !== shortcut.id));
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const editable = isEditableTarget(event.target);
      const chordCache = new Map<string, ParsedChord>();
      for (const shortcut of shortcutsRef.current) {
        if (editable && !shortcut.allowInInput) continue;
        if (shortcut.when && !shortcut.when()) continue;
        let chord = chordCache.get(shortcut.chord);
        if (!chord) {
          chord = parseChord(shortcut.chord);
          chordCache.set(shortcut.chord, chord);
        }
        if (!chordMatches(event, chord)) continue;
        event.preventDefault();
        shortcut.handler(event);
        return;
      }
    };
    window.addEventListener('keydown', onKeyDown, capture);
    return () => window.removeEventListener('keydown', onKeyDown, capture);
  }, [capture]);

  const api = useMemo<KeyboardShortcutsApi>(() => ({ register, shortcuts }), [register, shortcuts]);

  return (
    <KeyboardShortcutsContext.Provider value={api}>{children}</KeyboardShortcutsContext.Provider>
  );
}

export function useKeyboardShortcuts(): KeyboardShortcutsApi {
  const api = useContext(KeyboardShortcutsContext);
  if (!api) throw new Error('useKeyboardShortcuts must be used inside <KeyboardShortcutProvider>');
  return api;
}

/** Convenience: register one shortcut for the life of a component. */
export function useKeyboardShortcut(shortcut: KeyboardShortcut): void {
  const { register } = useKeyboardShortcuts();
  const shortcutRef = useRef(shortcut);
  shortcutRef.current = shortcut;
  useEffect(
    () => register({
      ...shortcutRef.current,
      handler: (event) => shortcutRef.current.handler(event),
      when: shortcutRef.current.when ? () => shortcutRef.current.when?.() ?? true : undefined,
    }),
    // Re-register by identity only; the ref carries the latest handler.
    [register, shortcut.id, shortcut.chord],
  );
}
