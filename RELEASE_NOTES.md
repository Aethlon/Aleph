# Unreleased - next release

This revision wave: the agent runtime is now one kernel, the frontend draws
from one set of canonical packages, and Prototype gives you a live place to
build and inspect UI with the agent.

## ARK agent kernel

- The agent loop and provider streaming now live in one ARK kernel, so primary
  runs, sub-agents and delegated work share the same execution path.
- The kernel integrates memory, instruction handling and quality checks: a
  run's context, the rules it follows and its final outcome are owned in one
  place instead of being re-assembled by each caller.

## Prototype workspace

- **Prototype** is a live component workspace in the right panel: ask the agent
  for a change, see the preview, and inspect the result without leaving the
  thread. Open it from the rail with Ctrl+Alt+D; it works against the current
  project root.

## Canonical packages

- Shared UI, motion, workbench, markdown, settings, command and agent-ui code
  now lives in one canonical package tree, so the same component looks and
  behaves the same in the IDE, the agent window and Settings.
- UI primitives, diff rendering and syntax highlighting were consolidated onto
  those packages, removing duplicate implementations and keeping themes
  consistent across every surface.

## Notes

- This entry describes the unreleased source tree for the next release.
  Installers, the updater manifest and signatures are produced by
  `scripts/build-release.ps1` when the release is built; nothing is published
  automatically.
- Windows x64 remains the tested platform for this wave.

---

# HARU 0.1.0

HARU's first production-hardening release focuses on the part you feel every
minute: the editor.

## Editor

- Monaco-based editing with token-driven themes (16 built-in), ligatures,
  minimap, sticky scroll, bracket guides and inline diagnostics (Error Lens).
- Vim mode is built in and lazy-loaded, so it costs nothing until you enable it.
- Breadcrumbs, document symbols, git blame in the gutter, changed-line marks and
  breakpoint decorations each keep their own layer, so they never erase each
  other.
- Format Selection works over a range, and Format on Save is per-language.
- Completion items resolve their full documentation, detail and deferred edits
  when you focus one, instead of showing only the initial payload.

## Language servers

- One-click installs for the common servers: self-managed downloads for Rust,
  Python, C/C++ and C#, and a private npm store for TypeScript, JavaScript,
  JSON, HTML, CSS, Markdown, YAML, SQL, PHP, Vue, Svelte, Shell and more.
- TypeScript is pinned to 5.9.3 and HARU supplies `tsserver.path`, because the
  TypeScript 7 npm package no longer ships `lib/tsserver.js`. TypeScript and
  JavaScript start reliably in projects with no local `node_modules`.
- TOML uses the standalone Taplo binary as `taplo lsp stdio`. The npm
  `@taplo/cli` package is the formatter only; HARU now says so instead of
  timing out on it.
- Toolchain checks use the version flag each tool accepts (`go version`,
  `gopls version`, `java -version`), so an installed Go no longer looks broken.

## Workspace UI

- The workspace is now a **single borderless surface**: flat header and footer
  strips on the window background, 1px hairline separators between panes, no
  dock-card rings or shadows in the shell. Elevation is reserved for popovers
  and dialogs.
- The activity rail is ~60px with 20px glyphs at a uniform 1.5px stroke, inset
  by a ~10px gutter in a ~38px tile. The active view is a filled accent tile
  with an inset ring, and it clears as soon as the side pane collapses.
- The file tree uses 28px rows, 18px file/folder glyphs and a wider row rhythm
  so dense projects stay scannable without feeling cramped. Its header now
  carries new-file, new-folder and refresh actions.
- The titlebar now has a searchable **project switcher** (search, current-project
  check, path, Open folder, project hub) and a centred **file search** control,
  with a clear gap before the window controls.
- **Files, Insight and the other sidebar views stay in the sidebar** and cannot
  expand. **Git and Memory are full-view only** and always cover the editor;
  chat can stay open beside them or collapse so the view fills to the right edge.
  The workspace header and footer remain visible.
- The Monaco work area sits on a rounded 10px canvas with a small gutter, so the
  code surface reads as one deliberate work area without a border or shadow.
- The home screen is a rounded dashboard sheet with a large centred **Haru**
  wordmark and a flat project table (monogram, name, path, last modified). Its
  rail-like frame and bottom-left settings control replace the old toolbar.
- **Database & SQL** and **Docker** are full-workbench view tabs launched from
  the rail. They cover the editor/terminal, keep the header/footer, and are
  enabled or hidden in Settings → Extensions → Built-in tools.
- Git now uses a flat branch toolbar and borderless tabs with an accent
  underline; file rows reveal stage/discard actions on hover and are keyboard
  operable. The terminal uses a surface tab strip, accent active tab and
  hover-revealed close controls.
- Sidebar and full-view panels open and close on a 400ms smooth ease.
- **Settings** is a full page with a Back control, a 280px section list and a
  fluid detail pane, with smooth reveal transitions and no card chrome.
- Titlebar panel toggles now show a pressed accent tint, ring and underline.
- Rail tooltips render in a portal above every pane instead of being clipped by
  the side-panel container.
- The terminal header keeps its config menu and maximize/restore control, and
  resizing no longer rewraps the prompt on every intermediate width.
- The UI face is self-hosted Inter; the editor keeps JetBrains Mono.

## Workspace tools

- **TODO / FIXME explorer** scans the project for TODO, FIXME, HACK and XXX,
  groups hits by file, and jumps to the line.
- **Bookmarks**: Ctrl+Alt+K toggles, Ctrl+Alt+Shift+Up/Down walks marks, and the
  Bookmarks view lists every mark with jump/remove actions.
- **Test explorer** runs the project's own tooling (`cargo test`, Vitest,
  pytest, `tsc`, `cargo check`, ESLint) and turns the diagnostics into a
  navigable result list.
- **Docker explorer** lists containers, images, volumes, networks and compose
  services, with start/stop/restart and log actions.
- **Resource monitor** consumes the backend `sys-metrics` stream and session
  summary, including memory-pressure alerts.
- **Scratchpad** creates a persistent virtual Markdown buffer from the command
  palette.
- **Git branches** can now be renamed or deleted from the branch switcher, and
  remote branches are listed alongside local ones.
- The file explorer gained **Move to Folder…**, sharing the rename pipeline so
  open tabs and dirty buffers follow the file.
- **Restricted mode**: workspaces without explicit trust show a dock banner;
  agent requests and the test runner stay disabled until **Trust workspace** is
  selected.

## Database

- **SQLite and PostgreSQL explorer** with connection profiles, a schema tree
  (tables, columns, indexes, foreign keys), a Monaco SQL editor, `Ctrl+Enter`
  execution and a result grid. Connections default to read-only; writes are
  opt-in per profile. PostgreSQL passwords are AES-GCM encrypted in
  `~/.haru/databases.json` and never cross IPC. TLS certificates are verified
  by default, with an explicit per-connection opt-in for self-signed servers.

## DevOps

- **Docker**: container terminal (`docker exec`) alongside the existing
  start/stop/restart/logs actions.
- **GitHub Actions**: run list with status, branch, event and a browser link.
  Uses `GITHUB_TOKEN`/`GH_TOKEN` when present for private repositories.
- **SSH**: host profiles, SSH terminal, remote directory browser, file
  preview/save and remote command runner. Passwords are never stored; the
  system OpenSSH client handles keys and known hosts.
- **Port forwarding**: managed `ssh -L` tunnels with start/list/stop.
- **Environment manager**: edit, save, delete and run project environment
  profiles from the DevOps cockpit.

## Editor AI

- Inline AI overlay for the current selection: explain, refactor, generate
  tests, generate documentation and edit-with-AI. The proposal is shown before
  it touches the buffer; Apply/Insert is explicit.
- Manual **Complete at Cursor** for a one-off continuation; automatic ghost
  text remains a future setting.

## Terminal and workflow

- Terminal keystrokes are coalesced and flushed on Enter/Ctrl-C, keeping large
  pastes responsive; WSL distro strings are parsed correctly.
- Shared keyboard shortcuts, chord recording in Settings, conflict warnings, and
  working session/tab/shell actions.
- `lsp_doctor` plus “Copy diagnostics” for one-paste LSP troubleshooting.

## Notes

- Windows x64 is the tested platform for this release.
- The updater manifest and signed bundles are generated by
  `scripts/build-release.ps1`; keep the minisign private key backed up offline.
