import '@testing-library/jest-dom';
import { vi } from 'vitest';
import { installJsdomCapabilityShims } from './jsdomCapabilities';

// Fill DOM APIs jsdom does not implement but Monaco probes at import time.
// The helper only fills real gaps, so it is inert outside jsdom.
if (typeof window !== 'undefined') installJsdomCapabilityShims();

// Mock Tauri APIs for Vitest jsdom test environment
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn().mockResolvedValue(null),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
  emit: vi.fn().mockResolvedValue(null),
}));

vi.mock('@tauri-apps/plugin-opener', () => ({
  openUrl: vi.fn().mockResolvedValue(null),
}));

vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: vi.fn().mockResolvedValue(null),
  save: vi.fn().mockResolvedValue(null),
}));

// -- Tauri-only surface, no behaviour under test ------------------------------
// Everything below exists so an import of a Tauri module resolves in jsdom
// instead of exploding on `window.__TAURI_INTERNALS__`. Each one is a stub
// whose every method resolves: a test that needs a specific answer overrides
// it with its own `vi.mock`, and a test that does not care should see the same
// inert result the real call would produce when there is no window to ask.

// `emitTo` is absent from the global event mock above on purpose - the
// transport's own tests assert on it, and a global stub would shadow them.
vi.mock('@tauri-apps/api/window', () => {
  const win = () =>
    new Proxy(
      {},
      {
        get: (_t, prop) => (typeof prop === 'string' ? vi.fn().mockResolvedValue(undefined) : undefined),
      },
    );
  return {
    getCurrentWindow: () => win(),
    currentMonitor: vi.fn().mockResolvedValue(null),
    Window: class {},
  };
});

vi.mock('@tauri-apps/api/webview', () => {
  const wv = () =>
    new Proxy(
      {},
      {
        get: (_t, prop) => (typeof prop === 'string' ? vi.fn().mockResolvedValue(undefined) : undefined),
      },
    );
  return { getCurrentWebview: () => wv(), Webview: class {} };
});

vi.mock('@tauri-apps/api/webviewWindow', () => {
  class WebviewWindow {
    static getByLabel = vi.fn().mockResolvedValue(null);
    static getAll = vi.fn().mockResolvedValue([]);
    static getAllWebviewWindows = vi.fn().mockResolvedValue([]);
    constructor(public label: string) {}
    async listen() {
      return () => {};
    }
    async emit() {}
    async close() {}
    async setFocus() {}
  }
  return { WebviewWindow };
});

vi.mock('@tauri-apps/api/app', () => ({
  getVersion: vi.fn().mockResolvedValue('0.0.0-test'),
  getName: vi.fn().mockResolvedValue('haru'),
  getTauriVersion: vi.fn().mockResolvedValue('0.0.0-test'),
}));

// `lib/updater.ts` drives the app's own `haru_*` commands over `invoke` (which
// the transport shim routes through `HaruTransport`), so there is no
// `@tauri-apps/plugin-updater` mock: that package is deliberately not a
// dependency, and the real update work happens in Rust.
vi.mock('@tauri-apps/plugin-process', () => ({
  relaunch: vi.fn().mockResolvedValue(undefined),
  exit: vi.fn().mockResolvedValue(undefined),
}));

