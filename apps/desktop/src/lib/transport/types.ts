/**
 * The transport seam: one contract, three implementations.
 *
 * ## The problem this exists to solve
 *
 * The frontend reaches the Rust backend through `invoke()` from
 * `@tauri-apps/api/core` in 68 files (301 distinct commands) and through
 * `listen()` from `@tauri-apps/api/event` in 15 more, wrapped by five
 * different ad-hoc local bridges. Every one of those is hard-wired to the
 * Tauri IPC mechanism, so moving to a local socket daemon means editing
 * hundreds of call sites - which never happens, because the first file that
 * needs a daemon-specific tweak blocks the migration.
 *
 * ## The rule
 *
 * **A call site names a COMMAND and a BUS NAME. It never names a wire
 * format.** Whether those travel over Tauri's IPC, a unix socket, or an
 * in-process mock is the transport's business. `frontend/vite.config.ts`
 * aliases `@tauri-apps/api/core` to `shim-core.ts` so that rule holds today,
 * without a single call-site edit.
 *
 * ## Name spaces
 *
 * - **Bus name** - the protocol. Dotted (`session.tool.blocked`). Canonical.
 * - **Wire name** - what a given transport matches. Tauri forbids dots, so
 *   its wire form replaces `.` with `-` and nothing else
 *   (`session.tool.blocked` -> `session-tool-blocked`; `haru:search.hits` ->
 *   `haru:search-hits`, colons survive). A socket daemon uses the bus name
 *   verbatim. `wire-names.ts` owns the translation, and `listen()` accepts
 *   EITHER form so the 27 existing hyphenated call sites keep working.
 *
 * Mirrored from `backend/src/events.rs::to_tauri_name`; the frontend's
 * generated-style table is `lib/agent/stream/event-names.ts`.
 */

/** Detaches a subscription. Idempotent; calling it twice is a no-op. */
export type UnlistenFn = () => void;

/**
 * Per-call knobs.
 *
 * `headers` exists so the Tauri shim can be signature-identical to
 * `@tauri-apps/api/core` (whose third parameter is `InvokeOptions`). No
 * current call site passes it; it is here so adding one later is not a
 * breaking change to 68 files.
 */
export interface TransportInvokeOptions {
  /**
   * Reject with {@link TransportTimeoutError} after this many milliseconds.
   *
   * Does NOT cancel the in-flight request - the backend may still complete
   * it. A transport that can genuinely cancel (the daemon) should.
   */
  timeoutMs?: number;
  /** Forwarded verbatim to the Tauri IPC layer. */
  headers?: HeadersInit;
}

/**
 * What a transport can actually do.
 *
 * A socket daemon is a different machine with a different security model: it
 * has no window, no native dialog, and no plugin runtime. Anything gated on
 * these flags is a place where "swap the transport" is NOT a drop-in, and
 * pretending otherwise is how the migration gets discovered to be impossible
 * halfway through. See `capabilities` on each implementation.
 */
export interface TransportCapabilities {
  /** minimise / toggleMaximise / close / onCloseRequested on the main window. */
  windowControl: boolean;
  /** Spawning a second webview (`WebviewWindow`) at runtime. */
  windowCreation: boolean;
  /** Native file open/save pickers. */
  dialog: boolean;
  /**
   * Raw `plugin:<name>|<command>` strings.
   *
   * Two call sites depend on this: `components/SlidePanelViewer.tsx:83,107`
   * invoke `plugin:opener|open_path` directly rather than through the plugin
   * module. Those two buttons are the canary for this flag.
   */
  pluginPassthrough: boolean;
}

export type TransportId = 'tauri-inproc' | 'daemon-ipc' | 'cloud' | 'mock';

export interface HaruTransport {
  /** Which implementation this is. Stable, cheap, loggable. */
  readonly id: TransportId;

  /**
   * Whether this transport can serve calls *right now*.
   *
   * Cheap and synchronous by contract: it is a capability probe, not a
   * health check. `tauri-inproc` answers with the `__TAURI_INTERNALS__` probe
   * the codebase already uses in `harness-bridge.ts:93`, `worldStore.ts:45`
   * and `windowAgent.ts:96`; `daemon-ipc` answers false until a connector is
   * attached.
   */
  isAvailable(): boolean;

  /**
   * Run a backend command.
   *
   * `cmd` is passed through UNCHANGED, including the `plugin:<name>|<cmd>`
   * form - see {@link TransportCapabilities.pluginPassthrough}.
   */
  invoke<T>(cmd: string, args?: Record<string, unknown>, opts?: TransportInvokeOptions): Promise<T>;

  /**
   * Subscribe to a bus name.
   *
   * `busName` is canonical and dotted, but EITHER form is accepted and
   * normalised by the transport, because the 27 existing call sites already
   * pass hyphenated Tauri names. The callback receives the payload directly -
   * not Tauri's `{ event, id, payload }` envelope.
   */
  listen<T>(busName: string, cb: (payload: T) => void): Promise<UnlistenFn>;

  /**
   * Send a bus event to one window label. Window-to-window routing; a
   * transport without windows rejects with {@link TransportCapabilityError}.
   */
  emitTo<T>(label: string, busName: string, payload: T): Promise<void>;

  /**
   * Local file path -> loadable URL. Omitted entirely by transports that
   * cannot serve assets (the daemon), which is itself the signal that
   * `convertFileSrc` call sites need a real alternative.
   */
  convertFileSrc?(path: string, protocol?: string): string;

  /**
   * The project root every scoped `fs_*` / `viewer_*` command is contained
   * to, or `null` when nothing is open.
   *
   * Server-authoritative wherever a server exists. The Tauri transport reads
   * the client store (duplicating `lib/api/files.ts:97-100` rather than
   * importing it - that would be a cycle); the daemon asks the daemon, because
   * a client-side store cannot be the thing that enforces a sandbox.
   */
  sandboxRoot(): Promise<string | null>;

  readonly capabilities: TransportCapabilities;
}

/** Base class so `catch` blocks can tell transport faults from backend ones. */
export class TransportError extends Error {
  readonly transport: string;

  constructor(transport: string, message: string) {
    super(message);
    this.name = 'TransportError';
    this.transport = transport;
  }
}

/** No usable runtime: not in Tauri, or no daemon connector attached. */
export class TransportUnavailableError extends TransportError {
  constructor(transport: string, detail: string) {
    super(transport, `[${transport}] transport unavailable: ${detail}`);
    this.name = 'TransportUnavailableError';
  }
}

/** The transport itself has no path to the requested capability. */
export class TransportCapabilityError extends TransportError {
  readonly capability: string;

  constructor(transport: string, capability: string) {
    super(transport, `[${transport}] does not support ${capability}`);
    this.name = 'TransportCapabilityError';
    this.capability = capability;
  }
}

export class TransportTimeoutError extends TransportError {
  readonly cmd: string;

  constructor(transport: string, cmd: string, timeoutMs: number) {
    super(transport, `[${transport}] "${cmd}" timed out after ${timeoutMs}ms`);
    this.name = 'TransportTimeoutError';
    this.cmd = cmd;
  }
}
