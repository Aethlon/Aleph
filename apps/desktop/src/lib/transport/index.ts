/**
 * The public transport seam.
 *
 * Everything the app is meant to call goes through the free functions here.
 * They are bound to whichever implementation `selection.ts` picked, so the
 * future migration from Tauri IPC to a local socket daemon is a one-line
 * change per file and nothing else:
 *
 * ```diff
 * -import { invoke } from '@tauri-apps/api/core';
 * +import { invoke } from '@/lib/transport';
 * ```
 *
 * `@/` is not configured in this repo, so the codemod writes the relative path
 * (or whatever specifier the consuming file already prefers). The
 * `@tauri-apps/api/core` -> `shim-core.ts` alias in `vite.config.ts` gets the
 * app to that state TODAY without the codemod, which is what makes the
 * migration testable: `vi.mock('@tauri-apps/api/core', ...)` in 30 existing
 * test files keeps intercepting every call, untouched.
 *
 * Two things deliberately do NOT come through here:
 *
 * - `import { listen } from '@tauri-apps/api/event'` (15 files, 27 sites) is
 *   not aliased. Those sites pass Tauri's `{ event, id, payload }` envelope to
 *   their callbacks, whereas {@link HaruTransport.listen} hands over the bare
 *   payload. Aliasing the specifier would change 27 callback signatures, so the
 *   event migration is a deliberate, reviewable second step - and
 *   `harness-bridge.ts` / `worldStore.ts` are the two to do first, since they
 *   are hand-maintained name tables that the transport would delete outright.
 * - Anything window- or dialog-shaped (`getCurrentWindow`, `WebviewWindow`,
 *   `plugin-dialog`). See `capabilities` on each transport.
 *
 * See `README.md` for the full contract, the name-normalisation rule, and the
 * Tauri-only capability list.
 */

import { getTransport } from './selection';
import type { TransportCapabilities, UnlistenFn } from './types';

export { getTransport, setTransport, resolveTransportId, createTransport, TRANSPORT_ENV_VAR } from './selection';
export type { MockTransport } from './selection';
export { toBusName, toTauriName, toWireName, type WireFlavor } from './wire-names';
export {
  TransportError,
  TransportUnavailableError,
  TransportCapabilityError,
  TransportTimeoutError,
  type HaruTransport,
  type TransportCapabilities,
  type TransportId,
  type TransportInvokeOptions,
  type UnlistenFn,
} from './types';

/**
 * Run a backend command on the active transport.
 *
 * Deliberately the shim's implementation rather than a second copy:
 * `shim-core.ts` is what `vite.config.ts` aliases `@tauri-apps/api/core` to,
 * and 30 test files (plus the global `test/setup.ts`) mock that specifier to
 * intercept `invoke`. Re-exporting through it keeps those mocks intercepting
 * call sites that import the facade by path - a mock is keyed by resolved
 * module id, so `vi.mock('@tauri-apps/api/core')` still reaches this file.
 *
 * The transport-level `timeoutMs`/`headers` knobs stay available on
 * `getTransport().invoke(cmd, args, opts)` for callers that need them.
 */
export { invoke, type InvokeArgs, type InvokeOptions } from './shim-core';

/**
 * Subscribe to a bus name on the active transport. Accepts the canonical
 * dotted name or the hyphenated Tauri spelling; the transport normalises. The
 * callback gets the payload directly, with no Tauri event envelope.
 */
export function listen<T>(busName: string, cb: (payload: T) => void): Promise<UnlistenFn> {
  return getTransport().listen<T>(busName, cb);
}

/**
 * Wait for the next event on `busName`, then unsubscribe.
 *
 * Same payload contract as {@link listen}: the callback-style envelope is the
 * transport's business, so the promise resolves with the bare payload. A
 * transport that cannot listen rejects the returned promise and leaves nothing
 * subscribed.
 */
export function once<T>(busName: string): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    let fired = false;
    let off: UnlistenFn | undefined;
    listen<T>(busName, (payload) => {
      fired = true;
      off?.();
      resolve(payload);
    }).then(
      (unlisten) => {
        off = unlisten;
        // The event may have arrived between registration and this callback;
        // the subscription is already resolved, so detach it now.
        if (fired) unlisten();
      },
      reject,
    );
  });
}

/** Send a bus event to one window label. Rejects on transports without windows. */
export function emitTo<T>(label: string, busName: string, payload: T): Promise<void> {
  return getTransport().emitTo<T>(label, busName, payload);
}

/**
 * Local file path -> loadable URL.
 *
 * Falls back to the path unchanged when the active transport has no asset
 * protocol, which is the honest answer for a transport that cannot serve one:
 * a wrong URL at least fails the same way the path does.
 */
export function convertFileSrc(path: string, protocol = 'asset'): string {
  const transport = getTransport();
  return transport.convertFileSrc ? transport.convertFileSrc(path, protocol) : path;
}

/** The server-authoritative project root, or `null` when nothing is open. */
export function sandboxRoot(): Promise<string | null> {
  return getTransport().sandboxRoot();
}

/**
 * What the active transport can do. Read this before assuming a feature
 * works on every backend: `pluginPassthrough: false` is the flag that two
 * `SlidePanelViewer` buttons depend on today.
 */
export function capabilities(): TransportCapabilities {
  return getTransport().capabilities;
}
