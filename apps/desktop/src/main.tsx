import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import AlephAuthGate from "./auth/AlephAuthGate";
import { ensureHarnessBridge } from './lib/agent/stream/harness-bridge';
import type { ThemeStateLike } from './lib/theme/themes';
import { applyTheme } from './lib/theme/service';
import { installGlobalErrorHandlers } from './lib/crashRecovery';
import { APP_VERSION } from './lib/version';

/** The subset of the persisted `haru-storage` blob this bootstrap reads. Every
 *  field is optional: an older install may have written none of them. */
interface PersistedUiState extends ThemeStateLike {
  activeTab?: string;
  currentDir?: string;
  terminalTabCount?: number;
  appFontSize?: number;
  appFontFamily?: string;
  appZoom?: number;
}

// Apply persisted state BEFORE first render to avoid flash
let storedState: { state?: PersistedUiState } | null = null;
try {
  const stored = localStorage.getItem('haru-storage');
  if (stored) storedState = JSON.parse(stored);
} catch { /* ignore */ }

const persisted = storedState?.state ?? null;

// Must be installed after `persisted` exists: the handler closure reads it, and
// registering it earlier put the reference in the temporal dead zone.
installGlobalErrorHandlers(() => ({
  activeTab: persisted?.activeTab ?? 'unknown',
  currentDir: persisted?.currentDir ?? '',
  terminalTabCount: persisted?.terminalTabCount ?? 0,
  timestamp: Date.now(),
  appVersion: APP_VERSION,
}));

// Vite's `__vitePreload` dispatches this immediately before it re-throws, so
// this is the ONLY signal that a dynamic chunk failed to load - typically
// because one of its CSS dependencies 404'd. Without a listener the error
// surfaces as an unhandled rejection with no chunk name, which is invisible
// in a packaged build where chunk filenames are hashed.
window.addEventListener('vite:preloadError', (event) => {
  console.error('[haru] vite preload error', event.payload);
});

// Typography + window zoom, from the same persisted blob the store rehydrates
// from. Clamped through the store's own helpers so a value persisted under the
// old bounds (16px text, a font stack written unterminated) cannot survive the
// reload as a number/family the settings UI could not produce.
import {
    clampAppFontSize,
    applyAppFontFamilyToDom,
    applyAppZoomToDom,
    APP_FONT_SIZE_DEFAULT,
} from './store/uiStore';

const appFontSize = clampAppFontSize(persisted?.appFontSize ?? APP_FONT_SIZE_DEFAULT);
document.documentElement.style.setProperty('--font-size-base', `${appFontSize}px`);
document.documentElement.style.fontSize = `${appFontSize}px`;
if (persisted?.appFontFamily) {
    // The old default was DM Sans. Treat that stored value as "never chosen"
    // and boot onto Inter, otherwise every existing install keeps the face the
    // app just moved away from. A deliberately installed family is untouched.
    const bootFamily = persisted.appFontFamily === 'DM Sans' ? 'Inter' : persisted.appFontFamily;
    applyAppFontFamilyToDom(bootFamily);
}
applyAppZoomToDom(persisted?.appZoom ?? 1);

// Theme (class, data-theme-mode, color-scheme, custom properties and the
// first-paint no-transition class) is owned by lib/theme/service - the same
// call the agent and Vanta documents make.
applyTheme(document, persisted);

// Window chrome singleton: keeps data-window-* attributes + maximize state
// in sync across every screen (including the pre-auth sign-in surface).
import { ensureWindowChrome } from './lib/windowChrome';
ensureWindowChrome();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <AlephAuthGate
      surface="ide"
      onAuthenticated={() => {
        // Persistent Tauri → event-bus bridge: only start after a valid Aleph
        // user exists, so no workspace events/data reach the renderer pre-auth.
        ensureHarnessBridge();
      }}
    >
      <App />
    </AlephAuthGate>
  </React.StrictMode>,
);

// Fade out splash after 2 seconds
const splash = document.getElementById('haru-splash');
if (splash) {
  setTimeout(() => {
    splash.style.opacity = '0';
    setTimeout(() => splash.remove(), 500);
  }, 2000);
}
