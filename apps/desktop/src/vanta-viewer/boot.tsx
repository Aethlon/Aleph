import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';
import AlephAuthGate from '../auth/AlephAuthGate';
import { applyHaruTheme, readPersistedUiState } from '../agent-window/theme';
import { listenXw, XW_EVENTS } from '../lib/windowAgent';
import type { ThemeChangedPayload } from '../lib/windowAgent';
import '../index.css';

/**
 * Boot for the standalone VANTA inspector window.
 *
 * Mirrors `agent-window/boot.tsx`: the design system is imported from JS
 * (`src/index.css` is only reachable through an entry's own graph), the
 * persisted theme is applied before first render so the transparent window
 * never flashes, and theme changes arrive over the same cross-window event the
 * agent window listens for. No chrome is mounted here — the window is a plain
 * inspector surface, and Tauri's own window frame is not part of this document.
 */

// Apply persisted state BEFORE first render to avoid flash - extract-and-copy
// of the agent window's pre-render bootstrap (same storage keys, same DOM
// writes), so both secondary windows agree on the user's text size and theme.
applyHaruTheme(readPersistedUiState());

ReactDOM.createRoot(document.getElementById('vanta-root') as HTMLElement).render(
  <React.StrictMode>
    <AlephAuthGate surface="vanta">
      <App />
    </AlephAuthGate>
  </React.StrictMode>,
);

// Live theme sync: the sender persists to localStorage before emitting, so this
// window only has to re-read the blob to follow the main one.
void listenXw<ThemeChangedPayload>(XW_EVENTS.themeChanged, () => {
  applyHaruTheme();
});
