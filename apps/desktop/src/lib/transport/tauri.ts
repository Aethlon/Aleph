/**
 * The Tauri in-process transport: today's behaviour, behind the contract.
 *
 * ## Why this calls `__TAURI_INTERNALS__` and not `@tauri-apps/api/core`
 *
 * `vite.config.ts` aliases `@tauri-apps/api/core` to `shim-core.ts`, so
 * importing that specifier from here would be a self-import and an infinite
 * loop. That is not a workaround, it is the whole implementation: v2's
 * `core.js` is, in full,
 *
 * ```js
 * async function invoke(cmd, args = {}, options) {
 *   return window.__TAURI_INTERNALS__.invoke(cmd, args, options);
 * }
 * ```
 *
 * so this module calls that one function. `__TAURI_INTERNALS__` is injected by
 * Tauri's init script before any app code runs, and the repo already probes for
 * it as its "am I in Tauri" test in `harness-bridge.ts:93`, `worldStore.ts:45`
 * and `windowAgent.ts:96`. One probe, reused, instead of a fourth copy.
 *
 * ## Args handling
 *
 * `args` defaults to `{}` exactly as Tauri's own `invoke` does, so the object
 * handed to the IPC layer is byte-identical to today's. `options` is passed
 * through only when it actually carries headers: Tauri deserialises
 * `InvokeOptions` with a required `headers` field on the Rust side, so
 * forwarding a `{ headers: undefined }` would be a deserialisation failure
 * where today's code forwards nothing at all.
 */

import { emitTo as tauriEmitTo, listen as tauriListen } from '@tauri-apps/api/event';
import {
  TransportTimeoutError,
  TransportUnavailableError,
  type HaruTransport,
  type TransportCapabilities,
  type TransportInvokeOptions,
  type UnlistenFn,
} from './types';
import { toWireName } from './wire-names';

/** The slice of the injected internals this transport uses. */
interface TauriInternals {
  invoke(cmd: string, args?: Record<string, unknown>, options?: { headers?: HeadersInit }): Promise<unknown>;
  convertFileSrc?(filePath: string, protocol?: string): string;
}

/** In Tauri this is everything, including window control and plugins. */
const CAPABILITIES: TransportCapabilities = {
  windowControl: true,
  windowCreation: true,
  dialog: true,
  pluginPassthrough: true,
};

function internals(): TauriInternals | null {
  if (typeof window === 'undefined') return null;
  const found = (window as unknown as { __TAURI_INTERNALS__?: TauriInternals }).__TAURI_INTERNALS__;
  return found && typeof found.invoke === 'function' ? found : null;
}

/**
 * The same precedence, trim and empty-string handling as
 * `lib/api/files.ts:97-100`: `currentProject.path`, then the legacy
 * `currentDir`, then `null`.
 *
 * Duplicated on purpose. Importing `files.ts` from the transport the whole app
 * imports from would be a cycle (`files.ts` -> `@tauri-apps/api/core` ->
 * shim -> selection -> this file), and the stores are loaded lazily below for
 * the same reason. The upstream module is expected to call the transport
 * instead; see the migration note in `README.md`.
 */
async function clientSandboxRoot(): Promise<string | null> {
  const { useHaruStore } = await import('../../store/haruStore');
  const { useStore } = await import('../../store');
  const root = useHaruStore.getState().currentProject?.path || useStore.getState().currentDir;
  return root && root.trim() ? root : null;
}

function withTimeout<T>(cmd: string, pending: Promise<T>, timeoutMs: number | undefined): Promise<T> {
  if (timeoutMs === undefined) return pending;
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => reject(new TransportTimeoutError('tauri-inproc', cmd, timeoutMs)), timeoutMs);
    pending.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (err) => {
        clearTimeout(timer);
        reject(err);
      },
    );
  });
}

export function createTauriTransport(): HaruTransport {
  return {
    id: 'tauri-inproc',
    capabilities: CAPABILITIES,

    isAvailable() {
      return internals() !== null;
    },

    async invoke<T>(cmd: string, args: Record<string, unknown> = {}, opts?: TransportInvokeOptions): Promise<T> {
      const tauri = internals();
      if (!tauri) throw new TransportUnavailableError('tauri-inproc', 'no __TAURI_INTERNALS__ on window');
      const headers = opts?.headers;
      const options = headers === undefined ? undefined : { headers };
      // `cmd` is forwarded byte-for-byte, `plugin:opener|open_path` included:
      // a plugin command is just a command whose name looks like that.
      return withTimeout(cmd, tauri.invoke(cmd, args, options) as Promise<T>, opts?.timeoutMs);
    },

    async listen<T>(busName: string, cb: (payload: T) => void): Promise<UnlistenFn> {
      if (!internals()) {
        throw new TransportUnavailableError('tauri-inproc', `cannot listen to "${busName}" outside Tauri`);
      }
      // Accepts the dotted bus name OR the hyphenated wire name; see
      // `wire-names.ts` for why both are legal input.
      return tauriListen<T>(toWireName(busName, 'tauri'), (event) => cb(event.payload));
    },

    async emitTo<T>(label: string, busName: string, payload: T): Promise<void> {
      if (!internals()) {
        throw new TransportUnavailableError('tauri-inproc', `cannot emit "${busName}" outside Tauri`);
      }
      await tauriEmitTo(label, toWireName(busName, 'tauri'), payload);
    },

    convertFileSrc(path: string, protocol = 'asset'): string {
      const tauri = internals();
      // Best effort outside Tauri (plain `vite dev` in a browser): hand back
      // the path unchanged. It will not load, and neither would any asset URL
      // minted by a runtime that is not there.
      return tauri?.convertFileSrc ? tauri.convertFileSrc(path, protocol) : path;
    },

    sandboxRoot: clientSandboxRoot,
  };
}
