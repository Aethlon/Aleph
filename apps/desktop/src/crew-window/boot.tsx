import React from 'react';
import ReactDOM from 'react-dom/client';
import { CrewWindow } from '../packages/crew/CrewWindow';
import AlephAuthGate from '../auth/AlephAuthGate';
import { applyHaruTheme, readPersistedUiState } from '../agent-window/theme';
import { listenXw, XW_EVENTS } from '../lib/windowAgent';
import type { ThemeChangedPayload } from '../lib/windowAgent';
import '../index.css';
import '../packages/crew/crew.css';

/**
 * Boot for the standalone Crew window.
 *
 * Mirrors `vanta-viewer/boot.tsx`: the design system is imported from JS (each
 * entry reaches `src/index.css` through its own graph), the persisted theme is
 * applied before first render so the transparent window never flashes, and
 * theme changes arrive over the same cross-window event the other windows use.
 * It mounts its own root (`#crew-root`) and imports no other HTML entry.
 */

// Apply the persisted theme before first paint, like the ADE and the viewer.
applyHaruTheme(readPersistedUiState());

ReactDOM.createRoot(document.getElementById('crew-root') as HTMLElement).render(
  <React.StrictMode>
    <AlephAuthGate surface="crew">
      <CrewWindow />
    </AlephAuthGate>
  </React.StrictMode>,
);

// Live theme sync: the sender persists to localStorage before emitting, so
// this window only re-reads the blob to follow the writer.
void listenXw<ThemeChangedPayload>(XW_EVENTS.themeChanged, () => {
  applyHaruTheme();
});
