# Extensions: design

Status: proposed. This is the shape, and why. Implementation notes at the bottom
flag what is deliberately out of scope for v1.

## The problem with the obvious design

HARU hand-integrates every language. Adding Rust support meant writing an
`LspServerConfig` entry, a Monaco language registration, a theme, and a set of
snippet tables — all in this repo, all hardcoded. Keybindings, commands and
snippets are the same story: they live in TypeScript arrays, so a user cannot add
one without a rebuild.

VS Code solves this with an extension host running Node. That is not available
here: we cannot assume Node on a user's machine, and bundling a JS engine into
the Rust binary is a large dependency with its own security surface.

## What we are building instead

Two layers, in this order.

### Layer 1 — declarative extensions (v1)

An extension is a folder with a manifest and no executable code. It cannot
misbehave, so it needs no sandbox, no host process, and no IPC. Everything it can
do is bounded by what it declares.

```
extensions/
  my-lang/
    extension.json
```

```jsonc
{
  "id": "acme.rust-lang",
  "name": "Rust language support",
  "version": "1.0.0",
  "publisher": "acme",
  "engines": { "haru": "^0.1.0" },
  "activationEvents": ["onLanguage:rust"],
  "capabilities": ["lsp", "commands", "snippets"],
  "contributes": {
    "languages":  [{ "id": "rust", "extensions": [".rs"] }],
    "lspServers": [{
      "name": "rust-analyzer",
      "languageId": "rust",
      "command": "rust-analyzer",
      "args": [],
      "fileExtensions": [".rs"]
    }],
    "commands":   [{ "id": "acme.rust.newCargo", "title": "Rust: New Cargo Project" }],
    "snippets":   [{ "language": "rust", "path": "snippets/rust.json" }],
    "keybindings":[{ "key": "ctrl+alt+r", "command": "acme.rust.newCargo" }]
  }
}
```

**This is the whole of v1, and it is genuinely useful:** it turns "support a new
language" from a PR into a folder drop, and it is the substrate everything else
sits on.

### Layer 2 — a script host (v2, designed, not built)

An extension may add `"main": "dist/extension.js"` and then register commands
that execute JavaScript.

**Where it runs: the WebView, not a new process.** There is no runtime to install
and no IPC to secure. This is how VS Code's *web* extensions already work, and it
is the right trade for an IDE that ships as one binary.

**How it stays safe: the capability-scoped bridge.** An extension gets an `api`
object assembled from the `capabilities` it declares. An extension that did not
ask for `workspace.write` has no `api.workspace.writeFile` — the property is
absent, not merely refused. This reuses the permission model that
`docs/SWARM_AND_SUBAGENTS.md` describes, and it is the reason to build the
permission work first: the extension bridge and the sub-agent gate should share
one capability vocabulary.

Capabilities, deliberately coarse and few:

| Capability | Grants |
|---|---|
| `lsp` | contribute LSP servers |
| `commands` | contribute commands; may receive `api.commands.register` |
| `snippets` | contribute snippets |
| `keybindings` | contribute keybindings |
| `themes` | contribute themes |
| `read` | read workspace files |
| `write` | write workspace files |
| `shell` | run a terminal command |
| `network` | make HTTP requests |
| `mcp` | register MCP servers |

Anything not granted is unreachable. The manifest is the allowlist.

## Decisions

1. **Declarative v1 ships first and is independently useful.** A script host
   before the declarative layer would mean building capability enforcement for a
   system with no manifest to read.
2. **No JS engine dependency in Rust.** Layer 2 runs in the WebView.
3. **Capabilities are declared, never inferred.** An extension that declares
   `none` gets an empty bridge.
4. **`activationEvents` gate `main`.** A declarative extension has nothing to
   activate, so it is active whenever its contributions are consumed.
5. **The extension dir is user-visible and versioned by hand.** No registry
   server, no marketplace, no telemetry. A drop-in folder is the whole
   distribution story for v1.
6. **Extensions can add, not subtract.** HARU keeps its built-ins. A
   contribution overrides a built-in only on an exact id match, and the UI shows
   which contributions came from an extension.

## Where LSP servers fit today

`LspServerConfig` in `apps/desktop/src-tauri/src/lsp/mod.rs:46` is already a serializable,
self-contained record (`name`, `language_id`, `command`, `args`,
`file_extensions`, `initialization_options`, `enabled`). So contributing an LSP
server is a direct mapping, and `lsp_list_servers` already merges built-ins with
user config. v1 should let an extension contribute to that same list rather than
introduce a second source of truth — otherwise a user cannot tell whether
`rust-analyzer` is a built-in or an extension, and enable/disable stops making
sense.

## Not in v1

- Installing from a marketplace or `.harux` archive (unpack-a-folder is enough to
  prove the model; archives add signing and zip-handling problems for no gain yet)
- Extension-to-extension dependencies
- Remote/machine-specific install (an extension cannot ship binaries)
- Any code execution (that is v2)

## Open questions worth answering before v2

- Does the WebView host survive an extension that throws during activation?
- Should an extension's `commands` be able to invoke another extension's, or is
  that a privilege-escalation hole?
- Where does the extension's own logging go? There is a `frontend_logs` command
  already; extensions should share it rather than inventing a sink.

## Implementation status

Layer 1 is built. `apps/desktop/src-tauri/src/extensions.rs` parses and validates manifests,
serves the merged contributions, and merges contributed LSP servers into the one
list `lsp_list_servers` reads. On the frontend,
`src/lib/extensions/{api,commands,keybindings,languages,snippets}.ts` consumes
them: commands reach the palette registry, keybindings reach the key dispatcher,
languages are registered through the same `defineWordlistLanguage` path the
built-ins use (`registerExtensionLanguage` in `lib/editor/monacoSetup.ts`) and
their file extensions route to them, and snippet tables are read from the
extension folder into `lib/editor/snippets.ts`.

Two behaviours worth knowing about:

- **A language id that already exists is never replaced.** Decision 6 below says
  a contribution may override a built-in on an exact id match; the implementation
  is stricter than that on purpose, because for languages a silent override
  destroys the grammar rather than adding to it. `registerExtensionLanguage`
  reports the collision and the sync writes it to `~/.haru/logs`. This matters in
  practice: the design doc's own example contributes `rust`, which monaco's
  bundle already ships, so it registers nothing.
- **Withdrawing a language needs a restart; withdrawing snippets does not.**
  `monaco.languages.register` is one-way — there is no unregister — so disabling
  an extension stops its file extensions routing immediately, but the language id
  itself stays known to monaco until HARU restarts. Snippets go through a
  completion provider, which is disposable.

`contributes.themes` is still unconsumed, and needs a design decision first: see
the note at the end of this file.

## Open: `contributes.themes`

The capability exists on both sides and nothing consumes it. Wiring it is not a
matter of plumbing, because HARU's themes are a token contract rather than a
colour table: all 16 themes in `apps/desktop/src/styles/tokens.css` set the same set
of `--*` custom properties, every component reads only `var(--*)`, and
`lib/editor/monacoSetup.ts` derives the monaco theme from those resolved tokens
(with a WCAG contrast pass) rather than from a palette an extension could supply.

So a contributed theme has to answer questions no current code answers: does it
override one of the 16 whole themes, or only the editor? Does it have to define
every token (what happens to the ones it omits)? Is it monaco-only colours, or a
`var(--*)` block that would also have to satisfy the borderless surface ladder in
`docs/UI_STYLE_GUIDE.md`? Any of those answers is a new token scheme, and a theme
system that half-overrides the token contract would break theme switching for
every component — worse than having none. It wants its own design pass, not a
symmetric `consume(merged.themes)`.