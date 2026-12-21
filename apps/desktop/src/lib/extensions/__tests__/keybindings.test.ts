/**
 * Chord matching for extension-contributed keybindings.
 *
 * This is the piece where a mistake is silent: a binding that resolves to the
 * wrong command fires on a real keystroke with no error anywhere. So the pinned
 * properties are the ones a naive implementation gets wrong — modifiers compared
 * for *equality* rather than containment (else `ctrl+shift+p` also fires on
 * `ctrl+p`), and layout-dependent keys resolved through `code` (else the same
 * chord means two things on two keyboard layouts).
 */
import { describe, it, expect } from 'vitest';

import {
  parseChord,
  chordMatches,
  contributedBindings,
  commandForChord,
  type ChordEvent,
} from '../keybindings';
import type { MergedExtensions, ExtensionKeybinding } from '../api';

function ev(over: Partial<ChordEvent> = {}): ChordEvent {
  return {
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    altKey: false,
    key: '',
    code: '',
    ...over,
  };
}

function merged(bindings: ExtensionKeybinding[], extensionId = 'acme.rust-lang'): MergedExtensions {
  return {
    languages: [],
    lsp_servers: [],
    commands: [],
    snippets: [],
    keybindings: bindings.map((value) => ({ extension_id: extensionId, value })),
  };
}

describe('parseChord', () => {
  it('separates modifiers from the trigger key', () => {
    expect(parseChord('ctrl+alt+r')).toEqual({
      needCtrl: true,
      needShift: false,
      needAlt: true,
      targetKey: 'r',
    });
  });

  it('accepts cmd and meta as spellings of ctrl', () => {
    expect(parseChord('cmd+k')?.needCtrl).toBe(true);
    expect(parseChord('meta+k')?.needCtrl).toBe(true);
  });

  it('is case-insensitive, so `CTRL+Alt+R` and `ctrl+alt+r` are one chord', () => {
    expect(parseChord('CTRL+Alt+R')).toEqual(parseChord('ctrl+alt+r'));
  });

  /// A chord that can never match is worse than no chord: it reads as a
  /// shortcut and swallows a keystroke that was meant for something else.
  it('rejects an unparseable chord rather than returning one that never fires', () => {
    expect(parseChord('')).toBeNull();
    expect(parseChord('ctrl')).toBeNull();
    expect(parseChord('ctrl++')).toBeNull();
    expect(parseChord('ctrl+')).toBeNull();
  });
});

describe('chordMatches', () => {
  it('matches on the modifier set it declares', () => {
    expect(chordMatches(ev({ ctrlKey: true, altKey: true, key: 'r' }), 'ctrl+alt+r')).toBe(true);
    expect(chordMatches(ev({ ctrlKey: true, key: 'r' }), 'ctrl+alt+r')).toBe(false);
    expect(chordMatches(ev({ key: 'r' }), 'ctrl+alt+r')).toBe(false);
  });

  /// The property a containment check gets wrong: an extra modifier means a
  /// different chord, not a superset match.
  it('requires the exact modifier state, not a subset', () => {
    const chord = 'ctrl+p';
    expect(chordMatches(ev({ ctrlKey: true, key: 'p' }), chord)).toBe(true);
    expect(
      chordMatches(ev({ ctrlKey: true, shiftKey: true, key: 'P' }), chord),
      'ctrl+shift+p must not fire a ctrl+p binding',
    ).toBe(false);
  });

  it('treats meta as ctrl, so the binding works on macOS too', () => {
    expect(chordMatches(ev({ metaKey: true, key: 'p' }), 'ctrl+p')).toBe(true);
  });

  /// Layout-dependent keys have no stable `key`, so `code` is the only thing
  /// that can identify them.
  it('falls back to code for a key whose identity the layout decides', () => {
    // `key` empty is what a non-Latin layout reports for a letter the browser
    // cannot name; `code` is layout-independent, so the binding still fires.
    expect(chordMatches(ev({ ctrlKey: true, key: '', code: 'KeyR' }), 'ctrl+r')).toBe(true);
    expect(chordMatches(ev({ ctrlKey: true, key: '', code: 'Backquote' }), 'ctrl+`')).toBe(true);
  });

  it('recognises the keys whose names are not ordinary characters', () => {
    expect(chordMatches(ev({ key: 'Tab' }), 'tab')).toBe(true);
    expect(chordMatches(ev({ key: 'Escape' }), 'escape')).toBe(true);
    expect(chordMatches(ev({ key: 'Escape' }), 'esc')).toBe(true);
    expect(chordMatches(ev({ key: ' ' }), 'space')).toBe(true);
    expect(chordMatches(ev({ key: '`' }), '`')).toBe(true);
  });

  it('never matches an unparseable chord', () => {
    expect(chordMatches(ev({ ctrlKey: true, key: 'p' }), 'ctrl')).toBe(false);
  });

  /// `AppShell`'s own `match()` excludes `win` from the trigger key, and both
  /// matchers run over the same keystroke in the same handler. If this one read
  /// `win+k` as the trigger key "win+k" instead of `k`, the same chord would
  /// resolve differently depending on which matcher was asked first. Note the
  /// built-in reads `win` as a modifier that implies nothing — it does not set
  /// needCtrl — so this asserts that same reading rather than an idealised one.
  it('reads `win` as a modifier, agreeing with the built-in matcher', () => {
    expect(parseChord('win+k')).toEqual({
      needCtrl: false,
      needShift: false,
      needAlt: false,
      targetKey: 'k',
    });
    expect(chordMatches(ev({ key: 'k' }), 'win+k')).toBe(true);
    expect(chordMatches(ev({ ctrlKey: true, key: 'k' }), 'win+k')).toBe(false);
  });
});

describe('commandForChord', () => {
  const bindings = contributedBindings(
    merged([{ key: 'ctrl+alt+r', command: 'acme.rust.newCargo' }]),
  );

  it('resolves a chord to the command that declared it', () => {
    const hit = commandForChord(bindings, ev({ ctrlKey: true, altKey: true, key: 'r' }));
    expect(hit?.command).toBe('acme.rust.newCargo');
    expect(hit?.extension_id).toBe('acme.rust-lang');
  });

  it('returns null for a chord no extension claims, so HARU\'s own shortcuts run', () => {
    expect(commandForChord(bindings, ev({ ctrlKey: true, shiftKey: true, key: 'p' }))).toBeNull();
    expect(commandForChord([], ev({ ctrlKey: true, altKey: true, key: 'r' }))).toBeNull();
  });

  it('tags every binding with the extension it came from', () => {
    const resolved = contributedBindings(
      merged([{ key: 'ctrl+alt+r', command: 'one' }, { key: 'ctrl+alt+s', command: 'two' }], 'acme.other'),
    );
    expect(resolved.map((b) => b.extension_id)).toEqual(['acme.other', 'acme.other']);
    expect(resolved.map((b) => b.command)).toEqual(['one', 'two']);
  });

  /// Two extensions claiming one chord: first wins, and the order is manifest
  /// order, so the outcome does not depend on map iteration.
  it('resolves a contested chord to the first contributing extension', () => {
    const contested: MergedExtensions = {
      ...merged([]),
      keybindings: [
        { extension_id: 'aaa.first', value: { key: 'ctrl+alt+r', command: 'first.run' } },
        { extension_id: 'bbb.second', value: { key: 'ctrl+alt+r', command: 'second.run' } },
      ],
    };
    const hit = commandForChord(contributedBindings(contested), ev({ ctrlKey: true, altKey: true, key: 'r' }));
    expect(hit?.command).toBe('first.run');
    expect(hit?.extension_id).toBe('aaa.first');
  });

  /// Decision 6 of `docs/EXTENSIONS.md`, and the reason `AppShell` checks its
  /// own shortcuts before consulting this at all: a manifest that declares a
  /// chord Haru already binds must not be able to take it over. The guard is the
  /// *caller's* ordering, so what is pinned here is that such a chord is
  /// recognised as a match — the caller is what declines to act on it. If this
  /// ever started returning null for Haru's own chords instead, the ordering
  /// guard would silently become the only thing preventing a takeover.
  it('recognises a chord that collides with a built-in, leaving the refusal to the caller', () => {
    const colliding = contributedBindings(
      merged([{ key: 'ctrl+shift+p', command: 'acme.rust.hijack' }]),
    );
    // `ctrl+shift+p` is the command palette. It matches...
    expect(commandForChord(colliding, ev({ ctrlKey: true, shiftKey: true, key: 'P' }))).not.toBeNull();
    // ...and only AppShell's chain ordering keeps the palette.
    expect(contributedBindings(merged([]))).toHaveLength(0);
  });
});
