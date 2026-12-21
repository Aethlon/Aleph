# Terminal and intellisense: what exists, what is missing, what to do

An audit of both surfaces, with the plan that follows from it. Every claim cites
the code it came from.

---

# Terminal

## What is already there

More than it first appears. Not missing:

PTY spawn (ConPTY via `portable-pty`), shell detection including per-distro WSL,
a 12-PTY user quota, scrollback (1K–50K), split panes (max 4), tabs, cwd tracking
via OSC 7, env profiles, shell integration (OSC 133) for PowerShell/bash/zsh,
exit-code capture, background tasks, bell suppression, session
persistence/restore, a command palette, run-and-handoff from chat, a
`terminal_search` backend command, ConPTY tree-kill, and a WebGL renderer.

Also handled carefully: unicode/wide-char via a custom `wcwidth` table, and
multibyte sequences split across reads via `Utf8Stream`.

## The gaps that actually hurt

**1. No file links, no OSC 8 — the single most-missed terminal feature.**
`cargo check` errors, `tsc` output, `rg` results and the agent's own paths are
all unclickable. `WebLinksAddon@0.9.0` is loaded, but that version registers
only `WebLinkProvider` (http/https regexes) — there is no `OscLinkProvider` in
0.9.0, so OSC 8 is inert. The default handler is `window.open()`, which in a
Tauri webview spawns a stray window.

Fix: bump to `^0.11.0` for `OscLinkProvider`, and add a `file:line:col` regex
provider that opens through the editor. *S* for OSC 8 alone, *M* with the file
provider.

**2. Every keystroke is its own IPC, unordered.**
`TerminalInstance.tsx:660-662` calls `terminalWrite` per `onData` with no
batching and no ordering guarantee; resizes are the same. Tauri dispatches each
invoke independently to the blocking pool, so **two rapid writes can complete out
of order**, and dragging a split divider (a ResizeObserver per frame) can leave
the PTY at whichever resize *landed* last rather than the one *sent* last.

Fix: coalesce input on a short timer (8–16 ms) and flush immediately on `\r`;
give resizes a monotonic sequence number the backend drops stale values for. *S*.

**3. WSL terminals are second-class.** `detect_available_shells` returns
`"wsl.exe -d Ubuntu"` as a single `path` string, which reaches
`CommandBuilder::new(&shell_exe)` as one program token. Three consequences, all
in code: `shell_integration.rs:63` does `shell.rsplit(['/','\\'])` which leaves
`"wsl.exe -d Ubuntu"` intact → no OSC 133 for any WSL shell; the OSC 7 filter
compares a WSL cwd against a Windows root → the cwd badge never updates; and a
Windows path is passed as `cwd`, which `wsl.exe` cannot enter, so it silently
starts in `~`. Fixing it properly means a structured `{program, args}` shell spec
threaded through the tab type — *M*, and a wire-shape change.

**4. One global mutex guards every terminal.** `zed_terminal/mod.rs:494-505`
holds `sessions: Mutex<HashMap<..>>` across a blocking `write_all`/`flush`, and
`drain_all` holds it across a `taskkill` spawn. One stalled ConPTY freezes
input, search and kill for **every** open terminal. *M* — `TerminalSession` holds
non-`Clone` boxed handles, so the fix is structural.

**5. All tabs stay mounted and hold PTY slots.** `TerminalPanel.tsx:1129-1137`
maps `terminalTabs` rather than `visibleTabs`, so hidden tabs keep live PTYs.
With `MAX_USER_PTYS = 12` and 4-way splits, invisible terminals can exhaust the
quota and make the *visible* one fail to start.

## Already fixed in this pass

- **`runTaskInTerminal` typed into the wrong terminal.** `runHandoff.ts` read
  `store.activeTerminalTabId` from a zustand snapshot taken *before* an await;
  `set` replaces the state object, so the reference was stale and the command
  went to the previously-active terminal while the new tab stayed empty. Every
  "run this in a terminal" path was affected. Its test could not catch it
  because the harness mutated one long-lived object instead of replacing state
  like a real store — that fixture is now honest and the test fails on the old
  code.
- **Env profiles were permanently inert.** The seeder passed
  `hasFile: () => false`, so the fallback was always `[]` and the palette's
  entire "Run a task" group could never populate, despite a complete 331-line
  model with 41 passing tests. It now uses the existing `fs_exists` probe, seeds
  only when the key is *absent* (distinguishing absent from corrupt), and
  persists — which also gave `saveEnvProfiles` its first production caller.

## Dead code worth deleting

`terminal_search`, `terminal_list` and `ScrollbackBuffer::search` have no
production callers (xterm's own search is better), and `session.rows`/`cols` are
written once at spawn and never read again — so nothing has a source of truth for
"current PTY size".

---

# Intellisense

## What is already there

Present: completion (with trigger chars and snippet support), hover, **signature
help**, **inlay hints**, semantic highlighting (with a resultId cache and
server-initiated refresh), document symbols / outline / breadcrumbs, workspace
symbol search, all four goto modes, occurrence highlight, rename, code actions
and quick fixes, diagnostics (markers, panel, code lens), document formatting
with format-on-save, folding, and server auto-restart and auto-install.

Signature help and inlay hints are the two people most often assume are missing
when they are not — both ship.

## The most misleading thing in this area

**`apps/desktop/src/lib/lsp/cm6LspPlugin.ts` was 399 lines of dead code posing as a
second editor path.** It had zero importers, zero tests, and the only
`@codemirror/view|state|autocomplete` imports in the entire `src/` tree. Monaco
is the only editor.

It was ranked the top intellisense gap not because it broke anything but because
*every future decision about intellisense gets reasoned about against a mental
model of two paths, when there is one*. It was also subtly wrong in ways that
would mislead anyone who copied it: `createLspCompletionExt` set `from:
context.pos` (dropping the typed prefix, so CM6 filtering would never match),
typed `item.kind` as a `String` where CM6 wants a `type` string, and
`createLspDiagnosticPlugin` hardcoded Tokyo Night hexes instead of theme tokens.
Now deleted, along with the three `@codemirror/*` packages it alone pulled in.

Monaco's own `didChange` debounce (200 ms, per path, flushed on unmount) is in
`MonacoEditor.tsx:785-794`, not `monacoSetup.ts` — so the deletion traded nothing.

## Fixed in this pass — completion was being crippled by the backend

The audit found the frontend mapping ignored the server's `textEdit` range and
most item fields, then discovered why: **the backend DTO never carried them.**
`zed_lsp::CompletionItem` was exactly `label`, `kind`, `detail`,
`documentation`, `insert_text` — and `tauri_adapter.rs` read only those five off
the server's JSON, discarding `textEdit.range`, `additionalTextEdits`, `sortText`,
`filterText`, `preselect` and `insertTextFormat`.

That is a real bug with user-visible symptoms:

- snippet placeholders (`${1:name}`) landed at the wrong offsets,
- auto-import suggestions lost their edits — `additionalTextEdits` *is* how
  auto-import arrives, so the suggestion arrived without the import,
- server ranking was discarded, so the editor's own fuzzy order beat the
  server's — the wrong one on a large project.

The DTO now carries all of it, and the frontend type declares it (the mapping
code already read via a casing-tolerant `field()` helper, so it needed the types
rather than new logic). Snippet handling works today via the existing `${n}`
grammar sniff.

## The gaps that remain

**1. `window/showMessage` is discarded, and `workspace/configuration` is
refused.** `apps/desktop/src-tauri/src/lsp/mod.rs:508-513` forwards only `window/logMessage` and
`telemetry/event`; `window/showMessage` is how rust-analyzer and tsserver say
"indexing…", "install the toolchain", "config invalid". Server→client *requests*
answer `-32601` for everything but four methods — including
`workspace/configuration`, so rust-analyzer and gopls run with empty
configuration. `client/registerCapability` is answered `null` and the
registration discarded, so dynamic registration silently does nothing. This is
*the* first thing to fix: it is the single most useful diagnostic when
intellisense misbehaves. *S* (needs the `apps/desktop/src-tauri/src/lsp/**` constraint lifted).

**2. Call hierarchy and type hierarchy are absent** — both classic expectations,
and rust-analyzer and gopls implement both fully. *L*, and it needs generic
request routing built first (see below). `EditorFindUsages.tsx` already exists to
reuse for the UI.

**3. No `completionItem/resolve`.** Every doc string rides along in every
response. Needs `resolveSupport` in the client capabilities *and* the item's
`data` echoed back verbatim — the current mapping drops `data`, so a resolve
would return nothing. Largest completion-latency win on rust-analyzer/tsserver.
*S*.

**4. Selection range, range formatting, `prepareRename`** — all absent, all
cheap, all expected. Selection range is a nested chain that must be flattened
into Monaco's array. Note a range-format must **not** go through
`applyWorkspaceEdit`, which batches closed-file writes and a format-selection is
always an open model.

**5. Code lens is non-interactive by design** (`command.id: ''`, with a comment
saying a clickable lens with no action is a lie). `EditorFindUsages` exists;
wiring it means registering a real command first, since the standalone Monaco
build has no such action.

**6. Diagnostics cap is 500 per publish with no severity filter** — one
generated file can starve real errors.

---

# Plan, ordered by impact per unit of effort

Do first:

| # | Item | Surface | Effort | Gotcha |
|---|---|---|---|---|
| 1 | Forward `window/showMessage`, answer `workspace/configuration` | IDE | S | `reply_to_server_request` holds `LSP_MANAGER.lock()` across the write; answering configuration reads user config under that lock |
| 2 | OSC 8 + `file:line:col` link provider | Terminal | S–M | 0.9.0's default handler is `window.open()` → stray window in the webview; `WebLinksAddon` must load *after* `term.open` |
| 3 | Coalesce input + sequence resize writes | Terminal | S | Must not delay a lone Enter — flush on a short timer *and* immediately on `\r` |
| 4 | `completionItem/resolve` | IDE | S | The item's `data` must be carried through or every resolve returns nothing |
| 5 | Unmount hidden tabs' PTYs | Terminal | S | Cheapest fix for the invisible-PTY-quota failure |

Then: format-selection + `prepareRename` (S each) · selection range (S) · call
hierarchy (L, needs request routing) · type hierarchy (M, reuses the call
hierarchy shell) · WSL shell spec (M, wire-shape change) · per-session mutex (M,
structural) · clickable code lens (S) · terminal per-project defaults + run-on-save (M).
