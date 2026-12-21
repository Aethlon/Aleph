# `HaruTransport` — the IPC seam

One contract, three implementations. A call site names a **command** and a
**bus name**; it never names a wire format. Whether those travel over Tauri IPC,
a local socket, or an in-process mock is this layer's business.

## The contract

`types.ts`. Eight members:

| Member | Contract |
|---|---|
| `id` | `'tauri-inproc' \| 'daemon-ipc' \| 'mock'`. Cheap, stable, loggable. |
| `isAvailable()` | Synchronous capability probe, never a health check. |
| `invoke<T>(cmd, args?, opts?)` | `cmd` forwarded byte-for-byte, `plugin:*` included. `args` defaults to `{}`. |
| `listen<T>(busName, cb)` | Accepts **either** name form. Callback gets the bare payload, no Tauri event envelope. |
| `emitTo<T>(label, busName, payload)` | Window-to-window. Rejects on transports without windows. |
| `convertFileSrc?(path)` | Optional. Absent means "this transport cannot serve assets". |
| `sandboxRoot()` | Server-authoritative where a server exists. `Promise`, not a sync read — see below. |
| `capabilities` | `{ windowControl, windowCreation, dialog, pluginPassthrough }`. |

Errors are typed so a `catch` can tell a transport fault from a backend one:
`TransportError` → `TransportUnavailableError`, `TransportCapabilityError`,
`TransportTimeoutError`.

## Swapping the implementation without touching call sites

`vite.config.ts` aliases the specifier itself:

```ts
resolve: { alias: [{ find: /^@tauri-apps\/api\/core$/, replacement: r('./src/lib/transport/shim-core.ts') }] }
```

`shim-core.ts` is a drop-in replacement for `@tauri-apps/api/core` that
dispatches through `getTransport()`. So all 68 importing files, 301 commands,
the 4 dynamic `await import('@tauri-apps/api/core')` sites and the one global
assignment in `agent-window/boot.tsx:28` are already behind the seam **with no
source edit at all**. The diff that proves it:

```diff
- import { invoke } from '@tauri-apps/api/core';
+ // unchanged — the alias resolves this to lib/transport/shim-core.ts
+ import { invoke } from '@tauri-apps/api/core';
```

The alias is an exact-match RegExp, not a string prefix, so
`@tauri-apps/api/event`, `/window`, `/webview`, `/webviewWindow` and `/app` are
untouched.

`index.ts` is the future-proof seam, for the day you would rather be explicit:

```diff
- import { invoke } from '@tauri-apps/api/core';
+ import { invoke } from '@/lib/transport';   // or the relative path; `@/` has no alias
```

Both spellings work today. Nothing in `src/` outside this directory has to
change to make the second one available, which is the point.

`vi.mock('@tauri-apps/api/core', …)` keeps working **unchanged** in all 30 test
files, because Vitest resolves the mock path through the same alias. This is
the load-bearing property and it is asserted in
`__tests__/shim.test.ts` from both directions (a mock on the bare specifier
reaches a bare-specifier import; the shim's export surface covers every name
the codebase imports — currently exactly `invoke` and `convertFileSrc`).

### Two things deliberately not aliased

- **`@tauri-apps/api/event`.** 15 files, 27 `listen()` sites, mocked in 17
  files. Those callbacks receive Tauri's `{ event, id, payload }` envelope;
  `HaruTransport.listen` hands over the bare payload. Aliasing the specifier
  would change 27 callback signatures, so the event migration is a separate,
  reviewable step. Start with `harness-bridge.ts` and `worldStore.ts`: they are
  hand-maintained name tables that the transport's name normaliser would delete
  outright. Then the four ad-hoc wrappers (`agentRunStore.ts:159`,
  `windowAgent.ts:322-327`, `orchestrator.ts:30`, plus the three duplicated
  `__TAURI_INTERNALS__` probes at `harness-bridge.ts:93`, `worldStore.ts:45`,
  `windowAgent.ts:96`).

  Note that `event.js` imports the real `core.js` by the **relative** path
  `./core.js`, which an alias cannot match — so Tauri's own `listen`/`emit`
  still reach `__TAURI_INTERNALS__` directly. That is harmless today (both
  paths terminate at the same function) and is precisely why the event
  migration is not a one-line change: it is not the same code path.

- **Window / dialog modules.** See the capability list below.

## Event-name normalisation

Tauri v2 forbids `.` in event names, so the backend rewrites
`session.tool.blocked` → `session-tool-blocked` before emitting
(`apps/desktop/src-tauri/src/events.rs::to_tauri_name`). The rewrite is `replace('.', '-')`
and **nothing else**:

| Bus name | Tauri wire name | Socket wire name |
|---|---|---|
| `session.tool.blocked` | `session-tool-blocked` | `session.tool.blocked` |
| `session.tool.approval_pending` | `session-tool-approval_pending` | unchanged |
| `haru:search.hits` | `haru:search-hits` | unchanged |
| `agent-stream:error` | unchanged | unchanged |
| `pty-data-<id>` | unchanged | unchanged |

Colons and underscores are **load-bearing**. Rewriting `haru:search.hits` to
`haru-search-hits` looks like a search that returned nothing; rewriting
`approval_pending` to `approval-pending` looks like an agent that never asked
for permission. Both fail silently — `listen()` resolves with a clean
unsubscribe function and never fires.

`wire-names.ts` owns the mapping. `listen()`/`emitTo()` accept **either** form
and normalise, because 27 existing call sites already pass the hyphenated Tauri
spelling and demanding the canonical one would be exactly the rewrite this
abstraction exists to prevent. The reverse (`toBusName`) consults the registry
mirror in `lib/agent/stream/event-names.ts` and **never guesses**: a hyphenated
name that is not a known wire spelling of a dotted bus name is passed through
untouched, because blanking `-` for `.` would corrupt the dynamic families
(`pty-data-abc123`) whose ids are embedded in the name. Both directions are
idempotent.

## `plugin:*` passthrough

A `plugin:<name>|<command>` string is a command whose name happens to look like
that, so the Tauri transport forwards it untouched and
`capabilities.pluginPassthrough` is `true`.

Two call sites depend on this today — `components/SlidePanelViewer.tsx:83,107`
invoke `plugin:opener|open_path` directly instead of going through
`@tauri-apps/plugin-opener`. The daemon transport **refuses** it, with
`TransportCapabilityError`, before the connector is consulted, so the error
names the missing capability rather than a connection failure. Those two buttons
are the canary: they are what a daemon migration has to solve first (redirect to
a `viewer_open_external` command on the daemon, or disable the button when
`capabilities().pluginPassthrough` is false).

## `sandboxRoot` migration note

`lib/api/files.ts:97-100` reads a Zustand store:

```ts
export function sandboxRoot(): string | null {
  const root = useHaruStore.getState().currentProject?.path || useStore.getState().currentDir;
  return root && root.trim() ? root : null;
}
```

That is a **client-side** value, and the Rust side only enforces the sandbox
when `sandboxRoot` is present as an argument. A remote daemon cannot enforce a
root the client chose, so this accessor is the one place the transport is
genuinely server-authoritative. The Tauri implementation duplicates those three
lines (importing the original would be a cycle: `files.ts` → `@tauri-apps/api/core`
→ shim → selection → tauri) and the stores are loaded with a dynamic `import()`
for the same reason. The daemon implementation asks the endpoint
(`haru_sandbox_root`) and deliberately does **not** fall back to the client
store — a fallback would restore the exact trust inversion being removed.

**The future codemod, when `files.ts` is next touched by its owner:**

```diff
- export function sandboxRoot(): string | null {
-   const root = useHaruStore.getState().currentProject?.path || useStore.getState().currentDir;
-   return root && root.trim() ? root : null;
- }
+ export async function sandboxRoot(): Promise<string | null> {
+   return getTransport().sandboxRoot();
+ }
```

and at each of the 8 `fs_*`/`viewer_*` call sites that pass it:

```diff
- return invoke('fs_write_file', { path, content, sandboxRoot: sandboxRoot() });
+ return invoke('fs_write_file', { path, content, sandboxRoot: await sandboxRoot() });
```

That is **not** zero-change: the accessor becomes async, so the 8 call sites in
`files.ts`, `search.ts`, `tasks.ts`, `skills.ts`, `orchestrator.ts`,
`contextCache.ts`, `agent/context.ts` and `agent/plan-store.ts` must `await` it.
It is the minimal alternative, and the reason it is written down here rather than
done: `files.ts` is not this change's file. The seam that makes it possible —
a `sandboxRoot()` on the transport that a daemon can serve — exists now.

## Tauri-only capabilities: what will never move

These are the call sites a daemon migration has to solve on purpose. `daemon.ts`
reports all four as `false`.

| Capability | Call sites | Why it cannot move |
|---|---|---|
| `windowControl` | `components/WindowControls.tsx:25,30,43`, `AppShell.tsx:864-865`, `agent-window/chrome/Chrome.tsx:93-95`, `boot.tsx:95` | A daemon has no window. Minimise/maximise/close are native chrome. |
| `windowCreation` | `lib/windowAgent.ts:200,208` (`WebviewWindow`) | A second webview is a webview concept. A daemon serves a protocol, not a renderer. |
| `dialog` | `@tauri-apps/plugin-dialog` | Native open/save pickers. Needs a Tauri-mediated command, or an HTML `<input type=file>`, which is a different UX. |
| `pluginPassthrough` | `SlidePanelViewer.tsx:83,107` | The daemon has no plugin runtime. Needs a first-class command. |
| `convertFileSrc` | `SlidePanelViewer.tsx:87` | The `asset:` protocol is a webview capability. A daemon would need an authenticated HTTP file route. |
| `emitTo` | `windowAgent.ts` cross-window traffic (8 call sites) | Window-to-window routing. Would become a daemon-mediated topic broadcast. |

Also out of scope for a socket transport, and flagged as webview-only in
`event-names.ts`: the LSP, indexer and system-telemetry event families. They
depend on a live webview session and have no meaning to a daemon process.

## Status of each implementation

| | `tauri-inproc` | `daemon-ipc` | `mock` |
|---|---|---|---|
| `invoke` | live | **rejects** (`TransportUnavailableError`) | records, answers `null` |
| `listen` / `emitTo` | live | rejects | inert |
| `sandboxRoot` | live (client store) | requests `haru_sandbox_root` | `null` |
| `convertFileSrc` | live | absent | absent |
| selectable via | default | `VITE_HARU_TRANSPORT=daemon` | `VITE_HARU_TRANSPORT=mock` / `setTransport('mock')` |

`daemon.ts` is a skeleton with no connector: every method rejects with a typed,
catchable error in a microtask rather than hanging, and the protocol it will
speak (JSON-RPC 2.0 over the local socket, plus an SSE/WebSocket event stream
with a `Last-Event-ID` resume cursor) is documented in that file. It is not a
working transport and does not pretend to be one.
