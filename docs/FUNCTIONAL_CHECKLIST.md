# HARU Functional Checklist

Verification checklist + data-flow documentation for HARU's core subsystems:
indexing, dependency graph, LSP, tree-sitter parsing, and syntax highlighting.
Use this when testing a feature area or debugging a regression.

---

## 1. Indexing

### Commands (Tauri invoke)
| Command | What it does |
|---|---|
| `start_indexing` | Kick off a full workspace index |
| `get_indexing_status` / `get_indexing_status_detail` | Phase + progress query |
| `stop_indexing` | Abort a running index |
| `set_active_file` | Prioritize a file in the queue |
| `get_index_ignore` / `save_index_ignore` | Index-ignore rules (git-ignore aware) |
| `search_workspace` | Hybrid FTS5 + symbol + filename search |
| `indexer_stats` | Row counts per index table |
| `indexer_dump` | Files + symbols browser payload |
| `get_impact_analysis` | Risk-scored impact of a symbol |
| `get_dependency_map` | Text rendering of a file's deps (agent-facing) |

### Events
- `indexing-progress` — phases: `Scanning project` → `Building symbols` → `Updating importance` → `Building graph` → `Idle`; payload `{ status, current_file, indexed_count, total_count }`.
- `indexing-error` — emitted on failure.
- `indexing-done` — `{ duration_ms, files_indexed, symbols_indexed, db_file_count }`; frontend bumps `indexVersion` in `haruStore` (triggers graph/index UI refetch).

### Data extracted per file
language, symbols (name/kind/line/col/importance), imports (with `resolved_path`),
summaries, AST-based code chunks, FTS entries → per-project SQLite.

### Test checklist
- [ ] Index run completes; phases progress in order; `indexing-done` fires with sensible counts
- [ ] Stop/cancel mid-run leaves DB consistent; re-run resumes cleanly
- [ ] Symbol counts match expectations for rs/ts/tsx/js/jsx/py/go/c/cpp files (see §4)
- [ ] Import resolution: relative `./` and `../` imports resolve; extension fallback list `[rs, ts, tsx, js, jsx, py, go]` + `index.<ext>`
- [ ] Git-ignored files and files > 256 KB are skipped
- [ ] Watcher: edit → incremental re-index (priority queue); delete → file + graph edges removed
- [ ] `search_workspace` returns sensible ranked results (FTS + importance merge)
- [ ] `indexer_stats`/`indexer_dump` render in the Index view; refresh on `indexing-done`

---

## 2. Dependency Graph

Two systems — don't confuse them:

### A. Symbol-level dependency map (indexer, agent-facing)
- Tables: `symbol_dependencies` (edges: source/target symbol + file, relation `imports`/`uses`, strength), `impact_map`.
- `get_dependency_map` returns a **plain text** rendering `file [sym] -> depends on / depended by` (agents consume this; the UI does NOT).
- `get_impact_analysis` → `ImpactResult { direct_deps, dependents, transitive_impact, risk_score }` (BFS ≤ 3 depth).

### B. Knowledge graph (the UI's graph)
- **Retrieval path:** indexer SQLite (`files`, `symbols`, `imports`, `symbol_dependencies`) + memory DB (`knowledge_facts`, `plans`, `decisions`) → `memory/graph/extract.rs` → `graph_engine.rs` (`build_summary_graph` / `build_detailed_graph`) → `GraphJson { nodes, edges, groups }` → `invoke('get_memory_graph', { dir, focus, depth, mode, group_by })` → `GraphView.tsx`.
- **Payload:** `nodes` (`file:`, `symbol:`, `knowledge:`, `plan:`, `decision:`, group nodes), `edges` (`contains`, `imports`, `imported_by`, `uses`, `references`, `targets`, `groups`), `groups` (`group:dir:*`, `group:topic:*`, `group:task_type:*`).
- **Caps:** summary mode = top-50 symbols by importance, ≤ 300 nodes; detailed mode = all symbols LIMIT 500.
- **Lenses:** `all`, `architecture` (summary), `dependencies` (detailed), `cognitive`.
- **Refresh triggers:** `currentDir`, lens, group-by, and `indexVersion` (bumped on `indexing-done`); manual refresh button.

### Test checklist
- [ ] Nodes exist for files AND symbols; `contains` edges connect file → symbol
- [ ] `imports` edges point from importer → imported (correct direction)
- [ ] Cross-file `uses` edges appear after indexing (strength decreases with ref count)
- [ ] Group-by directory produces `group:dir:*` hulls with correct member counts
- [ ] 300-node cap respected on large repos; focus/depth BFS filtering works
- [ ] Graph updates after editing a file (watcher → incremental → `indexVersion`)
- [ ] `get_dependency_map` text output lists imports + dependents correctly
- [ ] `get_impact_analysis` risk score changes when dependents are added

---

## 3. LSP Server

### Lifecycle
- `lsp_get_default_configs` → `LanguageRegistry` (frontend `lib/lsp/languages.ts`) registers per-extension configs; custom servers persist in `localStorage haru-lsp-custom-servers`.
- `lsp_start` / `lsp_stop` per config. Frontend **dedupes by `language_id`**: `.ts`/`.tsx` share one tsserver; `.js`/`.jsx` share another.
- Notifications: `textDocument/didOpen` (languageId from config), `didChange` (debounced 200 ms), `didClose`.
- Requests: completion, hover, definition, references, documentSymbol, codeAction (+apply), rename, formatting, signatureHelp. Typed wrappers: `lsp_completion`, `lsp_signature_help`, `lsp_format`, `lsp_rename`, `lsp_document_symbols`, `lsp_code_actions`, `lsp_apply_code_action`.

### Diagnostics flow
1. Server → `textDocument/publishDiagnostics`
2. Backend converts (decodes `%20`, strips leading `/` on Windows) and stores in `DiagnosticStore` (path-keyed)
3. Backend emits `lsp-diagnostics` (URI-keyed params) + `diagnostics-updated` (summary)
4. Frontend: `lsp-diagnostics` → `lspStore` → `monaco.editor.setModelMarkers(owner 'haru-lsp')` (squiggles in editor); backend `DiagnosticStore` → `DiagnosticsPanel` (poll 2 s) + status bar

### Test checklist
- [ ] Errors appear in the editor with correct squiggle positions for .ts/.tsx/.js/.jsx/.rs/.py/.go
- [ ] `.tsx` file → TS diagnostics (JSX-aware); `.jsx` file → JS diagnostics (JS mode, not TS)
- [ ] Rename refactors across files (WorkspaceEdit applied)
- [ ] Format documents (tabSize 2)
- [ ] Hover docs, go-to-definition, references, document symbols breadcrumb all work
- [ ] Opening `.ts` + `.tsx` spawns ONE typescript-language-server (not two)
- [ ] Diagnostics update live on edit (didChange debounce) and clear on close
- [ ] Disabled servers (`lsp_set_enabled`) are not started by the editor
- [ ] Files with spaces in the path still show markers (URI normalization matches both pipelines)

---

## 4. Tree-sitter (indexer parser — NOT a linter)

Tree-sitter is used **inside the indexer** for symbol/import extraction. Linting
errors come from the LSP servers (§3), not from tree-sitter.

- Grammars bundled: rust, typescript (TSX), python, go, c, cpp (via `tree-sitter` + `tree-sitter-*` crates).
- Language mapping: `rs→rust`, `ts|tsx→typescript`, `js|jsx→javascript` (parsed with the **TSX** grammar), `py→python`, `go→go`, `c|h→c`, `cpp|hpp|cc|cxx|hh→cpp`; anything else → regex fallback parser.
- Modes: cold parse (1 s timeout), incremental parse (64-entry LRU, 1.5 ms budget, version-gated background `PendingParse`).
- Extraction per language: functions/classes/structs/enums, imports (`use_declaration`, `import_statement`, `import_from`, `preproc_include`…), hooks/components classification for TS, summaries, AST chunks.

### Test checklist
- [ ] Symbols extracted per language: rs (fn/struct/enum/trait/impl), ts/tsx (fn/class/interface/import/hook/component), py (def/class/import), go (func/struct/interface/import), c/cpp (fn/struct/class/namespace/include)
- [ ] Incremental parse keeps up with fast edits without stalling the editor
- [ ] Files with unparseable syntax degrade gracefully (regex fallback / partial symbols)
- [ ] Indexed symbols power search + graph correctly
- [ ] Known caveat: `.js`/`.jsx` files are parsed with the TSX grammar — JSX-heavy projects may show slightly off symbol sets; acceptable for now

---

## 5. Syntax Highlighting

### Editor (Monaco)
- Theme `haru` derived from CSS tokens (`--accent`, `--success`, `--info`, `--warning`, `--accent-2`, `--text-*`) with **vibrancy boost + WCAG contrast enforcement**: hue is kept from the theme token, saturation is pushed to a per-token floor (0.6–0.85, neutrals untouched), then lightness is adjusted until the ratio holds (≥ 4.0 dark / ≥ 4.5 light; comments ≥ 3.4). Re-applied (150 ms debounce) on theme change.
- Token classes mapped: comment (dim+italic), keyword/storage (syntax-keyword), string (syntax-string), number/constant (syntax-number), type/class/tag (syntax-type), function/builtin (syntax-function), variable/property (text-main), operator (muted), delimiter (faint), invalid (error). The `--syntax-*` CSS layer defaults to the chrome tokens but lets a theme decouple code colors from the UI accent (Obsidian uses neutral light code colors on pure black while keeping its purple accent in the chrome).
- Language coverage: monaco bundle (~80 languages) + custom Monarch registrations for: TOML, Fortran, Assembly, Ada, SAS, OCaml, Prolog, Zig, VBScript, D, Haskell, Erlang, Groovy, Verilog, VHDL, Nix, CMake, Gherkin, Jinja2, CUDA, GLSL, HLSL, ActionScript, AWK, Common Lisp. (MATLAB intentionally not registered — `.m` belongs to Objective-C.)
- Extension map covers the top-100 set including `gradle→groovy`, `gradle.kts→kotlin`, `build.gradle`/`settings.gradle` filenames, `xsl/xslt→xml`, etc.

### Chat / artifact code blocks (lezer)
- JS dialect correctness: `js→javascriptLanguage`, `jsx→jsxLanguage`, `ts→typescriptLanguage`, `tsx→tsxLanguage`.
- ~70 stream parsers (legacy-modes) + ~90 aliases (`rs`, `py`, `toml`, `gradle`, `yml`, `c#`, `f#`, `mysql`, …).
- Best-effort fallbacks: `glsl/hlsl→shader`, `cuda→cpp`, `apex→java`, `solidity→js`, `matlab→octave`, `elixir→erlang`, `racket→scheme`.
- Colors come from `styles/syntax.css` (`.tok-*` classes mapped to the same theme vars as Monaco, with a `saturate(1.6)` vibrancy filter on color-bearing tokens).

### Test checklist
- [ ] `.toml`, `.go`, `.mdx`, `.rs`, `.gradle`, `.hs`, `.zig` files highlight in the editor
- [ ] ```` ```toml ````, ```` ```rs ````, ```` ```py ````, ```` ```gradle ````, ```` ```ts ```` (generics + interfaces), ```` ```tsx ```` (JSX) blocks color correctly in chat
- [ ] Switch through all 16 themes (Settings) — no hardcoded colors, imports/keywords always readable (contrast enforced)
- [ ] Chat code blocks show colored tokens (comment italic dim, strings green, numbers amber, keywords accent, types accent-2, functions blue)
- [ ] Inline `code` in markdown uses `--info`, not a hardcoded blue
- [ ] `safeLanguageId` does not downgrade registered languages to `plaintext` (toml, zig, …)

---

## 6. Known gaps / future work

- `.js`/`.jsx` indexed with the TSX tree-sitter grammar (graph edges slightly TS-flavored).
- Frontend `serverIds` keyed per extension historically spawned duplicate tsservers; now deduped by `language_id`.
- Plaintext-fallback tail (no grammar exists anywhere): Makefile (editor), Awk-less dialects, Prolog, Zig, Assembly, Ada in **chat blocks** (editor has them via Monarch).
- `mdx` chat blocks highlight via the markdown parser (no dedicated MDX JSX tokenizer).
