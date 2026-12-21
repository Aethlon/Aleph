# LSP + providers: opencode's architecture, and what HARU still needs

Derived by reading `opencode/` at `1ddb0873` (2026-10-01) against the current
HARU tree. Every claim cites `file:line` so it can be re-derived.

**Framing note:** opencode is *not* a correctness model for LSP. It has no
restart-on-crash, no request timeouts on nine of its eleven operations, a
poison set that is never cleared, and never sends `shutdown`/`exit`. HARU is
ahead on exactly those axes. The point of this document is to take opencode's
*ideas* where they are better and fix HARU's bugs where HARU is worse — not to
converge on opencode wholesale.

---

## Part 1 — How opencode manages LSP

Six files, ~3,300 LOC (`src/lsp/{lsp,client,server,launch,language,diagnostic}.ts`).

**1. Registry = the module namespace.** `server.ts:80-86` defines `Info
{id, extensions, global?, root, spawn}`; `lsp.ts:154-158` registers by
`Object.values(LSPServer)`. Exporting a `const` registers a server — there is no
table to keep in sync. 38 built-ins.

**2. One client per `(server, root)`, never multiplexed.** `lsp.ts:244` reuses an
existing client for that pair. Requests then fan out to *every* matching client
in parallel and flat-merge: `Promise.all(clients.map(fn))` (`lsp.ts:299-302`).
A `.ts` file hits `typescript` + `eslint` + `oxlint` + `biome` at once.

**3. Root discovery is a first-class concept.** `NearestRoot` /
`StrictNearestRoot` (`server.ts:32-78`) walk up from the file to the instance
dir looking for per-server markers; composite roots are real (gopls tries
`go.work` then `go.mod`; jdtls parses Maven `<modules>` with `isModuleOf`,
`server.ts:1133-1145`) with 28 dedicated tests.

**4. Under-claims client capabilities on purpose.** `client.ts:246-248` advertises
`publishDiagnostics: { versionSupport: false }` and
`diagnostics: { refreshSupport: false }`, locked by a test named *"initialize does
not overclaim unsupported diagnostics capabilities"* (`client.test.ts:91-111`).

**5. Push-first diagnostics with a bounded wait.** 150 ms settle
(`client.ts:13`), 5 s/10 s self-caps (`:499,:521`), push+pull merged and deduped
by `JSON.stringify({code,severity,message,source,range})` (`:91-105`). Never
clears on `didChange` — deliberate, so clangd cannot lose errors on a no-op
touch (`:564-567`).

**6. Two design choices worth stealing outright:**
- **Parallel identifier-pull with early resolve** — dispatch all pull
  identifiers at once, unblock on the first batch that yields diagnostics for
  the current file, let slower ones merge in background (`client.ts:393-415`,
  regression-tested `client.test.ts:334-384`).
- **Permanent-poison failures** — a `broken: Set<string>` prevents respawn storms
  (`lsp.ts:259`). Right instinct, *incomplete*: there is no `delete` anywhere, so
  opencode never recovers from a transient failure. If copying, add a TTL.

**What opencode's LSP does NOT have** (relevant, because HARU has them):
restart-on-crash, timeouts on hover/definition/references, `shutdown`/`exit`,
`didSave`, `didClose`, runtime enable/disable, any user-visible failure reason.
`status()` can only ever return `"connected"` — the `"error"` literal in its
schema (`lsp.ts:50-56`) is never produced, so a crashed server silently vanishes
from the list.

---

## Part 2 — How opencode manages providers

**1. No static provider table in code.** The registry is the remote
`models.opencode.ai/api.json` catalog (`models-dev.ts:160-164`), also embedded at
build time (`build.ts:87`). Only two hardcoded tables exist: SDK loader factories
(`provider.ts:148-175`) and behaviour overrides per provider (`custom(dep)`,
`provider.ts:209-1055`).

**2. Capability metadata is declared, not inferred.** `models-dev.ts:67-121`:
`attachment, reasoning, temperature, tool_call, interleaved, modalities,
limit{context,input,output}, cost, status`. Resolved to
`capabilities{temperature,reasoning,attachment,toolcall,input{},output{}}`
(`provider.ts:1084-1092`).

**3. Merge order is 10 explicit layers** (`provider.ts:1451-1770`): catalog →
plugin hook → config deep-merge → env keys → `auth.json` → plugin `auth.loader`
→ `custom()` → config again → discovery → filters.

**4. OAuth is real and varied.** PKCE+loopback (OpenAI Codex on **:1455**,
Snowflake ephemeral), device flow RFC 8628 (Copilot, xAI), implicit
(DigitalOcean **:1456**), `az login` CLI shim (Azure), and `.well-known` command
discovery for generic URL providers (`cli/cmd/providers.ts:325-352`). Token
refresh is per-provider single-flight inside `auth.loader()`.

**5. Three timeout layers** (`provider.ts:35-127`): connect, **header** (300 s),
and **SSE chunk idle** (300 s) — the last only enforced when
`content-type` includes `text/event-stream`. `HeaderTimeoutError` and
`ResponseStreamError` are distinct typed errors.

**6. Retry is `RETRY_MAX_RETRIES = 5`** (`session/retry.ts:31`) with jittered
exponential `2000 * 2^(n-1) ± 25%`, honouring `retry-after-ms` *and* HTTP-date
(`retry.ts:51-71`), capped at 30 s only when no headers exist. **No provider
failover in V1** — HARU has this and opencode does not.

**7. Per-dialect message surgery** (`transform.ts:465-518`): Anthropic drops
`reasoning` without a signature; Bedrock keys on its own `providerOptions`;
Mistral forces `toolCallId` to 9 chars and injects an assistant turn so a `tool`
message is never followed by `user`; caching breakpoints on first 2 system + last
2 non-system messages per dialect.

**8. One typed error taxonomy**, V1 at `session.ts:48-68`, normalized through
`MessageV2.fromError` (`message-v2.ts:610-738`), with a documented
OpenAI-specific override (404 is retryable, `error.ts:23-28`).

---

## Part 3 — Where HARU already beats opencode

| Area | HARU | opencode |
|---|---|---|
| LSP crash recovery | restart w/ backoff `[1500,4000]`, 2 attempts, 60 s stable reset (`lspClient.ts:679-797`) | **none**; `broken` set never cleared |
| LSP failure visibility | 8-line stderr ring, died-vs-slow distinguished (`lsp/mod.rs:531-561`), rendered in Settings | status is always `"connected"` |
| LSP request timeouts | **all** bounded: 30 s request, 15 s init, 3 s probe | 9 of 11 operations unbounded |
| LSP install | 3 tiers: managed (sha256 + atomic rename + smoke-test the exact `(program,args)`), private npm prefix (JS entry paths, no `.cmd` trap), 25 global recipes / 4 managers | per-server ad-hoc install in each `spawn` closure; only Roslyn is concurrency-safe |
| Provider failover | `FailoverConfig` + a *correct* predicate split (`swarm/llm.rs:400` vs `:420`) | **absent** in V1 |
| Model metadata | 26 providers / 85 rows with `context_window`, `max_output`, `reasoning`, `tools`, `vision`, pricing | remote catalog, richer fields |
| Per-vendor quirks | Anthropic `content_block_start` frame, role merging, budget clamp; Gemini `functionCall` id minting; local `stream_options` omission | comparable set |
| Secret handling | AES-256-GCM store, `mask()` never returns raw keys | plaintext `auth.json` @0600 |

---

## Part 4 — P0: real bugs, small fixes, large impact

These are defects, not features. Each is cheap and currently broken.

| # | Bug | Site | Impact |
|---|---|---|---|
| 1 | **LSP document version never increments.** `let version = if opened {2} else {1}` | `lsp/mod.rs:730` | every watcher-driven change sends `version: 2` forever. LSP requires strictly increasing; validating servers **silently drop the change**. The frontend tracks it correctly (`MonacoEditor.tsx:778`) — the backend ignores that. |
| 2 | **Pending-request map leaks on timeout.** no `pending.remove()` on the `recv_timeout` error arm | `lsp/mod.rs:318-340` | a server that accepts and never answers grows one `Sender` + UUID per request, for the process lifetime. |
| 3 | **Global `LSP_MANAGER` mutex held across the whole 30 s round trip** | `lsp/mod.rs:815-824` | one in-flight request serialises *every* LSP command — `lsp_list`, `lsp_stop`, notifications, the file watcher. Worse, `reply_to_server_request` (`:589`) needs the same lock, so rust-analyzer's `semanticTokens/refresh` gets no answer until HARU's request finishes. The code documents the stall hazard at `:473-476` but not the lock ordering. |
| 4 | **Crashed servers are never removed from `LSP_MANAGER`** | `lsp/mod.rs:517` | Settings reports `running: true` for a dead server (`registry.rs:277`); `sync_file_blocking` picks the corpse first and writes to a closed pipe (`:705-710`); entries accumulate until `lsp_stop`. |
| 5 | **No LSP shutdown on app exit.** `drain_sessions` never touches `LSP_MANAGER`; no `shutdown`/`exit` sent | `shutdown.rs:90-151` | orphaned language servers on every quit. `mcp::stop_all` and `zed_terminal` both have explicit drains — LSP is the gap. |
| 6 | **Rename silently no-ops on `documentChanges`.** `parse_workspace_edit` reads only `changes` | `tauri_adapter.rs:421-477` | rust-analyzer answers `documentChanges`; the frontend normalizer *does* handle both (`workspaceEdit.ts:119-163`) but receives `{changes:{}}`. Rename appears to do nothing. |
| 7 | **The UI never sends `provider`.** All three `harnessStartTask` sites omit it; `set_config('ai_provider')` is never called | `AppShell.tsx:642`, `HomeView.tsx:75`, `ConversationView.tsx:186` | the harness resolves `"openai"` (`run_loop.rs:1537`) **regardless of what the user configured in Settings**. Provider choice in the UI is inert for the main agent. |
| 8 | **Failover is unreachable.** `detect_provider` ends in unconditional `Some("openai")`, and nothing ever sets `fallback_*` | `catalog.rs:880`, `run_loop.rs:1764-1768`, `harness.ts:34`, `daemon.rs:112-115` | a well-built failover path that can never run. |
| 9 | **Request cancellation is dead code.** `stream_cancellable` has zero callers | `llm/mod.rs:261` | aborting a run leaves the HTTP request running to completion; `LlmError::Cancelled` is only produced by tests. |
| 10 | **Sub-agents read plaintext `config.toml`, not the encrypted store** | `swarm/runner.rs:98-138` vs `run_loop.rs:1543` | a key saved through Settings works for the main agent and **fails for every sub-agent**. |
| 11 | **Onboarding's key never reaches the backend** — written only to localStorage `profile` | `OnboardingOverlay.tsx:201` | an onboarded key is invisible to the harness. |
| 12 | `semanticTokens/range` declared but never sent; `inlayHint` sent but capability undeclared | `lsp/mod.rs:230`, `:183-245` | servers that gate on capability may never answer inlay hints. |

---

## Part 5 — P1: missing capability

### LSP
| Gap | Note |
|---|---|
| **Incremental sync + real diffing** | HARU hardcodes FULL and never reads `TextDocumentSyncKind`; opencode at least negotiates it |
| **Request cancellation (`$/cancelRequest`)** | a 30 s stall currently freezes completion/hover |
| **Call hierarchy** (all 3) | opencode has it (`lsp.ts:443-478`); HARU: 0 hits |
| **Type hierarchy**, **selection range**, **range formatting**, **on-type formatting** | all 0 hits |
| **documentLink**, **linkedEditingRange**, **prepareRename** | 0 hits |
| **completionItem/resolve** | no completion capability block, no request |
| **Pull diagnostics** + merge with push | opencode merges and dedupes both |
| **5 server→client requests** | HARU answers 4, and drops `didChangeWatchedFiles` registrations it advertises |
| **Formatting fallback for server-less files** | opencode runs 26 external formatters (`format/formatter.ts`); HARU has none, so a file with no language server cannot be formatted |

### Providers
| Gap | opencode's approach |
|---|---|
| **OAuth** — the single largest gap. Zero occurrences of oauth/pkce/device_code in HARU. | PKCE+loopback, RFC 8628 device flow, `az login` shim, `.well-known` discovery |
| **Remote model catalog + cache** | 5-min TTL, build-time embed, cross-process `Flock`; HARU re-hits each provider's `/models` with no backend cache |
| **Honour `retry-after`** | parsed and stored in `LlmError::RateLimited` (`llm/mod.rs:451`, `error.rs:23`) then **never read** — sleeps are a fixed `[2,4,8]` |
| **Idle/chunk timeout on streams** | HARU streams have **no timeout at all** (`llm/mod.rs:296-299`); opencode has 300 s header + 300 s SSE idle |
| **Quota / credit-exhaustion error class** | 402 falls into `BadResponse`; only a UI regex catches it (`AppShell.tsx:663`) |
| **Capability-driven model selection** | `llm/router.rs` (`route`, `TaskKind`, `score_all`) is **entirely dead** — capability metadata exists and nothing selects on it |
| **Custom request headers reachable** | `ProviderConfig::headers` + `with_header` are applied in all four dialects but no config column exists and `llm/mod.rs:158` never sets one (Azure's `api-version` is smuggled via `base_url`) |
| **max_tokens clamped to remaining window** | opencode: `min(model.limit.output, OUTPUT_TOKEN_MAX)`; HARU: catalog default only |
| **Working Bedrock / Vertex** | both rows are `AuthStyle::Bearer` with no SigV4/OAuth — they cannot reach real AWS/Google endpoints |
| **Per-model billing** | `record_turn_cost` still charges a flat `total_tokens * 0.000002` (`run_loop.rs:2166`) while `catalog::price_for` sits unused |

---

## Part 6 — P2: structural debt

- **Three parallel LLM stacks**: `llm/` (authoritative), `swarm/llm.rs` (legacy,
  own `detect_provider`, `String` errors — still live for sub-agents, compaction,
  intent, delegate), and `apps/desktop/src/lib/agent/llm.ts` (own provider branches,
  own price table, own failover, plaintext keys in localStorage).
- **Two model catalogs**: `apps/desktop/src-tauri/src/llm/catalog.rs` (authoritative) and
  `apps/desktop/src/lib/models.ts:9` (stale ids, shares no data).
- **Dead code inventory**: `lsp-types` dependency (used only by a re-export),
  most of `zed_lsp/mod.rs` (~200 LOC), `zed_lsp::{parse_message, write_message,
  send_request, …}`, `UPGRADE_BUDGET`, `lsp_hover`/`lsp_goto_definition`/
  `lsp_find_references`/`lsp_sync_file` commands, `LspClient.didSave`,
  `localStorage['haru-lsp-custom-servers']`, `LspServer.server_uri`,
  `catalog::context_window_for` (production compaction uses a stale substring
  table, so the 1 M-window Claude fix is **not** applied), `llm/router.rs`,
  `provider_store::resolve_endpoint_from_store`, `AuthStyle::QueryKey`.
- **Three credential stores**: encrypted SQLite (good), plaintext `config.toml`,
  plaintext `localStorage['haru-providers']` + `profile.aiEditApiKey`.
- **Model picker hardcodes 5 providers** (`ModelPicker.tsx:15-21`) — 21 of 26
  catalog providers are unreachable, and `supports_thinking` is a frontend regex
  rather than the backend's real capability flags.
- **`autoInstall` has no `Ctrl+Shift+F`** — workspace search is dock-click only.

---

## Part 7 — Suggested order

1. **P0 #1, #2, #3, #4, #5** — the LSP transport bugs. Small, local, and they
   make every other LSP judgement unreliable until fixed.
2. **P0 #7, #10, #11** — provider selection and credential plumbing. #7 makes the
   provider picker a lie; #10 makes sub-agents fail on a correctly-saved key.
3. **P0 #6** — rename. One function, currently a silent no-op.
4. **P1: `retry-after` + stream idle timeout** — two small changes that turn
   "hangs forever" into "recovers properly".
5. **P1: OAuth** — the largest single capability gap; PKCE+loopback and device
   flow are each a contained plugin-shaped unit.
6. **P2: collapse the three LLM stacks and two catalogs** before adding anything
   else. Every new provider feature currently has to be written three times.

---

## Part 8 — Install, config, and activation

**HARU does not bundle language servers.** The resolution order is:

1. the open project's `.haru/lsp.json` (innermost, agent-editable);
2. HARU's managed cache (`~/.haru/lsp`);
3. `PATH`.

The global `~/.haru/lsp.json` remains the user-level registry. A project file uses the same shape and wins by exact `name`:

```json
{
  "servers": [
    {
      "name": "Vue",
      "language_id": "vue",
      "command": "vue-language-server",
      "args": ["--stdio"],
      "file_extensions": ["vue"],
      "enabled": true
    }
  ]
}
```

When a server is missing, the UI must show the exact install command and offer two actions: **Install** (managed / one-click) and **Agent** (the agent installs, verifies `<server> --version`, and writes the project config). After an external edit, **Reload & restart** re-reads the registry and starts the server without an app restart.

No silent fallback to an extensionless npm shim. No bundled core pack. The config file and the exact command are the product.
