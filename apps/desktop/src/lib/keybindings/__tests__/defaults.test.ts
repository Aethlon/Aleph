import { describe, expect, it } from 'vitest';
import { DEFAULT_SHORTCUTS } from '../defaults';

describe('default keymap', () => {
  it('does not bind two commands to one chord', () => {
    const seen = new Map<string, string>();
    for (const [command, chord] of Object.entries(DEFAULT_SHORTCUTS)) {
      const owner = seen.get(chord);
      expect(owner, `${command} and ${owner} both claim ${chord}`).toBeUndefined();
      seen.set(chord, command);
    }
  });

  it('keeps the VS Code anchors users reach for by muscle memory', () => {
    expect(DEFAULT_SHORTCUTS.quickOpen).toBe('ctrl+p');
    expect(DEFAULT_SHORTCUTS.commandPalette).toBe('ctrl+shift+p');
    expect(DEFAULT_SHORTCUTS.search).toBe('ctrl+shift+f');
    expect(DEFAULT_SHORTCUTS.settings).toBe('ctrl+,');
    expect(DEFAULT_SHORTCUTS.toggleLeftSidebar).toBe('ctrl+b');
    expect(DEFAULT_SHORTCUTS.toggleFileTree).toBe('ctrl+shift+e');
    expect(DEFAULT_SHORTCUTS.toggleGit).toBe('ctrl+shift+g');
    expect(DEFAULT_SHORTCUTS.toggleTerminal).toBe('ctrl+`');
  });

  it('keeps editor commands off chords the editor owns', () => {
    // Ctrl+F is Find, Ctrl+G is Go to Line, Ctrl+Shift+K is Delete Line.
    expect(Object.values(DEFAULT_SHORTCUTS)).not.toContain('ctrl+f');
    expect(Object.values(DEFAULT_SHORTCUTS)).not.toContain('ctrl+g');
  });
});
