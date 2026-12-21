/**
 * The daemon transport: the shape of a local-socket backend, and nothing more.
 *
 * ## Status: NOT WIRED
 *
 * There is no connector, no socket, no live transport here. Every method that
 * would need one rejects with {@link TransportUnavailableError} rather than
 * hanging, so a misconfigured `VITE_HARU_TRANSPORT=daemon` fails loudly and
 * immediately instead of freezing a call site behind a promise that never
 * settles. That is the whole reason this file exists before the daemon does:
 * the seam, the capability matrix and the error contract can be reviewed
 * against the frontend's real requirements now, and nothing in `src/` outside
 * `lib/transport/` has to change when the connector lands.
 *
 * ## The wire protocol this will speak
 *
 * Two channels, because request/response and streaming have incompatible
 * lifetimes and a single socket trying to be both is how proxies get written.
 *
 * **1. Commands - JSON-RPC 2.0 over the local socket.**
 *
 * A unix domain socket on POSIX, a named pipe on Windows, or a loopback TCP
 * port when the transport is to be debuggable from outside the app. Chosen per
 * platform, never configurable to a remote host: this is a local trust
 * boundary, and a `VITE_HARU_DAEMON_URL` that points at `http://remote` is a
 * security bug, not a feature.
 *
 * ```json
 * --> {"jsonrpc":"2.0","id":42,"method":"fs_read_text","params":{"path":"C:/p/a.ts","sandboxRoot":"C:/p"}}
 * <-- {"jsonrpc":"2.0","id":42,"result":{"encoding":"utf-8","lineEnding":"lf"}}
 * <-- {"jsonrpc":"2.0","id":42,"error":{"code":-32001,"message":"outside sandbox","data":{"root":"C:/p"}}}
 * ```
 *
 * Correlation is by monotonic `id` per connection, echoed on the response.
 * Requests are pipelined; the daemon may answer out of order. A backend
 * failure becomes a JSON-RPC `error` object and surfaces to the caller as a
 * rejected promise, so the frontend's existing `try`/`catch` around
 * `invoke(...)` keeps working unchanged.
 *
 * **2. Events - SSE or WebSocket, opened once per connection.**
 *
 * ```text
 * GET /events?since=<cursor>
 * id: 918
 * event: session.tool.blocked
 * data: {"sessionId":"s1","tool":"fs_write_file"}
 * ```
 *
 * Bus names travel DOTTED here, which is the payoff of keeping the mapping
 * inside the transport: `session.tool.blocked` is a legal SSE event name but
 * an illegal Tauri one, so the wire form is a property of the transport and
 * not something any call site has to know.
 *
 * One stream per connection, carrying every subscribed name, rather than a
 * channel per `listen()`. A Tauri `listen()` costs a `plugin:event|listen`
 * invoke; 27 of them on app start is 27 round trips, and the frontend already
 * registers that many.
 *
 * **`Last-Event-ID` resume.** The stream assigns a monotonic `id:` per event.
 * The frontend stores the last one it saw and reconnects with
 * `Last-Event-ID: <n>`; the daemon replays from `n + 1` and replies `409` if
 * the cursor is too old, in which case the client does a full resync. A dropped
 * event is a silently missing file-change or a stalled stream, which is the
 * failure mode this whole abstraction is meant to prevent - a dropped COMMAND
 * rejects loudly, a dropped EVENT does not.
 *
 * ## What the daemon cannot do
 *
 * No window, no webview, no native dialog, no plugin runtime. See
 * `capabilities` below and the "Tauri-only" list in `README.md` - those are
 * the call sites a future daemon migration has to solve on purpose, and
 * pretending otherwise is the failure mode.
 *
 * ## `sandboxRoot` is the one method that is genuinely implemented here
 *
 * Not the socket part - the request. It is server-authoritative by
 * construction: `lib/api/files.ts:97-100` reads a Zustand store, and a value
 * the client chose cannot be the thing that constrains where a daemon may
 * read and write. The daemon holds the root, reports it, and enforces it on
 * every scoped command. It deliberately does NOT fall back to the client
 * store - a fallback would restore exactly the trust inversion being removed.
 */

import {
  TransportCapabilityError,
  TransportUnavailableError,
  type HaruTransport,
  type TransportCapabilities,
  type TransportInvokeOptions,
  type UnlistenFn,
} from './types';
import { toWireName } from './wire-names';

/**
 * Server method for the authoritative project root.
 *
 * Named to match the Rust command convention, which implies a matching
 * `#[tauri::command] fn haru_sandbox_root()` on the backend. That command does
 * not exist yet and adding it is backend work outside this file's ownership.
 */
export const DAEMON_SANDBOX_ROOT_METHOD = 'haru_sandbox_root';

/** Build-time env var and runtime storage key, in precedence order. */
export const DAEMON_URL_ENV = 'VITE_HARU_DAEMON_URL';
export const DAEMON_URL_STORAGE_KEY = 'haru:daemon.url';

export interface DaemonEndpoint {
  /** The full URL or socket path to dial. */
  readonly url: string;
  readonly kind: 'unix' | 'pipe' | 'tcp' | 'ws';
}

const KINDS: ReadonlyArray<DaemonEndpoint['kind']> = ['unix', 'pipe', 'tcp', 'ws'];

/**
 * Endpoint discovery, in precedence order:
 *
 * 1. `VITE_HARU_DAEMON_URL` - baked in at build time by whoever deploys the
 *    web build alongside a daemon.
 * 2. `localStorage['haru:daemon.url']` - set at runtime by the launcher, which
 *    is how the same web build finds a daemon on a different port per machine.
 * 3. `null` - no daemon configured, which is the normal case today and why
 *    `isAvailable()` is false.
 */
export function resolveDaemonEndpoint(
  env: Record<string, unknown> = import.meta.env,
  storage?: Pick<Storage, 'getItem'>,
): DaemonEndpoint | null {
  const store = storage ?? (typeof localStorage === 'undefined' ? undefined : localStorage);
  const raw = (env?.[DAEMON_URL_ENV] as string | undefined) || store?.getItem(DAEMON_URL_STORAGE_KEY) || '';
  const url = raw.trim();
  if (!url) return null;

  // A bare filesystem path is the POSIX-socket case. Anything with a scheme is
  // classified from it; unknown schemes are assumed TCP rather than rejected,
  // so a future `vsock:` or `\\.\pipe\` spelling does not need a change here.
  const scheme = /^([a-z][a-z0-9+.-]*):/i.exec(url)?.[1]?.toLowerCase();
  const kind: DaemonEndpoint['kind'] =
    url.startsWith('\\\\.\\pipe\\') || url.startsWith('//./pipe/')
      ? 'pipe'
      : scheme === 'ws' || scheme === 'wss'
        ? 'ws'
        : scheme === 'http' || scheme === 'https' || scheme === 'tcp'
          ? 'tcp'
          : 'unix';
  return { url, kind: KINDS.includes(kind) ? kind : 'tcp' };
}

/** The channel half of the daemon: commands out, correlated responses back. */
export interface DaemonConnector {
  readonly endpoint: DaemonEndpoint;
  /** JSON-RPC `method` + `params`, resolving with `result` or rejecting with `error`. */
  call<T>(method: string, params?: Record<string, unknown>, opts?: TransportInvokeOptions): Promise<T>;
  /** Subscribe to a DOTTED bus name on the shared event stream. */
  subscribe<T>(busName: string, cb: (payload: T) => void): Promise<UnlistenFn>;
  close?(): Promise<void>;
}

export interface DaemonTransportOptions {
  /** Defaults to {@link resolveDaemonEndpoint}. */
  endpoint?: DaemonEndpoint | null;
  /**
   * The live socket. Omitted in the current build, which is what makes every
   * method below reject. Tests inject a fake here to exercise the request
   * shapes without a socket.
   */
  connector?: DaemonConnector | null;
}

const CAPABILITIES: TransportCapabilities = {
  windowControl: false,
  windowCreation: false,
  dialog: false,
  pluginPassthrough: false,
};

/** Same trim/empty handling as `lib/api/files.ts:97-100`, applied to the answer. */
function normalizeRoot(root: string | null | undefined): string | null {
  return root && root.trim() ? root : null;
}

export function createDaemonTransport(options: DaemonTransportOptions = {}): HaruTransport {
  const endpoint = options.endpoint !== undefined ? options.endpoint : resolveDaemonEndpoint();
  const connector = options.connector ?? null;

  const require = (operation: string): DaemonConnector => {
    if (!connector) {
      throw new TransportUnavailableError(
        'daemon-ipc',
        `${operation} needs a connector; endpoint is ${endpoint ? endpoint.url : '<unresolved>'}`,
      );
    }
    return connector;
  };

  return {
    id: 'daemon-ipc',
    capabilities: CAPABILITIES,

    isAvailable() {
      return connector !== null;
    },

    async invoke<T>(cmd: string, args?: Record<string, unknown>, opts?: TransportInvokeOptions): Promise<T> {
      // Refused before the connector is consulted, so the failure names the
      // missing capability instead of reporting a connection error for a
      // request the daemon could never have served. The two callers that
      // depend on this are `components/SlidePanelViewer.tsx:83,107`.
      if (cmd.startsWith('plugin:')) {
        throw new TransportCapabilityError('daemon-ipc', `plugin passthrough ("${cmd}")`);
      }
      return require(`invoke("${cmd}")`).call<T>(cmd, args, opts);
    },

    async listen<T>(busName: string, cb: (payload: T) => void): Promise<UnlistenFn> {
      // Dotted on the wire: a socket stream has no reason to hyphenate, which
      // is the whole reason the mapping lives in the transport.
      return require(`listen("${busName}")`).subscribe<T>(toWireName(busName, 'socket'), cb);
    },

    async emitTo<T>(_label: string, _busName: string, _payload: T): Promise<void> {
      // There are no windows to address. Routing across windows is a Tauri
      // webview concept, and faking it over a socket would mean inventing a
      // window registry the daemon has no use for.
      throw new TransportCapabilityError('daemon-ipc', 'emitTo (window-to-window routing)');
    },

    async sandboxRoot(): Promise<string | null> {
      const answer = await require(`sandboxRoot (${DAEMON_SANDBOX_ROOT_METHOD})`).call<string | null>(
        DAEMON_SANDBOX_ROOT_METHOD,
      );
      return normalizeRoot(answer);
    },
  };
}
