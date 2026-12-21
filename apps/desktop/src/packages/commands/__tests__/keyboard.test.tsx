import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render } from '@testing-library/react';
import { CommandRegistry } from '../commandRegistry';
import { KeyboardShortcutProvider } from '../keyboard';
import { chordMatches, chordFromKeyEvent, formatChord, normalizeChord } from '../shortcuts';

afterEach(cleanup);

describe('chord matching', () => {
  it('normalises and formats chords', () => {
    expect(normalizeChord('Ctrl + Shift + P')).toBe('ctrl+shift+p');
    expect(formatChord('ctrl+shift+p')).toBe('Ctrl Shift P');
  });

  it('matches modifiers and the key', () => {
    const event = { key: 'P', ctrlKey: true, shiftKey: true, altKey: false, metaKey: false };
    expect(chordMatches(event, 'ctrl+shift+p')).toBe(true);
    expect(chordMatches(event, 'ctrl+p')).toBe(false);
    expect(chordMatches(event, 'ctrl+alt+p')).toBe(false);
  });

  it('treats cmd/meta as ctrl and handles special keys', () => {
    expect(chordMatches({ key: 'p', metaKey: true }, 'ctrl+p')).toBe(true);
    expect(chordMatches({ key: '`', code: 'Backquote' }, 'ctrl+`')).toBe(false);
    expect(chordMatches({ key: '`', code: 'Backquote', ctrlKey: true }, 'ctrl+`')).toBe(true);
    expect(chordMatches({ key: 'Tab' }, 'tab')).toBe(true);
    expect(chordMatches({ key: 'Escape' }, 'esc')).toBe(true);
  });

  it('spells a key press the way the registry stores it', () => {
    expect(chordFromKeyEvent({ key: 'P', ctrlKey: true, shiftKey: true })).toBe('ctrl+shift+p');
    expect(chordFromKeyEvent({ key: 'ArrowUp' })).toBe('up');
    expect(chordFromKeyEvent({ key: ' ' })).toBe('space');
    expect(chordFromKeyEvent({ key: 'Control', ctrlKey: true })).toBeNull();
  });
});

describe('KeyboardShortcutProvider', () => {
  it('runs the command bound to a chord', () => {
    const registry = new CommandRegistry();
    const run = vi.fn();
    registry.register({ id: 'test.run', title: 'Run', shortcut: 'ctrl+shift+9', run });

    render(
      <KeyboardShortcutProvider registry={registry}>
        <div />
      </KeyboardShortcutProvider>,
    );

    fireEvent.keyDown(window, { key: '9', ctrlKey: true, shiftKey: true });
    expect(run).toHaveBeenCalledTimes(1);
  });

  it('honours a live override and ignores the default chord', () => {
    const registry = new CommandRegistry();
    const run = vi.fn();
    registry.register({ id: 'test.run', title: 'Run', shortcut: 'ctrl+shift+9', run });

    render(
      <KeyboardShortcutProvider registry={registry} overrides={{ 'test.run': 'ctrl+alt+7' }}>
        <div />
      </KeyboardShortcutProvider>,
    );

    fireEvent.keyDown(window, { key: '9', ctrlKey: true, shiftKey: true });
    expect(run).not.toHaveBeenCalled();
    fireEvent.keyDown(window, { key: '7', ctrlKey: true, altKey: true });
    expect(run).toHaveBeenCalledTimes(1);
  });

  it('leaves plain typing in an input alone', () => {
    const registry = new CommandRegistry();
    const run = vi.fn();
    registry.register({ id: 'test.a', title: 'A', shortcut: 'a', run });

    render(
      <KeyboardShortcutProvider registry={registry}>
        <input aria-label="field" />
      </KeyboardShortcutProvider>,
    );

    const input = document.querySelector('input') as HTMLInputElement;
    fireEvent.keyDown(input, { key: 'a' });
    expect(run).not.toHaveBeenCalled();

    fireEvent.keyDown(window, { key: 'a' });
    expect(run).toHaveBeenCalledTimes(1);
  });

  it('does not run a disabled command', () => {
    const registry = new CommandRegistry();
    const run = vi.fn();
    registry.register({
      id: 'test.disabled',
      title: 'Disabled',
      shortcut: 'ctrl+shift+8',
      enabled: () => false,
      run,
    });

    render(
      <KeyboardShortcutProvider registry={registry}>
        <div />
      </KeyboardShortcutProvider>,
    );

    fireEvent.keyDown(window, { key: '8', ctrlKey: true, shiftKey: true });
    expect(run).not.toHaveBeenCalled();
  });
});
