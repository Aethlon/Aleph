// Keybindings contributed by enabled extensions, resolved against a chord.
//
// The palette and `AppShell`'s global handler both need the same chord → command
// answer, so the matching lives here rather than in either of them. It is also
// the piece most worth testing on its own: a keybinding that resolves to the
// wrong command is silent, and it fires on a keystroke.
//
// HARU's own shortcuts are a fixed set of editor actions (`AppShell`'s
// `FALLBACK_SHORTCUTS`, overridable per-user). Extension chords are resolved
// only *after* every HARU shortcut has failed to match, so an extension can add
// a chord and cannot take one over — decision 6 in `docs/EXTENSIONS.md`,
// "extensions can add, not subtract".

import type { MergedExtensions, ExtensionKeybinding } from './api';

/** A chord as written in a manifest: `ctrl+alt+r`. */
export type Chord = string;

/** The parts of a `KeyboardEvent` a chord match needs. */
export interface ChordEvent {
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  key: string;
  code: string;
}

/**
 * Modifier names a chord may use. Anything else is the trigger key.
 *
 * `win` is in this list because `AppShell`'s own `match()` excludes it from the
 * trigger key too, and both matchers run over the same keystroke in the same
 * handler. If this one read `win+k` as the trigger key "win+k" while that one
 * read it as `k`, the same chord would resolve differently depending on which
 * was asked first. It implies no modifier flag, matching `match()`.
 */
const MODIFIERS = ['ctrl', 'cmd', 'meta', 'alt', 'shift', 'win'] as const;

interface ParsedChord {
  needCtrl: boolean;
  needShift: boolean;
  needAlt: boolean;
  targetKey: string;
}

/**
 * Split a chord into modifiers and a trigger key.
 *
 * Unparseable input yields `null` rather than a chord that can never match, so a
 * typo in a manifest surfaces as "no binding" instead of as a shortcut that
 * quietly swallows a keystroke.
 */
export function parseChord(chord: Chord): ParsedChord | null {
  const parts = chord.trim().toLowerCase().split('+');
  if (parts.some((p) => p === '')) return null;
  const targetKey = parts.filter((p) => !(MODIFIERS as readonly string[]).includes(p)).join('+');
  if (!targetKey) return null;
  return {
    needCtrl: parts.includes('ctrl') || parts.includes('cmd') || parts.includes('meta'),
    needShift: parts.includes('shift'),
    needAlt: parts.includes('alt'),
    targetKey,
  };
}

/**
 * Whether `event` is exactly this chord.
 *
 * Modifier state is compared for equality, not containment: `ctrl+shift+p` must
 * not fire on `ctrl+p` with shift already down. That is the same rule HARU's own
 * `match()` applies in `AppShell`, and the two must agree or the same keystroke
 * means different things depending on which handler is asked first.
 */
export function chordMatches(event: ChordEvent, chord: Chord): boolean {
  const parsed = parseChord(chord);
  if (!parsed) return false;
  const hasCtrl = event.ctrlKey || event.metaKey;
  if (hasCtrl !== parsed.needCtrl) return false;
  if (event.shiftKey !== parsed.needShift) return false;
  if (event.altKey !== parsed.needAlt) return false;

  const eventKey = event.key ? event.key.toLowerCase() : '';
  const eventCode = event.code ? event.code.toLowerCase().replace(/^key/, '').replace(/^digit/, '') : '';
  const target = parsed.targetKey;

  // Keys whose identity lives in `code` rather than `key`: the set of characters
  // the layout decides, and the one modifier that has no printable form.
  if (target === '`' || target === '~' || target === 'backquote') {
    return eventKey === '`' || eventKey === '~' || eventCode === 'backquote';
  }
  if (target === 'tab') return eventKey === 'tab' || event.code === 'Tab';
  if (target === 'escape' || target === 'esc') return eventKey === 'escape' || event.code === 'Escape';
  if (target === 'space' || target === ' ') return eventKey === ' ' || eventCode === 'space';

  return eventKey === target || eventCode === target;
}

/** A chord and the command it runs, with the extension it came from. */
export interface ResolvedBinding extends ExtensionKeybinding {
  extension_id: string;
}

/**
 * Every contributed binding from enabled extensions, in manifest order.
 *
 * Order is the tie-break for two extensions claiming one chord: the first
 * enabled extension wins, and the loser's binding is never reachable. Reported
 * rather than silently resolved because a shadowed binding is something the
 * extension author needs to know about.
 */
export function contributedBindings(merged: MergedExtensions): ResolvedBinding[] {
  return merged.keybindings.map((c) => ({ ...c.value, extension_id: c.extension_id }));
}

/**
 * The command an extension chord maps to, or `null` if none claims it.
 *
 * Takes already-resolved bindings rather than the whole merged object because
 * the caller resolves them once at load: a key handler cannot await a Tauri
 * invoke, and re-merging on every keystroke would mean it.
 */
export function commandForChord(
  bindings: readonly ResolvedBinding[],
  event: ChordEvent,
): ResolvedBinding | null {
  for (const binding of bindings) {
    if (chordMatches(event, binding.key)) return binding;
  }
  return null;
}