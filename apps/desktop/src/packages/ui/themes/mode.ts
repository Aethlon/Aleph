import { isDarkTheme } from '../../../lib/theme/themes';

/** Attribute contract for theme mode, read by grouped CSS rules. */
export const THEME_MODE_ATTRIBUTE = 'data-theme-mode';

export type ThemeMode = 'dark' | 'light';

/** Resolve a theme id to its mode using the built-in theme metadata. */
export function themeModeFor(themeId: string): ThemeMode {
  return isDarkTheme(themeId) ? 'dark' : 'light';
}

/**
 * Publish the resolved mode on the document element. Grouped light-only rules
 * in `tokens/themes.css` read this attribute first and fall back to the
 * historical `.theme-*` class list, so this is additive and safe to call from
 * the existing theme application path.
 */
export function applyThemeMode(mode: ThemeMode, root: HTMLElement | null = typeof document === 'undefined' ? null : document.documentElement): void {
  if (!root) return;
  root.setAttribute(THEME_MODE_ATTRIBUTE, mode);
}

/** Apply the mode implied by a theme id. */
export function applyThemeModeFor(themeId: string, root?: HTMLElement | null): ThemeMode {
  const mode = themeModeFor(themeId);
  applyThemeMode(mode, root);
  return mode;
}
