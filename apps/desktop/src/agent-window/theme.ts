import {
  applyTheme,
  nextTheme,
  readPersistedHaruState,
  syncThemeStore,
  themeStateOf,
  type PersistedThemeState,
} from '../lib/theme/service';
import type { CustomTheme } from '../lib/theme/themes';
import {
  clampAppFontSize,
  applyAppFontFamilyToDom,
  applyAppZoomToDom,
  APP_FONT_SIZE_DEFAULT,
} from '../store/uiStore';
import { useStore } from '../store';

/**
 * Theme bootstrap + live re-apply for the secondary windows (agent and Vanta).
 *
 * This is a thin caller of `lib/theme/service`: the service owns resolution and
 * every DOM write, this module only adds the per-document typography settings
 * (text size, family and zoom also live in the shared `haru-storage` blob) and
 * the bridge back to the one persisted theme store.
 */

export interface PersistedUiState extends PersistedThemeState {
  appFontSize?: number;
  appFontFamily?: string;
  appZoom?: number;
}

export interface AppliedTheme {
  id: string;
  mode: 'dark' | 'light';
  custom: CustomTheme | null;
}

/** The shared persisted UI state read by this document at boot. */
export function readPersistedUiState(): PersistedUiState | null {
  const state = readPersistedHaruState();
  return state ? (state as PersistedUiState) : null;
}

/**
 * Apply the persisted theme (and this document's typography) before first
 * paint. Safe to call again at any time; the cross-window
 * `haru-xw:theme-changed` broadcast uses that to follow the writer.
 */
export function applyHaruTheme(state: PersistedUiState | null = readPersistedUiState()): AppliedTheme {
  const appFontSize = clampAppFontSize(state?.appFontSize ?? APP_FONT_SIZE_DEFAULT);
  document.documentElement.style.setProperty('--font-size-base', `${appFontSize}px`);
  document.documentElement.style.fontSize = `${appFontSize}px`;
  applyAppZoomToDom(state?.appZoom ?? 1);
  if (state?.appFontFamily) applyAppFontFamilyToDom(state.appFontFamily);

  // A re-read may have arrived from another document: bring the store along
  // too, so the next local write cannot clobber the other window's choice.
  const persistedTheme = themeStateOf(state);
  if (Object.keys(persistedTheme).length > 0) syncThemeStore(persistedTheme);

  const applied = applyTheme(document, state);
  return { id: applied.themeId, mode: applied.mode, custom: applied.customTheme };
}

/**
 * Flip dark/light through the one persisted store. No localStorage write
 * happens here: the store owns the fields, persists them, and re-applies.
 */
export function cycleTheme(): AppliedTheme {
  const next = nextTheme(useStore.getState());
  useStore.getState().setThemeMode(next.themeMode);
  return applyHaruTheme();
}
