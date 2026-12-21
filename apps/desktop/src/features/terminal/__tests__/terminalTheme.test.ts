// Regression tests for the terminal UX wave: buildXtermTheme extraction
// (live theming) and search option plumbing invariants.
import { describe, it, expect } from 'vitest';
import { buildXtermTheme, canFitTerminal } from '../TerminalInstance';

const FALLBACK_BG = '#0b0c14';
const ACCENT = '#a78bfa';

describe('buildXtermTheme', () => {
  it('falls back to hardcoded defaults when CSS vars resolve empty', () => {
    const theme = buildXtermTheme(() => '');
    expect(theme.background).toBe(FALLBACK_BG);
    expect(theme.foreground).toBe('#e4e4e7');
    expect(theme.cursor).toBe(ACCENT);
  });

  it('prefers the dedicated --term-bg terminal surface over --bg-base', () => {
    const theme = buildXtermTheme((name) => {
      if (name === '--term-bg') return '#101010';
      if (name === '--bg-base') return '#202020';
      return '';
    });
    expect(theme.background).toBe('#101010');
  });

  it('maps status tokens onto the ANSI colours so the terminal follows the theme', () => {
    const theme = buildXtermTheme((name) => {
      if (name === '--error') return '#aa0000';
      if (name === '--success') return '#00aa00';
      if (name === '--warning') return '#aaaa00';
      if (name === '--info') return '#0000aa';
      return '';
    });
    expect(theme.red).toBe('#aa0000');
    expect(theme.green).toBe('#00aa00');
    expect(theme.yellow).toBe('#aaaa00');
    expect(theme.blue).toBe('#0000aa');
  });

  it('maps resolved CSS vars onto the matching xterm ITheme keys', () => {
    const theme = buildXtermTheme((name) => {
      if (name === '--bg-base') return '#111122';
      if (name === '--text-main') return '#eeeEEE'.toLowerCase();
      if (name === '--accent') return '#ff00ff';
      return '';
    });
    expect(theme.background).toBe('#111122');
    expect(theme.foreground).toBe('#eeeeee');
    expect(theme.cursor).toBe('#ff00ff');
  });

  it('derives a translucent selection color from the accent', () => {
    const theme = buildXtermTheme(() => ACCENT);
    // accent + '33' alpha suffix - same convention as creation-time code.
    expect(theme.selectionBackground).toBe(ACCENT + '33');
  });

  it('refuses to fit a missing, hidden or zero-sized host', () => {
    expect(canFitTerminal(null)).toBe(false);

    const hidden = document.createElement('div');
    hidden.style.display = 'none';
    document.body.appendChild(hidden);
    expect(canFitTerminal(hidden)).toBe(false);

    const zero = document.createElement('div');
    document.body.appendChild(zero);
    // jsdom reports clientWidth/clientHeight as 0 for every element.
    expect(canFitTerminal(zero)).toBe(false);

    hidden.remove();
    zero.remove();
  });

  it('always returns the full fixed ANSI palette', () => {
    const theme = buildXtermTheme(() => '');
    const paletteKeys = [
      'black', 'brightBlack',
      'red', 'brightRed',
      'green', 'brightGreen',
      'yellow', 'brightYellow',
      'blue', 'brightBlue',
      'magenta', 'brightMagenta',
      'cyan', 'brightCyan',
      'white', 'brightWhite',
    ] as const;
    for (const key of paletteKeys) {
      expect((theme as unknown as Record<string, unknown>)[key], key).toMatch(/^#[0-9a-f]{6}$/i);
    }
  });
});
