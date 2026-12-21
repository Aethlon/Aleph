import { currentMonitor, getCurrentWindow } from '@tauri-apps/api/window';
import { LogicalPosition, LogicalSize } from '@tauri-apps/api/dpi';
import { useAgentPrefs } from '../agent-window/prefs';

/**
 * Window bounds for the agent window.
 *
 * Tauri's window-state plugin is not a dependency, and the agent window is the
 * app's home: reopening at a default size every launch throws away the one
 * piece of layout the user actually chose. Bounds are stored in the same
 * agent-prefs blob as the draft text, clamped to the current monitor so a
 * disconnected display cannot strand the window off-screen.
 */

export interface WindowBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

const MIN_WIDTH = 900;
const MIN_HEIGHT = 620;
let saveTimer: number | null = null;

function sameBounds(a: WindowBounds | null, b: WindowBounds): boolean {
  return (
    !!a &&
    Math.round(a.x) === Math.round(b.x) &&
    Math.round(a.y) === Math.round(b.y) &&
    Math.round(a.width) === Math.round(b.width) &&
    Math.round(a.height) === Math.round(b.height)
  );
}

function clampToMonitor(bounds: WindowBounds, monitor: { width: number; height: number } | null): WindowBounds {
  const width = Math.max(MIN_WIDTH, Math.round(bounds.width));
  const height = Math.max(MIN_HEIGHT, Math.round(bounds.height));
  if (!monitor) return { ...bounds, width, height };
  return {
    // Keep at least a titlebar-sized strip of the window on screen.
    x: Math.min(Math.max(Math.round(bounds.x), -width + 120), monitor.width - 120),
    y: Math.min(Math.max(Math.round(bounds.y), 0), Math.max(0, monitor.height - 80)),
    width,
    height,
  };
}

export async function restoreAgentWindowBounds(): Promise<void> {
  if (typeof window === 'undefined' || !('__TAURI_INTERNALS__' in window)) return;
  const saved = useAgentPrefs.getState().windowBounds;
  if (!saved) return;
  try {
    const win = getCurrentWindow();
    const monitor = await currentMonitor().catch(() => null);
    const next = clampToMonitor(saved, monitor?.size ?? null);
    await win.setPosition(new LogicalPosition(next.x, next.y));
    await win.setSize(new LogicalSize(next.width, next.height));
  } catch (e) {
    console.warn('[haru-agent] could not restore window bounds', e);
  }
}

/** Start persisting bounds. Returns an unsubscribe for the two listeners. */
export function trackAgentWindowBounds(): () => void {
  if (typeof window === 'undefined' || !('__TAURI_INTERNALS__' in window)) return () => {};
  const win = getCurrentWindow();
  let disposed = false;
  let offMoved: (() => void) | undefined;
  let offResized: (() => void) | undefined;

  const persist = () => {
    if (disposed) return;
    if (saveTimer !== null) window.clearTimeout(saveTimer);
    saveTimer = window.setTimeout(async () => {
      saveTimer = null;
      try {
        const [pos, size] = await Promise.all([win.outerPosition(), win.innerSize()]);
        const scale = await win.scaleFactor();
        const next: WindowBounds = {
          x: pos.x / scale,
          y: pos.y / scale,
          width: size.width / scale,
          height: size.height / scale,
        };
        const current = useAgentPrefs.getState().windowBounds;
        if (!sameBounds(current, next)) {
          useAgentPrefs.getState().setWindowBounds(next);
        }
      } catch (e) {
        console.warn('[haru-agent] could not save window bounds', e);
      }
    }, 400);
  };

  void win.onMoved(() => persist()).then((fn) => {
    if (disposed) fn();
    else offMoved = fn;
  }).catch(() => {});
  void win.onResized(() => persist()).then((fn) => {
    if (disposed) fn();
    else offResized = fn;
  }).catch(() => {});

  return () => {
    disposed = true;
    if (saveTimer !== null) window.clearTimeout(saveTimer);
    offMoved?.();
    offResized?.();
  };
}
