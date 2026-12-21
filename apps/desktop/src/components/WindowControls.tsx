import { useWindowChrome } from '../lib/windowChrome';
import { getCurrentWindow } from '@tauri-apps/api/window';

export interface WindowControlsProps {
  /** Size variant. `titlebar` (default) fits the 44px unified titlebar. */
  variant?: 'titlebar' | 'compact';
  className?: string;
}

// Evaluated lazily (not at module-load time) so the exe build's WebView2
// injector has time to set __TAURI_INTERNALS__ before the first call.
function getIsTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

async function minimizeWindow() {
  if (!getIsTauri()) return;
  try { await getCurrentWindow().minimize(); } catch (e) { console.warn('[haru] minimize failed', e); }
}

async function toggleMaximize() {
  if (!getIsTauri()) return;
  try { await getCurrentWindow().toggleMaximize(); } catch (e) { console.warn('[haru] toggleMaximize failed', e); }
}

async function closeWindow() {
  if (!getIsTauri()) {
    // Plain browser dev mode: ask the browser to close the tab.
    window.close();
    return;
  }
  try {
    // Emit a close request. If there are unsaved files the onCloseRequested
    // handler in AppShell calls event.preventDefault() and raises the exit
    // dialog instead. When files are clean the window closes immediately.
    await getCurrentWindow().close();
  } catch (e) {
    // close() rejects when prevented by the Tauri event handler - that is the
    // expected signal that the unsaved-work dialog took over. Log at debug
    // level so we can diagnose any unexpected rejection in the exe build.
    console.debug('[haru] close() rejected (expected if unsaved-work guard fired):', e);
  }
}

/**
 * The caption glyphs are drawn rather than pulled from an icon set: the
 * standard Windows shapes are a hairline, a square, and a cross, and an icon
 * font's optical sizes made them read as app icons instead of window controls.
 */
function MinimizeGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 11 11" aria-hidden="true" focusable="false">
      <path d="M2 5.5h7" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
    </svg>
  );
}

function MaximizeGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 11 11" aria-hidden="true" focusable="false">
      <rect x="2" y="2" width="7" height="7" rx="0.8" fill="none" stroke="currentColor" strokeWidth="1.2" />
    </svg>
  );
}

function RestoreGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 11 11" aria-hidden="true" focusable="false">
      <path d="M3.6 1.4h4.2c.66 0 1.2.54 1.2 1.2v4.2" fill="none" stroke="currentColor" strokeWidth="1.2" />
      <rect x="2" y="3.6" width="5.4" height="5.4" rx="0.8" fill="none" stroke="currentColor" strokeWidth="1.2" />
    </svg>
  );
}

function CloseGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 11 11" aria-hidden="true" focusable="false">
      <path d="M2.5 2.5l6 6M8.5 2.5l-6 6" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
    </svg>
  );
}

/**
 * Single source of truth for the min / maximize-restore / close buttons.
 *
 * The maximize button swaps to a restore glyph whenever the window is
 * maximized (or fullscreen), and every screen that renders this component
 * stays in sync through the shared `useWindowChrome` subscription.
 */
export default function WindowControls({ variant = 'titlebar', className }: WindowControlsProps) {
  const { isMaximized, isFullscreen } = useWindowChrome();

  const ctrl = variant === 'compact' ? 'haru-window-ctrl compact' : 'haru-window-ctrl';
  const restored = isMaximized || isFullscreen;

  return (
    <div className={`haru-window-controls ${className || ''}`}>
      <button
        className={ctrl}
        onClick={() => void minimizeWindow()}
        title="Minimize"
        aria-label="Minimize"
      >
        <MinimizeGlyph />
      </button>
      <button
        className={ctrl}
        onClick={() => void toggleMaximize()}
        title={restored ? 'Restore' : 'Maximize'}
        aria-label={restored ? 'Restore' : 'Maximize'}
      >
        {restored ? <RestoreGlyph /> : <MaximizeGlyph />}
      </button>
      <button
        className={`${ctrl} haru-window-ctrl-close`}
        onClick={() => void closeWindow()}
        title="Close"
        aria-label="Close"
      >
        <CloseGlyph />
      </button>
    </div>
  );
}
