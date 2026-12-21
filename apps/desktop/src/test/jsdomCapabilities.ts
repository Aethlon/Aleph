/**
 * Capability shims for DOM APIs that jsdom deliberately does not implement
 * but that browser libraries probe while their modules are being evaluated.
 *
 * Only genuine gaps are filled: an API the environment already provides is
 * left untouched, so a real browser keeps its own behaviour and a test that
 * installs its own stub is never shadowed. This file is imported by the shared
 * Vitest setup, so it only ever runs inside the test environment - never in
 * the app or a Tauri webview (where the real APIs exist).
 */

/**
 * jsdom does not implement `document.execCommand` and therefore has no
 * `document.queryCommandSupported` either.
 *
 * Monaco's clipboard contribution probes `queryCommandSupported('cut' |
 * 'copy' | 'paste')` at module load time (to decide which clipboard actions
 * to register). Without the probe, importing anything that pulls in the
 * Monaco entry throws `TypeError: document.queryCommandSupported is not a
 * function` before a single test can run.
 *
 * Returning `false` is the honest answer under jsdom: there is no command
 * implementation behind the probe, so Monaco registers no clipboard actions
 * - which is exactly what a browser without those commands does. We do not
 * stub `execCommand` itself: product code already treats it as optional
 * (`document.execCommand?.(...)`), and a global stub would mask the
 * "no execCommand" fallback path that existing tests assert on.
 */
function installQueryCommandSupported(target: Document): void {
  if (typeof target.queryCommandSupported !== 'function') {
    target.queryCommandSupported = () => false;
  }
}

/**
 * A `MediaQueryList` with no media-query engine behind it: nothing matches and
 * listeners are accepted but never fired. jsdom has no layout, so no query can
 * be answered honestly - `false` is the safe default.
 *
 * One exception: `(prefers-color-scheme: dark)` reports `true`. Before this
 * shim existed, product code saw `matchMedia` as missing and fell back to
 * `true` for that question (`uiStore.isSystemDark`, `systemPrefersDark`).
 * Reporting `false` here would silently flip the app's theme resolution in
 * every jsdom test; reporting the same `true` keeps the shim behaviour-neutral.
 */
function createMediaQueryList(query: string): MediaQueryList {
  const listeners = new Set<(event: MediaQueryListEvent) => void>();
  const add = (listener: ((event: MediaQueryListEvent) => void) | null) => {
    if (listener) listeners.add(listener);
  };
  const remove = (listener: ((event: MediaQueryListEvent) => void) | null) => {
    if (listener) listeners.delete(listener);
  };
  const list = {
    matches: query === '(prefers-color-scheme: dark)',
    media: query,
    onchange: null,
    addEventListener: (type: string, listener: ((event: MediaQueryListEvent) => void) | null) => {
      if (type === 'change') add(listener);
    },
    removeEventListener: (type: string, listener: ((event: MediaQueryListEvent) => void) | null) => {
      if (type === 'change') remove(listener);
    },
    // Legacy API, still used by older library code (Monaco included).
    addListener: add,
    removeListener: remove,
    dispatchEvent: (event: Event) => {
      if (event.type === 'change') {
        for (const listener of listeners) listener(event as MediaQueryListEvent);
      }
      return true;
    },
  };
  return list as unknown as MediaQueryList;
}

/**
 * jsdom does not implement `window.matchMedia`, but Monaco's theme service
 * calls it (and subscribes to `change`) the moment its standalone theme
 * service is constructed. Without it the import crashes with
 * `TypeError: mainWindow.matchMedia is not a function`.
 */
function installMatchMedia(target: Window): void {
  if (typeof target.matchMedia !== 'function') {
    target.matchMedia = (query: string) => createMediaQueryList(query);
  }
}

/**
 * Install every jsdom capability shim. Call once from the shared test setup;
 * repeated calls are no-ops because each shim only fills a missing API.
 */
export function installJsdomCapabilityShims(targetWindow: Window = window): void {
  if (typeof targetWindow.document !== 'undefined') {
    installQueryCommandSupported(targetWindow.document);
  }
  installMatchMedia(targetWindow);
}
