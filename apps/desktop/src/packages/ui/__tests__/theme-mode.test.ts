import { afterEach, describe, expect, it } from 'vitest';
import { applyThemeMode, applyThemeModeFor, themeModeFor, THEME_MODE_ATTRIBUTE } from '../themes/mode';

describe('theme mode contract', () => {
  afterEach(() => {
    document.documentElement.removeAttribute(THEME_MODE_ATTRIBUTE);
  });

  it('derives the mode from theme metadata', () => {
    expect(themeModeFor('dark')).toBe('dark');
    expect(themeModeFor('light')).toBe('light');
    expect(themeModeFor('github-light')).toBe('light');
  });

  it('publishes the attribute on the document element', () => {
    applyThemeMode('light');
    expect(document.documentElement.getAttribute(THEME_MODE_ATTRIBUTE)).toBe('light');
    applyThemeModeFor('dracula');
    expect(document.documentElement.getAttribute(THEME_MODE_ATTRIBUTE)).toBe('dark');
  });
});
