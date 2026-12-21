# HARU feature status

Static status of the feature list, kept next to the code so the next pass does
not re-audit the same ground. “Implemented” means wired end-to-end; “Partial”
means a real slice exists but a listed capability is still missing.

Last updated: 2026-11-10.

| # | Category | Implemented | Partial | Missing | Implemented now |
|---:|---|---:|---:|---:|---|
| 1 | Editor Core | 14 | 1 | 0 | editor, tabs, split panes, toolbar, minimap, breadcrumbs, sticky scroll, multi-cursor, folding, brackets, auto-indent, format-on-save, diff, inlay hints |
| 2 | File Management | 10 | 0 | 0 | explorer, tree, search, create, rename, delete, **move to folder**, watcher, icons, workspace manager |
| 3 | Code Intelligence | 16 | 0 | 0 | full LSP suite incl. completion, hover, definition, references, diagnostics, quick fixes, refactoring, signature help, outline, semantic highlighting, type/call hierarchy, workspace symbols, import resolution |
| 4 | Navigation & Search | 8 | 0 | 0 | palette, quick open, go to line, symbol search, global search, find/replace, **bookmarks**, **TODO/FIXME explorer** |
| 5 | Terminal | 4 | 0 | 0 | integrated terminal, tabs, manager, shell integration |
| 6 | Debugging | 5 | 1 | 0 | debug panel, variables, call stack, console, DAP |
| 7 | Git & Version Control | 7 | 0 | 0 | source control, diff, history, **branch manager**, commit, conflicts, staging |
| 8 | AI Assistant | 11 | 5 | 0 | chat, **inline assistant**, agent mode, context engine, tools, history, prompt library, **explain**, **refactor**, **test generator**, **docs generator**; completion is manual, not ghost text |
| 9 | AI Agent System | 8 | 4 | 0 | orchestration, planning, queue, retrieval, indexing, memory, permissions, multi-agent |
| 10 | Advanced AI | 4 | 1 | 0 | symbol retrieval, dependency graph, compression, reversible edits |
| 11 | Extensions | 2 | 1 | 1 | manager, registry |
| 12 | Project Management | 4 | 1 | 1 | project manager, tasks, launch config, session restore |
| 13 | Testing | 2 | 1 | 2 | **test explorer**, **runner** |
| 14 | DevOps | 6 | 0 | 0 | **Docker explorer**, **container terminal**, **GitHub Actions**, **SSH terminal + SFTP browser**, **port forwarding**, **environment manager** |
| 15 | Database | 4 | 0 | 0 | **SQLite + PostgreSQL explorer**, **SQL editor**, **schema tree**, **results grid** |
| 16 | Productivity | 2 | 1 | 1 | session management, **scratchpad** |
| 17 | Collaboration | 0 | 0 | 4 | — |
| 18 | UI/UX | 7 | 1 | 0 | rail, sidebar, status bar, bottom panel, notifications, themes, shortcuts |
| 19 | Performance | 4 | 1 | 1 | workers, indexing, caching, lazy loading |
| 20 | Security | 1 | 3 | 0 | permission manager |
| 21 | Monitoring | 1 | 2 | 1 | **resource monitor** |
| 22 | Remote Development | 0 | 1 | 4 | debug attach only |
| **Total** |  | **120** | **24** | **15** | **159 tracked** |

## Implemented in the current wave

- **File move**: `Move to Folder…` in the explorer uses the same move pipeline
  as rename, so dirty buffers and open tabs follow the file.
- **Bookmarks**: persisted store, line decorations, `Ctrl+Alt+K`,
  `Ctrl+Alt+Shift+Up/Down`, and a Bookmarks view.
- **TODO / FIXME explorer**: project-wide scan for TODO/FIXME/HACK/XXX with
  per-file grouping and line navigation.
- **Test explorer**: runs the project's own `cargo test`, Vitest, pytest,
  `tsc`, `cargo check` and ESLint through the Rust validator; navigable
  diagnostics and raw output.
- **Docker explorer**: containers (start/stop/restart/logs), images, volumes,
  networks and compose services.
- **Resource monitor**: consumes the backend `sys-metrics` and
  `resource-alert` streams plus the session summary.
- **Scratchpad**: persistent virtual Markdown buffers from the command palette.
- **Branch manager**: rename/delete, remote branch list, alongside switch/create.
- **Workspace trust**: restricted-mode banner, trust action and agent/test
  gating.
- **Build fix**: monaco-vim is served through a Vite compatibility plugin and
  ships as its own lazy chunk.
- **Database**: SQLite and PostgreSQL connection profiles, schema tree with
  columns/indexes/foreign keys, Monaco SQL editor, read-only/write toggle,
  result grid and `Ctrl+Enter` execution. PostgreSQL passwords are encrypted at
  rest and never returned to the frontend.
- **DevOps**: GitHub Actions run list, SSH host profiles, SSH terminal, remote
  directory browser/file preview/save, remote command runner, managed SSH
  tunnels and an environment-profile editor/runner.
- **Editor AI**: inline assistant with prompt + diff-style result preview,
  explain, refactor, test generation, documentation generation and manual
  completion-at-cursor. Results are applied only by an explicit action.

## Next gaps

- Testing: coverage and test debugger.
- Database: materialized views are not listed in the schema tree; no visual
  schema designer or server-side query cancellation yet.
- DevOps: CI job/step detail (run list only), SFTP is a minimal read/write
  browser over `ssh`, and tunnel processes are not auto-restarted.
- Collaboration and remote workspace remain server-backed work.
- AI Assistant: automatic ghost-text completion (current completion is
  manually triggered), richer diff review and context attachments.
- Extensions: executable host and marketplace.
- Monitoring: network inspector.
