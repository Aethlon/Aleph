// The one default keymap.
//
// `appStore` seeds it, the AppShell dispatcher falls back to it, the settings
// migration fills missing keys from it, and the Keyboard tab resets rows to it.
// Keeping the literal in four places is how a "default" becomes four different
// defaults after one edit.

import type { KeyboardShortcuts } from '../../store/types';

/** VS Code-compatible defaults, with HARU-only actions on conflict-free chords. */
export const DEFAULT_SHORTCUTS: KeyboardShortcuts = {
  copy: 'ctrl+c',
  paste: 'ctrl+v',
  newTab: 'ctrl+n',
  closeTab: 'ctrl+w',
  clearTerm: 'ctrl+shift+k',
  commandDeck: 'ctrl+shift+a',
  selectAll: 'ctrl+a',
  nextTab: 'ctrl+tab',
  prevTab: 'ctrl+shift+tab',
  reload: 'ctrl+r',
  listShells: 'ctrl+alt+t',
  toggleGit: 'ctrl+shift+g',
  toggleFileTree: 'ctrl+shift+e',
  toggleRightPanel: 'ctrl+alt+c',
  toggleLeftSidebar: 'ctrl+b',
  toggleTerminal: 'ctrl+`',
  newSessionTab: 'ctrl+alt+n',
  themePicker: 'ctrl+shift+alt+t',
  quickOpen: 'ctrl+p',
  commandPalette: 'ctrl+shift+p',
  search: 'ctrl+shift+f',
  problems: 'ctrl+shift+m',
  settings: 'ctrl+,',
};
