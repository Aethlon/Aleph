import { useSyncExternalStore } from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';

export interface WindowChrome {
  isMaximized: boolean;
  isFullscreen: boolean;
  width: number;
  height: number;
}

/**
 * Module-level singleton window chrome state.
 *
 * All consumers (project selector, workspace titlebar, settings overlay, …)
 * share the same subscription, so the maximize/restore icon, `data-window-*`
 * attributes and viewport width are always in sync.
 */

let state: WindowChrome = {
  isMaximized: false,
  isFullscreen: false,
  width: typeof window !== 'undefined' ? window.innerWidth : 0,
  height: typeof window !== 'undefined' ? window.innerHeight : 0,
};

const listeners = new Set<() => void>();
let started = false;

function syncDom() {
  if (typeof document === 'undefined') return;
  document.documentElement.dataset.windowMaximized = String(state.isMaximized);
  document.documentElement.dataset.windowFullscreen = String(state.isFullscreen);
}

function publish(patch: Partial<WindowChrome>) {
  state = { ...state, ...patch };
  syncDom();
  listeners.forEach((l) => l());
}

let refreshTimer: ReturnType<typeof setTimeout> | null = null;

function scheduleRefresh() {
  if (refreshTimer) return;
  refreshTimer = setTimeout(() => {
    refreshTimer = null;
    void refreshWindowState();
  }, 80);
}

async function refreshWindowState() {
  try {
    const appWindow = getCurrentWindow();
    const [isMaximized, isFullscreen] = await Promise.all([
      appWindow.isMaximized().catch(() => state.isMaximized),
      appWindow.isFullscreen().catch(() => state.isFullscreen),
    ]);
    publish({ isMaximized, isFullscreen });
  } catch {
    /* not running inside Tauri (e.g. tests, plain browser) */
  }
}

function start() {
  if (started) return;
  started = true;

  const onResize = () => {
    publish({ width: window.innerWidth, height: window.innerHeight });
    scheduleRefresh();
  };
  window.addEventListener('resize', onResize);
  window.addEventListener('fullscreenchange', scheduleRefresh);
  onResize();

  try {
    const appWindow = getCurrentWindow();
    appWindow.onResized(({ payload }) => {
      if (payload.width > 0) publish({ width: payload.width, height: payload.height });
      scheduleRefresh();
    });
    appWindow.onMoved(() => scheduleRefresh());
    void refreshWindowState();
  } catch {
    /* non-Tauri environment */
  }
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  start();
  return () => {
    listeners.delete(l);
  };
}

function getSnapshot(): WindowChrome {
  return state;
}

export function ensureWindowChrome() {
  start();
}

export function useWindowChrome(): WindowChrome {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
