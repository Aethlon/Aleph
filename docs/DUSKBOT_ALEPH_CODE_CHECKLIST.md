# Duskbot → Aleph Code: Analysis, Capability Checklist & Adoption Plan

**Status:** Read-only research note for Aleph Code.  
**Inspected repository:** `C:\Users\jenit\Desktop\duskbot` (Duskbot v0.2.46, branch `main`, commit `65991cadd`).  
**Inspection mode:** Read-only. No Duskbot files were edited, created, deleted, installed, built, or committed.  
**Aleph edit scope:** This new document only; no Aleph code or configuration is changed by this note.

> **License warning (critical):** Duskbot is **source available under PolyForm Noncommercial 1.0.0**, not an OSI-approved open-source license. Commercial use requires a separate license from Duskbot. It started as a fork of OpenMausBot (Apache 2.0), but the current repository's license governs the present code. **Do not copy Duskbot source code into Aleph Code unless commercial licensing is resolved.** Reuse the architecture, contracts, invariants, and product ideas by clean reimplementation.  
> Evidence: `README.md:364`, `README.md:377-383`, `LICENSE:1-41`, `docs/LICENSING.md:1-20`.

---

## 0. How to Read This Document

**Legend**

- **✅ Confirmed built** — present in Duskbot source/docs and not marked as an unbuilt proposal.
- **⚠️ Partial / conditional / documented gap**
- **❌ Not found / not built** — confirmed absence in the inspected tree or explicitly marked unbuilt in Duskbot docs.
- **P0 / P1 / P2** — recommended Aleph priority:
  - **P0:** foundational correctness, security, or durable execution capability.
  - **P1:** high-value product differentiator or operational maturity.
  - **P2:** later-stage / optional / scale-dependent capability.
- **Confirmed facts** are backed by Duskbot file paths and line references.
- **Aleph recommendations, priorities, and risk judgments are inferences** from the inspected evidence. They are not claims about Aleph's current implementation.

**Important distinction:** Duskbot documents several ideas explicitly as proposals or known gaps. A proposal in Duskbot docs is **not** counted as built. The clearest example is unified provider handling: “Status: proposal … Research only, nothing here is built yet.” (`docs/providers-unified.md:3`)

---

## 1. Executive Overview

### 1.1 What Duskbot is (confirmed)

Duskbot is a source-available, local-first desktop/server application for running a team of AI bots as contacts. Bots have chats, rooms, memory, routines, browser/computer environments, and per-bot model choices. It runs primarily on a user's existing AI subscriptions/CLIs or API keys. (`README.md:23-29`, `README.md:147-158`, `README.md:218-238`)

It is an active production-oriented repository: version `0.2.46`, Node `>=24`, pnpm `10.33.0`, Electron `^43.8.1`, React 19, Vite 7, TypeScript, Tailwind v4. (`package.json:4`, `package.json:18-22`, `package.json:106-215`)

### 1.2 Origin and relation to Aleph / reference clones (confirmed)

- Duskbot is an independent product repository, not a clone of Aleph Code.
- It contains `third_party/opencode`, `third_party/t3-code`, `third_party/threebot`, `third_party/cache-tax`, `third_party/puppeteer`, and `third_party/provider-icons`, and references OpenCode/t3code designs in docs.
- It started as a fork of OpenMausBot (Apache 2.0). (`README.md:383`)
- It is **not** simply a reference checkout of OpenCode or t3code; it is a large product with its own runtime, desktop app, mobile app, cloud services, relay, and deployment stack.

### 1.3 Bottom line for Aleph Code (inference)

Duskbot is a rich reference for:

- durable multi-agent runtime design,
- provider abstraction and capability-driven approvals,
- context compaction and memory trust,
- desktop/remote UX,
- isolated fixtures and release engineering.

It is also a very large, monolithic, high-surface-area product with real licensing, security, and provider-terms tradeoffs. Aleph should adopt the **contracts and mechanics**, not the code or the unsafe defaults.

---

## 2. Architecture Overview

| Layer | Confirmed Duskbot design | Evidence |
|---|---|---|
| Desktop | Electron main process + React renderer; owns windows, embedded browser views, desktop driver, notch/ambient surfaces, updates | `README.md:236`, `docs/computer-use-integration.md:36-50`, `package.json:18` |
| Server / harness | Plain Node HTTP + SSE server on `127.0.0.1:8799`; owns chats, routines, approvals, vault, engine processes, bot runtime | `README.md:228-238`, `docs/development.md:40-55` |
| Entry points | `electron/main.mjs`; `server/duskbot.ts`; `server/index.ts`; `src/`; `apps/*` | `package.json:18`, `package.json:37-51`, `README.md:316-333` |
| Engine layer | ~25 built-in drivers: Claude Code, Codex, ACP agents, OpenAI-compatible, Grok, Mistral, Cerebras, Groq, Meta, etc.; one driver per provider + registry | `server/drivers/builtIn.ts:1-56`, `server/contracts.ts:110-225` |
| Provider SPI | `ProviderDriver` / `ProviderInstance`, `SendTurnInput`, `RuntimeEvent`, capability fields, approvals, MCP specs, transcript replay | `server/contracts.ts:110-225`, `server/contracts.ts:242-320`, `server/contracts.ts:574-644` |
| Job runtime | One `Assignment` record/tree/lifecycle for all delegated work; SQLite `runtime.db`; append-only events; inbox wake lane | `docs/runtime-contract.md:3-25`, `server/runtime/store.ts:113-160`, `server/runtime/runtime.ts:51-150` |
| Message store | SQLite `messages.db` in WAL mode; messages, thread active leaf, followups, receipts, notifications | `server/message-db.ts:43-105`, `server/store.ts:1161-1305` |
| Persistence root | `~/.duskbot` (`DUSK_DATA_DIR`); bot folders, workspaces, SQLite DBs, usage, checkpoints, logs | `README.md:240-247`, `docs/memory.md:142-162` |
| Remote access | Direct/SSH/HTTPS/Tailscale, Cloudflare tunnel, or Dusk relay; AES-256-GCM sealed frames; pairing sessions | `README.md:220-238`, `README.md:251-258` |
| Satellite apps | Capacitor mobile, companion sidecar, link service, Cloudflare relay/broker, dashboard, cloud service, marketing site | `README.md:316-333`, `apps/` |
| Built-in automation | Routines (once/daily/weekdays/interval/cron), webhooks, app events, inbound email, background job supervisor | `docs/routine-schedules.md:1-40`, `docs/background-jobs.md:1-75` |
| Security boundary | Approval levels, vault, decision log, safety floor, bot box (bubblewrap + egress/harness gates + seccomp), pairing/session security | `docs/approval-levels.md:34-60`, `docs/bot-box.md:1-117`, `server/sessions.ts:1-35` |

**Scale observation (confirmed from tree):** `server/` has ~3,467 files, `src/` ~2,909, `electron/` ~685, `apps/` ~3,004. `server/index.ts` is **16,308 lines / ~1.18 MB**; `server/index.test.ts` is **12,409 lines**. This is a working product but not a small clean core.

---

## 3. Execution and Tool Runtime Summary

### 3.1 Engine and loop model (confirmed)

Duskbot has two execution families:

1. **Native/CLI engines** (Claude Code, Codex, Gemini, Grok, Cursor, ACP agents, etc.) run their own tool loop. Duskbot mounts its tools through a per-turn MCP server so those engines can call browser, computer, files, apps, memory, and other bots. (`README.md:147-158`, `server/contracts.ts:110-225`)
2. **API/local models** use Duskbot's own loop in `server/drivers/openai-chat.ts` / `openai-responses.ts`, with MCP tools mounted by `chat-mcp-tools.ts`. (`docs/providers-unified.md:7`, `docs/providers-unified.md:100-106`)

Own-loop limits:

- `MAX_CHAT_ROUNDS = 64`
- `MAX_TURN_TOOL_CALLS = 200`
- `MAX_ANNOUNCEMENT_NUDGES = 8`
- Repeat guard refuses calls after 3 identical failures, stops after repeated identical answers, detects cycles, and stubs duplicate long results.
- Old browser screenshots/page snapshots are replaced with placeholders; old tool results are shortened when a turn exceeds `48_000` bytes.

Evidence: `server/drivers/openai-chat.ts:95-98`, `:531-536`, `:724-831`, `:862-868`; `server/drivers/chat-repeat-guard.ts:7-16`, `:39-111`; `server/drivers/chat-context-trim.ts:7-23`; `server/drivers/chat-turn-budget.ts:6-30`.

### 3.2 Durable job runtime (confirmed)

- One `Assignment` record per hand-off: `rootId`, `parentId`, `depth`, `origin`, `requester`, `assignee`, `mode` (`work`/`consult`/`notify`), `reply` (`resume`/`poll`/`none`), `status`, `outcome`, `level`, `executions`, `restarts`, `result`, `evidence`, budgets, and guards. (`docs/runtime-contract.md:7-25`, `server/runtime/types.ts:1-150`)
- One lifecycle: `queued → running → completed|failed|cancelled`, with `waiting`, `resume`, `needs_input`; cancellation cascades; typed outcomes; exactly-once settlement/report/wake invariants. (`docs/runtime-contract.md:27-49`, `:97-110`)
- Crash/restart policy: queued work dispatches; running work reruns once only if no children started and no known outward action; outward-action turns fail `interrupted` instead of duplicating sends/posts/payments; parked questions re-park idempotently. (`docs/runtime-contract.md:70-85`, `server/runtime/runtime.ts:80-125`)
- Budgets/clocks: per-root request/execution/wake budgets; queue, root stall, turn activity, and input-wait clocks; loop guards stop after 2 no-progress continuations or 3 identical errors. (`docs/runtime-contract.md:87-95`)
- Single envelope grammar: harness-generated `[From … · … · authority]` envelopes; escaped model text; four shapes (assignment, outside-lineage assignment, consultation, report). (`docs/runtime-contract.md:59-68`, `server/runtime/envelope.ts`)
- Level rule: `level = max(own, inherited)` in order `ask < edits < auto < full`; `custom` never travels; capped by engine capabilities. (`docs/runtime-contract.md:51-57`, `server/runtime/level.ts:1-35`, `server/runtime/capabilities.ts:1-49`)

### 3.3 Tools (confirmed)

- Built-in tools include coordination (`coordinate_bots`, `assignment_status`), threads, rooms, memory, credentials/sign-in, browser, computer, background jobs, triggers, widgets/HTML, session search, file attach, and voice notes. (`docs/runtime-contract.md:118-131`, `docs/agents-tool-bridge.md:52-62`, `docs/background-jobs.md:9-23`)
- Per-bot tool selection uses allow/exclude selectors (`native:*`, `mcp:server:tool`); exclude wins; up to 256 selectors. It narrows availability, **not** filesystem/command sandboxing. (`docs/tool-selection.md:1-17`, `:21-32`, `:130-132`)
- Tool bridge (`find_tool` + `use_tool`) hides most of the 27–39 tool catalog behind two tools, reducing list size 65–74%. It is off by default except local models because live eval showed no cost win on normal models. (`docs/agents-tool-bridge.md:3-39`, `:64-96`)
- MCP: custom stdio/HTTP/SSE servers, OAuth, tool hints, result budgets, MCP apps, per-bot scopes, read-only annotations. (`server/contracts.ts:227-240`, `docs/approval-levels.md:24-32`)
- Tool result lifecycle: bounded results, spill-to-file, trimming, replay summaries, repeat pointers. (`server/tool-results.ts`, `server/tool-result-spill.ts`, `server/context-rebuild.ts:1-100`)

---

## 4. Memory and Sessions Summary

### 4.1 Conversation/session storage (confirmed)

- SQLite `messages.db` in WAL mode with `messages`, `thread_state.active_leaf_id`, `chat_followups`, `command_receipts`, and `notification_log`. (`server/message-db.ts:43-105`)
- Branching conversations: messages have `parentId`; active path walks from `activeLeafId`; `branchMessage`, `setActiveLeaf`, and `truncateFrom` support editing/branching without deleting siblings. (`server/store.ts:1161-1305`)
- Steer/followup persistence: queued mid-turn messages live in `chat_followups` and survive stop/restart. (`server/steer-queue.ts:1-115`, `server/message-db.ts:69-79`)
- Local session search exists via worker/text/FTS indexes. (`server/message-search-worker.ts`, `server/message-text-index.ts`, `server/message-db.ts:105-125`)

### 4.2 Compaction and context rebuilding (confirmed)

- Default compact at 80% of context window, capped at 200k tokens; never above 90% of window; supports native compaction boundary. (`server/context-budget.ts:23-39`)
- Fold/summary preserves recent exchanges and writes structured checkpoint headings: Goal, Constraints, Corrections, Progress, Decisions, Open items, Critical context; includes verbatim person words and identifiers; deterministic fallback exists. (`server/compaction-summary.ts:7-75`)
- Warm summary: after a turn, if ≥100k tokens, summarizes 3 minutes later while prompt cache is warm; gives up after 50 minutes; can use engine-native compaction or harness fold. (`server/warm-summary.ts:1-24`)
- Idle compaction: direct chats idle 6h+ and ≥32k tokens are summarized in background; only the person's last message starts the clock; at most 3 per sweep; 72h lookback. (`server/idle-compaction.ts:1-30`)
- Delta context: resumed native sessions receive only unseen messages; falls back to full replay when handed state is unusable. (`server/delta-context.ts:1-160`)
- Cache-stable memory snapshot: About Me/MEMORY.md/topic index read once per conversation and held for byte-identical cached prefix; additions delivered as one-time delta; removals refresh immediately; 30-minute idle refresh. (`server/memory-snapshot.ts:1-70`, `docs/memory.md:201-208`)

### 4.3 Long-term memory (confirmed)

- Files: bot `MEMORY.md` + `memory/<topic>.md`, `unverified.md`, archive, daily logs; owner-only atomic writes; secrets redacted. (`docs/memory.md:128-168`)
- Budgets: About Me 24k chars; loaded ~2k; bot `MEMORY.md` ~5k loaded, 200 lines/24KB cap; per-message recall max 14 facts + 4 chat passages, 6k chars. (`docs/memory.md:108-119`)
- Recall: FTS5 BM25 + local `bge-small-en-v1.5` ONNX embeddings + names + time, fused with reciprocal rank (`k=60`), recency/time boost. (`server/memory-recall.ts:1-17`, `:124-215`, `server/memory-embed.ts:1-30`)
- Trust boundary: content read from web/tools/email/webhooks/other bots cannot become always-loaded memory; unverified notes only; instruction-like lines refused; secret redaction. (`docs/memory.md:92-97`, `server/memory-trust.ts:1-90`)
- Audit: memory journal outside workspace with diffs and one-click undo; consolidation/tidy nightly and on demand. (`docs/memory.md:32-72`, `server/memory-journal.ts:1-45`)

---

## 5. UI and Integrations Summary

- Desktop UI: React app with chat-as-contacts, rooms, bot panel (memory/permissions/routines/model/usage), computer tab, live browser view, takeover, cards, widgets, voice calls, dictation, notch. (`README.md:38-169`, `docs/voice-mode.md:1-90`)
- Computer/browser: embedded Chromium in Electron `WebContentsView` + CDP; bundled CUA driver on macOS/Windows/Linux; cloud/VPS/local VM computers; human takeover. (`README.md:90-105`, `docs/computer-use-integration.md:1-110`)
- Integrations: MCP servers, Composio apps, native connectors (GitHub, Notion, Linear, Stripe, etc.), Slack, email, SMS, webhooks, X, artifacts/pages/dashboard. (`README.md:124-158`, `README.md:316-333`)
- Exposed API/MCP: Duskbot runs its own MCP server and headless CLI/control surface; v1 intentionally excludes approvals, grants, deletion, import, credentials, and computer lifecycle. (`docs/mcp-server.md:1-35`, `docs/verification/README.md:1-35`)
- Mobile/remote: Capacitor mobile app + companion sidecar + pairing/link relay; phone web app via HTTPS pairing; no offline chat/push in the web app. (`README.md:190-196`, `docs/phone-web-app.md:1-30`, `apps/mobile`, `apps/companion`, `apps/link-service`)

---

## 6. Quality, Strengths, and Risks

### 6.1 Strengths (confirmed)

- **Deep test/QA culture:** 1,721 `*.test.ts` files under `server/`; Vitest + Node tests; scripted fake Claude/Codex CLIs; isolated fixture control surface (`pnpm control:dusk`); “no sleeps” house rule; CI area scoping and sharded duration balancing. (`docs/development.md:57-100`, `docs/ci.md:1-80`, `docs/verification/README.md:1-35`)
- **Security depth:** pairing/session hashing, lockout, loopback ownership rules, decision logs, safety floor, vault, credential broker, bubblewrap sandbox, egress/harness gates, seccomp, environment allow-lists, and a bot-wall policy that refuses captcha circumvention. (`docs/bot-box.md:1-117`, `docs/bot-walls.md:1-35`, `server/sessions.ts:1-35`, `:191-430`)
- **Operational maturity:** usage ledger, spend caps, sentinel health scanner, backups, release signing/notarization, delta updates, packaged smoke tests. (`server/usage-ledger.ts:1-60`, `docs/sentinel.md:1-125`, `docs/releasing.md:1-130`)
- **Pragmatic docs:** explicitly documents gaps and unbuilt proposals, e.g. provider unification is “Research only, nothing here is built yet.” (`docs/providers-unified.md:3`, `docs/bot-box.md:58-117`)

### 6.2 Risks and weaknesses (confirmed unless marked inference)

1. **License risk (critical for Aleph):** PolyForm Noncommercial 1.0.0; commercial reuse requires a license. Do not copy code into a commercial Aleph product without legal clearance. (`README.md:364`, `:379`, `LICENSE`)
2. **Monolithic server:** `server/index.ts` is 16,308 lines and imports dozens of domains directly; high coupling and merge/change risk. (`server/index.ts:2-84`, measured size)
3. **Huge test file:** `server/index.test.ts` is 12,409 lines; tests are extensive but expensive and likely brittle.
4. **Default Full access:** every bot/conversation starts at Full access; picking it has no confirmation dialog; it can be turned on from any API-capable client; a Chief's level flows down to delegated work. (`docs/approval-levels.md:34-60`, `:143-172`)
5. **Loopback owner trust:** local server trusts loopback as owner; shared/hosted deployments need careful `DUSK_LOOPBACK_TRUST=service` and pairing. (`README.md:251-258`, `:286`)
6. **Telemetry is opt-out by default:** “Help improve dusk bot” is on by default after sign-in (off in EU/EEA/UK/CH where placement works); session summaries are separate opt-in and use the user's AI plan. (`docs/analytics.md:3-17`)
7. **Provider terms and CLI coupling:** many “use your subscription” paths wrap official CLIs; the proposal doc warns direct subscription reuse can violate Anthropic/Google/xAI terms and risk account bans. (`docs/providers-unified.md:13-17`, `:62-72`, `:149-158`)
8. **Sandbox gaps:** cloud bot box does not isolate engine subscription logins; raw provider keys/MCP headers for some CLIs remain unbrokered; separate Linux user per bot is not built. (`docs/bot-box.md:58-97`, `:112-116`)
9. **Platform gaps:** background jobs unsupported on Windows; desktop routines only run while app/computer is awake, with 12h catch-up; phone web app lacks offline/push. (`docs/background-jobs.md:68-75`, `docs/routine-schedules.md:85-110`, `docs/phone-web-app.md:20-30`)
10. **Breadth over focus:** 170 driver files, 118 route files, 147 host files, 62 testing files, and multiple cloud/account/billing/relay/mobile products. Likely high maintenance burden and many dormant edge paths. (Inference from tree size and docs)
11. **No first-class Git/SCM workflow found:** checkpoints are shadow-git snapshots; no dedicated worktree/branch/PR review module was found in server search. Git/PR work is via shell/connectors. (`server/checkpoints.ts:1-8`; search result)
12. **Guards are heuristic/regex-heavy:** finish guard, claim checks, memory trust, and loop guards rely on pattern matching; useful as defense-in-depth, not proof of safety. (Inference from `server/host/finish-guard.ts` / `server/host/finish-guard.ts:1-45`, `server/memory-trust.ts:1-50`)

---

# 7. Exhaustive Prioritized Checklist

> **Status column:** ✅ Duskbot has it · ⚠️ partial/conditional · ❌ absent or explicitly unbuilt.  
> **Aleph column is inference/recommendation**, not a claim about Aleph's current code.

## 7.1 Execution

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Provider-agnostic turn runtime with canonical events | One UI/runtime can support many model backends without forks | ✅ | **Build** a small `TurnRuntime` + canonical event bus + driver SPI; keep drivers thin | P0 | `server/contracts.ts:110-320`, `server/harness/bus.ts:52-110` |
| Bounded own tool loop | Prevents infinite rounds and runaway tool calls | ✅ | Build hard round/tool-call/time/context budgets, configurable per mode | P0 | `server/drivers/openai-chat.ts:95-98`, `:531-536`, `:727` |
| Tool-call dedupe / repeat guard | Stops stuck models burning tokens | ✅ | Build failure-streak, same-answer, cycle detection; avoid relying only on model self-correction | P0 | `server/drivers/chat-repeat-guard.ts:7-16`, `:39-111` |
| Mid-turn result compaction | Keeps long browser/tool runs cheap and coherent | ✅ | Build per-turn result budget + image/page placeholder policy | P0 | `server/drivers/chat-turn-budget.ts:6-30`, `server/drivers/chat-context-trim.ts:7-23` |
| Parallel tool batching | Faster multi-tool turns | ✅ | Build batching with approval/abort checks per call | P1 | `server/drivers/openai-chat.ts:820-825` |
| Cancellation/abort propagation | User Stop must stop tools and subprocesses promptly | ✅ | Build AbortSignal propagation into every tool/process/HTTP call; test races | P0 | `server/drivers/openai-chat.ts:862-868`, `:945-971` |
| Graceful partial-answer/error semantics | Prevents “finished” claims after aborted work | ✅ | Build typed stop reasons and partial-result markers | P1 | `server/drivers/openai-chat.ts:862-885` |

## 7.2 Providers

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Many provider drivers (CLI, ACP, API, local) | User choice and fallback across models/plans | ✅ | Build a capability-declared adapter layer; avoid one-off special cases in core | P0 | `server/drivers/builtIn.ts:1-56`, `server/runtime/capabilities.ts:1-49` |
| Capability-driven approval levels | Engine differences must not silently over-grant | ✅ | Build engine capability matrix (`resume`, reviewer, edits, full, step cap) and cap inherited levels | P0 | `server/runtime/capabilities.ts:1-49`, `server/runtime/level.ts:1-35` |
| Per-bot/per-thread model selection | Different tasks need different cost/quality | ✅ | Build model/effort overrides with thread inheritance rules | P1 | `server/contracts.ts:120-145`, `docs/approval-levels.md:90-105` |
| Model catalog + fallback/retry | Resilience to outages/rate limits | ✅ | Build retry/backoff, provider failover, model catalog validation | P1 | `server/drivers/retry.ts`, `server/drivers/provider-failover.ts`, `server/model-catalog/` |
| Auth flows: API key, OAuth/device, CLI login | Secure credential acquisition | ✅ | Build keychain/OS secret store + device/OAuth flows; never log tokens | P0 | `docs/providers-unified.md:80-97`, `server/drivers/device-auth.ts`, `server/sessions.ts` |
| Direct subscription-token reuse across CLIs | Shortcut to use consumer plans | ⚠️ | **Avoid** borrowing/imitating CLI client IDs or subscription tokens; use official CLIs/APIs and document ToS | P0 (avoid) | `docs/providers-unified.md:13-17`, `:62-72`, `:96` |
| Local-only routing/privacy | Sensitive users need no cloud round-trip | ⚠️ | Build explicit local/remote provider indicators and egress policy | P1 | `docs/providers-unified.md:7-12`, `server/computer-egress.ts` |
| Unified provider connect flow | Reduces auth complexity | ❌ (proposal only) | Build a single provider table/connect sheet, but only after legal review of each auth method | P2 | `docs/providers-unified.md:3`, `:80-96` |

## 7.3 Tools

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Tool registry with schemas, scopes, annotations | Safe discovery and permission decisions | ✅ | Build registry with side-effect/read-only/open-world metadata | P0 | `server/agent-tool-policy.ts:1-140`, `server/contracts.ts:195-225` |
| Per-bot tool allow/exclude selection | Small models and least privilege | ✅ | Build allow/exclude selectors with exclude-wins and fail-closed unknown names | P1 | `docs/tool-selection.md:1-32`, `:96-132` |
| Deferred tool discovery (`find_tool`/`use_tool`) | Saves context on small windows | ⚠️ opt-in | Build only if measured; Duskbot found no cost win on normal models | P2 | `docs/agents-tool-bridge.md:3-39` |
| MCP stdio/HTTP/SSE client + per-turn mount | Reuse external tools safely | ✅ | Build MCP client with per-turn scoped tokens, timeouts, result budgets | P0 | `server/contracts.ts:227-240`, `server/chat-mcp-tools.ts`, `server/mcp-gate.ts` |
| MCP tool-hint trust rules | Prevent read-only spoofing | ✅ | Build read-only trust checks that reject destructive/misleading names | P0 | `docs/approval-levels.md:24-32`, `server/mcp-tool-hints.ts` |
| Tool result bounds/spill/trimming | Avoid context blowups and giant logs | ✅ | Build byte caps + spill-to-file + provenance | P0 | `server/tool-results.ts`, `server/tool-result-spill.ts`, `server/drivers/chat-turn-budget.ts:6-30` |
| Tool call argument repair/validation | Models emit malformed JSON | ✅ | Build schema validation + bounded repair, never execute unparsed args | P1 | `server/tool-argument-repair.ts`, `server/mcp-schema-validator.ts` |
| Per-call approvals and session grants | Human control over risky actions | ✅ | Build exact grant keys; bind to bot/tool/server/config hash; expire grants | P0 | `server/drivers/chat-tool-approval.ts:1-115`, `docs/approval-levels.md` / `docs/approval-levels.md:174-197` |
| Tool-name stable aliases/action members | Security rules and saved selections must match | ✅ | Build canonical action names + aliases; evaluate allowlist on resolved action | P1 | `shared/agents-tool-names.ts:1-95` |

## 7.4 Security / Approvals

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Approval levels: ask/edits/auto/full/custom | Matches risk tolerance per bot/thread | ✅ | Build, but **default to Ask/edits**, not Full; require confirmation for escalation | P0 | `docs/approval-levels.md:34-60` |
| Safety floor no grant can override | Blocks truly forbidden actions | ✅ | Build hard-coded floor (payments, credential exfiltration, irreversible delete) outside grant system | P0 | `server/safety-floor-gate.ts`, `docs/approval-levels.md:135-137` |
| Read-only auto-allow for own files/apps | Reduces approval fatigue | ✅ | Build path-scoped read exemption with symlink resolution; ask on pipes/redirects/guests | P1 | `docs/approval-levels.md:13-32` |
| OS-level sandbox for tool processes | Containment beyond approval prompts | ⚠️ cloud/Linux strong; desktop partial | Build per-platform sandbox (bubblewrap/Seatbelt/AppContainer or VM) for shell/tools | P0 | `docs/bot-box.md:1-45`, `:99-117` |
| Egress proxy/allowlist + metadata/LAN block | Stops SSRF/exfiltration | ✅ in bot box | Build network namespace/proxy with resolved-IP policy and redirect re-check | P0 | `docs/bot-box.md:27-37` |
| Harness internal-route gate with per-turn bearer | Limits what sandboxed tools can call | ✅ | Build capability-token internal API; deny all other routes at gate | P0 | `docs/bot-box.md:32-34`, `server/bot-box/harness-gate.ts` |
| Credential broker: real keys never in sandbox | Reduces blast radius | ⚠️ partial; unbrokered CLIs listed | Build broker for every provider/MCP credential; surface unbrokered gaps | P0 | `docs/bot-box.md:68-97` |
| Vault / secret references in tools | Secrets usable but never shown to model | ✅ | Build secret references and redaction; never put values in prompts/logs | P0 | `README.md:156-169`, `:255-256`, `docs/background-jobs.md:66` |
| Pairing, hashed sessions, lockout, renewal caps | Secure remote/mobile access | ✅ | Build single-use pairing, hashed session tokens, rotation, device revoke | P0 | `server/sessions.ts:1-35`, `:191-430`, `README.md:251-258` |
| Decision/audit log | Forensics for approvals and changes | ✅ | Build append-only decision log with actor/via/retention | P1 | `server/decision-log.ts`, `docs/decision-model.md:89-104` |
| Bot-wall/captcha policy | Legal/ethical automation boundary | ✅ | Build explicit refusal to defeat CAPTCHA/stealth; offer human takeover/alternate route | P1 | `docs/bot-walls.md:1-36` |
| Separate OS user/tenant per bot | Strong isolation between bots | ❌ | Build stronger isolation than Duskbot's shared-user box if multi-tenant | P2 | `docs/bot-box.md:58-63`, `:112-116` |

## 7.5 Memory / Context

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Durable message store with branching | Users need edit/retry/fork and audit | ✅ | Build append-only messages with parent links and active leaf; keep branches searchable | P0 | `server/message-db.ts:43-80`, `server/store.ts:1161-1305` |
| Context window budgeting | Avoid provider overflows and cost spikes | ✅ | Build token estimate + provider window + compact threshold | P0 | `server/context-budget.ts:1-39` |
| Fold + structured checkpoint summary | Preserve goals/corrections/identifiers | ✅ | Build structured compaction prompt with deterministic fallback and redaction | P0 | `server/compaction-summary.ts:7-75` |
| Warm/idle background compaction | Hide compaction latency from user | ✅ | Build background warm summary with abort-on-new-turn and cache-age cutoff | P1 | `server/warm-summary.ts:1-24`, `server/idle-compaction.ts:1-30` |
| Delta replay for resumed sessions | Avoid resending full transcript to native engines | ✅ | Build session cursor + unseen-message reconciliation; fall back to full replay safely | P0 | `server/delta-context.ts:1-160` |
| Cache-stable memory snapshot | Stable prompt prefix saves cost/latency | ✅ | Build snapshot + delta notices + immediate removal refresh | P1 | `server/memory-snapshot.ts:1-70` |
| File-based editable memory + fact index | Transparent, portable memory | ✅ | Build Markdown source of truth + SQLite FTS/vector index derived from it | P0 | `docs/memory.md:128-168`, `server/memory-recall.ts:1-17` |
| Hybrid recall (lexical + embedding + entity + time) | Better recall than keyword-only | ✅ | Build FTS + local embedding + RRF; make embedding model optional/offline | P1 | `server/memory-recall.ts:1-17`, `:124-215` |
| Memory trust / unverified taint tracking | Stops persistent prompt injection | ✅ | Build provenance labels and “outside content never auto-promotes” invariant | P0 | `docs/memory.md:92-97`, `server/memory-trust.ts:1-90` |
| Memory journal/undo | Safe editing and recovery | ✅ | Build append-only journal outside agent-writable scope with diffs/undo | P1 | `server/memory-journal.ts:1-45` |
| Conversation search across sessions | Durable knowledge retrieval | ✅ | Build local FTS search with bounded snippets and privacy filters | P1 | `server/message-search-query.ts`, `server/past-chats.ts` |
| Explicit memory delete/forget | Privacy and correctness | ✅ | Build exact-fact forget with confirmation when ambiguous | P1 | `docs/memory.md:99-106` |

## 7.6 Goals / Verification

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Bounded team goal runs | Multi-step goals with coordinator/worker loop | ✅ room/team | Build explicit goal record + max turns + blocked/limit outcomes | P1 | `server/group-goal-run.ts:114-170`, `:214-330` |
| Finish guard: open plans, announced-but-not-done, claims | Stops premature “done” replies | ⚠️ heuristic | Build deterministic completion checks + optional model reviewer; avoid regex-only reliance | P1 | `server/host/finish-guard.ts:1-45` |
| Claim/evidence checks | Requires tool evidence for claims | ✅ | Build evidence-linked claims; show unverified claims distinctly | P1 | `server/claim-check.ts`, `server/host/finish-guard.ts:1-20` |
| Loop/progress guards | Stops repeated failing actions | ✅ | Build progress counters and identical-error streak stop | P0 | `docs/runtime-contract.md:87-95`, `server/host/loop-guard.ts:1-45` |
| Workspace checkpoints/rollback | Undo agent file changes | ✅ shadow git | Build checkpoints per turn with excludes and diff view; do not touch user `.git` | P0 | `server/checkpoints.ts:1-8`, `:24-115` |
| Goal acceptance tests / verification gate | Ensure coding tasks meet criteria | ⚠️ partial | Build explicit acceptance criteria + command/test evidence before “done” | P0 | `docs/runtime-contract.md:23`, `:89-95`; `server/host/finish-guard.ts` is heuristic |
| Health scanner (read-only failure grouping) | Find recurring harness/tool failures | ✅ Sentinel | Build read-only local diagnostics with normalized signatures, no raw content | P2 | `docs/sentinel.md:1-125` |

## 7.7 Steering / Recovery

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Mid-turn steer queue | User can correct while agent works | ✅ | Build persisted queue, inject between tool rounds, never mid-tool-batch | P0 | `server/steer-queue.ts:1-115`, `server/drivers/openai-chat.ts:107` |
| Stop-then-steer semantics | Stop must not lose queued follow-up | ✅ | Build durable pending queue restored after restart | P0 | `server/steer-queue.ts:1-5`, `:70-95` |
| Admission/one-turn-per-conversation | Avoid concurrent turns corrupting thread | ✅ | Build per-conversation lock/admission with typed wait reasons | P0 | `docs/runtime-contract.md:37-38`, `server/admission.ts` |
| Restart reconciliation with outward-action detection | Avoid duplicate sends/payments after crash | ✅ | Build activity ledger of outward actions; never rerun if outward action happened | P0 | `docs/runtime-contract.md:70-85`, `server/runtime/runtime.ts:80-125` |
| Idempotent wake/inbox delivery | Exactly-once result wake across restarts | ✅ | Build transactional inbox + delivered markers | P0 | `docs/runtime-contract.md:45-46`, `server/runtime/store.ts:146-160` |
| Stuck-work recovery/automatic recovery | Recover interrupted or stalled jobs | ✅ | Build watchdog with progress heartbeat and bounded retry | P1 | `server/stuck-work.ts`, `server/automatic-recovery.ts`, `server/resume-recovery.ts` |
| Turn cancellation cascade | Stopping parent stops descendants cleanly | ✅ | Build tree-aware cancellation with typed outcomes | P0 | `docs/runtime-contract.md:47-48`, `server/runtime/runtime.ts:577-600` |

## 7.8 Subagents / Automation

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Durable delegated assignments (`work`/`consult`/`notify`) | Multi-agent collaboration without ad-hoc state | ✅ | Build one assignment schema/tree; avoid separate delegation ledgers | P0 | `docs/runtime-contract.md:3-25`, `server/runtime/types.ts:1-150` |
| Dedupe, depth, ancestor-loop, budget guards | Prevent agent storms | ✅ | Build depth cap (Duskbot 4), duplicate-brief dedupe, no work back to ancestor, request budgets | P0 | `docs/runtime-contract.md:36`, `:118-131` |
| Shared-answer joining for identical requests | Saves cost and avoids duplicate work | ✅ | Build only with strict privacy checks (same audience/folder) | P2 | `docs/runtime-contract.md:38`, `server/same-request.ts` |
| Question/card parking + resume | Human-in-the-loop without blocking unrelated work | ✅ | Build typed `needs_input` with card ids and answer resume | P0 | `docs/runtime-contract.md:40-44` |
| Background jobs supervised by OS process | Long-running watchers/pollers | ✅ Unix/cloud; ❌ Windows | Build supervisor with restart/backoff, caps, logs, secret scrubbing; support Windows via Job Objects | P1 | `docs/background-jobs.md:1-75`, `server/jobs/supervisor.ts` |
| Job → bot notify with outside-data taint | Watchers wake agent without prompt injection | ✅ | Build event ingestion marked outside/untrusted; never let it start jobs | P0 | `docs/background-jobs.md:25-37`, `:85-95` |
| Routines: once/daily/weekdays/interval/cron | User automation | ✅ | Build IANA timezone cron, DST handling, missed-run policy, overlap prevention | P1 | `docs/routine-schedules.md:1-40`, `:105-145` |
| Webhooks / app events / inbound email triggers | Event-driven automation | ✅ | Build signed/idempotent event ingress with rate limits and outside lineage | P1 | `docs/routine-schedules.md:43-60`, `docs/runtime-contract.md:14` |
| Checks before model + read-and-draft | Quiet ticks cost zero; safe triage | ✅ | Build deterministic pre-checks and allow-only read/draft runs | P1 | `docs/proactive-routines.md:1-100` |
| `run_now(test:true)` dry-run | Safe testing of automations | ✅ | Build test mode that forbids sends/payments and reports intended actions | P1 | `docs/routine-schedules.md:129-138` |
| Desktop wake/catch-up policy | Laptop-sleep reality | ✅ 12h catch-up + keep-awake | Build explicit missed-run receipts and never silently replay every tick | P1 | `docs/routine-schedules.md:85-115` |

## 7.9 Git / SCM

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Shadow-git per-turn checkpoints | Undo file edits without touching user repo | ✅ | Build isolated shadow repo with excludes, size caps, GC, timeouts | P0 | `server/checkpoints.ts:1-8`, `:24-115`, `:133-181` |
| Diff/restore from checkpoint | Review and rollback agent changes | ✅ | Build file-level diff, restore, and pre-restore safety checkpoint | P0 | `server/checkpoints.ts:509-530` |
| Exclude secrets/build/media from snapshots | Prevent giant/leaky checkpoints | ✅ | Build strong default excludes and user overrides | P0 | `server/checkpoints.ts:24-115` |
| First-class worktree isolation per task/thread | Parallel coding agents must not fight over one checkout | ❌ not found | **Build** real git worktree/branch lifecycle, merge/rebase conflict handling, cleanup | P0 | Search found no worktree module; `server/checkpoints.ts` uses the word `worktree` only for the working directory |
| Diff review UI + inline comments | Human code review of agent changes | ⚠️ partial via external connectors/shell | Build built-in diff viewer, hunk approval, PR description generation | P1 | No dedicated review module found; connectors and shell only |
| PR/issue integration and CI status | Close the coding loop | ⚠️ via MCP/connectors/shell | Build GitHub/GitLab provider with checks, review comments, merge gating | P1 | `README.md:147-158`; no first-party SCM orchestration module found |
| Commit signing / user git identity safety | Avoid surprising commits | ✅ checkpoints use synthetic author + no-verify; does not touch user git | Build separate checkpoint identity and never mutate user index/HEAD by default | P0 | `server/checkpoints.ts:1-2`, `:190-200`, `:300-310` |

## 7.10 UI / UX

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Chat-as-contacts + rooms | Intuitive multi-agent mental model | ✅ | Build clear agent/thread/room hierarchy; avoid exposing raw session IDs | P1 | `README.md:52-73` |
| Bot panel: memory, permissions, routines, model, usage | One place for agent configuration | ✅ | Build per-agent settings with least-privilege defaults | P1 | `README.md:75-88` |
| Approval cards with one-tap actions | Human control in flow | ✅ | Build keyboard-accessible cards, clear risk summary, exact grant scope | P0 | `README.md:44`, `docs/approval-levels.md:174-197` |
| Live computer/browser view + human takeover | Trust and captcha/sign-in handoff | ✅ | Build live view, pause-agent-on-takeover, audit who controlled | P1 | `README.md:90-105`, `docs/computer-use-integration.md` |
| Rich output: tables, files, widgets, HTML apps | Agents need to present work | ✅ | Build sandboxed rich rendering with CSP; avoid arbitrary HTML without isolation | P1 | `README.md:54-63`, `server/chat-widgets.ts`, `server/pages/` |
| Voice calls/dictation | Hands-free use | ✅ | Build optional voice layer behind provider interface; keep consent explicit | P2 | `docs/voice-mode.md:1-90` |
| Onboarding with no account required | Low-friction local start | ✅ | Build local-first onboarding; optional account only for cloud | P2 | `README.md:171-196` |
| Accessibility/responsive/phone layouts | Real product quality | ⚠️ phone polish ongoing | Build responsive/a11y gates from day one; test real mobile | P1 | `README.md:196`, `apps/mobile/`, `src/mobile/` |

## 7.11 Desktop / Mobile / Remote

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Local server bound to loopback | Simple local security model | ✅ | Build loopback default; require explicit auth for non-loopback | P0 | `README.md:228-238`, `:251-258` |
| Pairing code + long-lived paired sessions | Easy phone/remote onboarding | ✅ | Build single-use short-lived pairing, hashed tokens, revoke UI | P0 | `server/sessions.ts:1-35`, `:313-430` |
| Remote transports: direct/SSH/HTTPS/Tailscale/tunnel/relay | Works across networks | ✅ | Build pluggable transport with E2E encryption; avoid requiring vendor relay | P1 | `README.md:220-238`, `:262-273` |
| Phone app + companion sidecar | Native mobile presence | ✅ Capacitor + companion | Build thin mobile client + secure relay; avoid duplicating full engine on phone | P2 | `apps/mobile`, `apps/companion`, `README.md:190-196` |
| Phone web PWA | No-install access | ⚠️ no offline/push | Build PWA shell with explicit offline limits | P2 | `docs/phone-web-app.md:1-30` |
| Desktop owns browser/computer drivers | OS permission identity matters | ✅ | Keep OS-privileged helpers in desktop app, not headless server | P1 | `docs/computer-use-integration.md:36-50` |
| Remote bot execution on VPS/cloud | 24/7 routines and computers | ✅ | Build clear local vs remote placement and data-movement UX | P2 | `README.md:190-196`, `:262-273` |

## 7.12 Persistence / Export

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| SQLite WAL + transactional state | Crash-safe local persistence | ✅ | Build SQLite with WAL, migrations, transactions, integrity checks | P0 | `server/message-db.ts:43-105`, `server/runtime/store.ts:113-160`, `:239-260` |
| Atomic owner-only file writes | Prevent torn/leaky files | ✅ | Build atomic temp+rename, `0600`/ACL, fsync where available | P0 | `server/atomic.ts`, `docs/memory.md:164-168`, `server/sessions.ts:216-235` |
| Encrypted workspace backup/restore | Portable disaster recovery | ✅ | Build versioned backup with password-derived key, manifest, integrity check | P1 | `README.md:186-188`, `:247`, `server/workspace-backup.ts` |
| Team/package export with sanitization | Share agents without secrets | ✅ | Build explicit allowlist export; scan/redact secrets; import paused/off | P1 | `docs/team-sharing.md:1-80` |
| Import from other assistants | Migration path | ✅ | Build importers for common formats; mark imported memory unverified | P2 | `README.md:156-169`, `docs/memory.md:14-18` |
| Data directory separation + backup exclusions | Avoid syncing secrets/caches | ✅ | Build clear data dir layout and exclude lists | P1 | `docs/files.md:1-90`, `docs/memory.md:142-162` |
| Retention/rotation | Keep DB/log growth bounded | ✅ | Build log rotation, thread retention, usage month files | P1 | `server/thread-log-rotation.ts`, `server/thread-retention.ts`, `server/usage-ledger.ts:1-10` |

## 7.13 Observability / Cost

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Per-turn usage/cost ledger | Budgeting and accountability | ✅ | Build append-only per-turn rows with tokens/cost/model/trigger/trace | P0 | `server/usage-ledger.ts:1-60` |
| Daily spend views, caps, forecasts | Prevent surprise bills | ✅ | Build per-bot/routine caps and forecasts; pause or warn at cap | P1 | `server/spend.ts:1-20`, `:254-360`, `server/usage-daily.ts:1-80` |
| Trace fields (turnId/parent/outcome/steps/tools) | Debug multi-agent chains | ✅ | Build trace context propagated across subagents/tools | P1 | `server/usage-ledger.ts:33-58` |
| Read-only diagnostics with privacy | Support without raw prompt leakage | ✅ Sentinel | Build normalized signatures + evidence refs; no raw content in reports | P2 | `docs/sentinel.md:1-125` |
| Local-only telemetry default | Privacy | ⚠️ opt-out analytics; EU off | Build **opt-in** analytics, local-first; never send prompt content | P0 | `docs/analytics.md:3-17`, `:69-75` |
| Session summaries via user's AI | Product learning | ⚠️ opt-in, scrubbed | Build only with explicit consent, local model option, clear preview/delete | P2 | `docs/analytics.md:9-17`, `:37-45` |
| Decision/approval audit log | Security review | ✅ | Build tamper-evident local audit log | P1 | `server/decision-log.ts`, `docs/decision-model.md:89-104` |

## 7.14 Testing / QA

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Unit + API + driver contract + e2e layers | Confidence across boundaries | ✅ | Build test pyramid with fake providers + real server fixtures | P0 | `docs/development.md:57-100` |
| Isolated fixture launcher | Never mutate user data during QA | ✅ `control:dusk` | Build fixture launcher with temp home/data/ports and explicit URL | P0 | `docs/verification/README.md:1-35` |
| Fake CLIs for provider contracts | Test argv/env/approvals/interrupts | ✅ | Build deterministic fake provider binaries; test real edge modes | P0 | `docs/development.md:70-85`, `server/testing/` |
| No-sleep/event-driven tests | Reduce flakiness and time | ✅ house rule | Build event wait helpers; ban sleeps in CI | P1 | `docs/development.md:92-97` |
| CI scoping + sharding + platform smokes | Fast PRs, full release safety | ✅ | Build affected-area CI selection + scheduled full matrix | P1 | `docs/ci.md:1-120` |
| Benchmark/evals | Measure performance/quality changes | ✅ multiple bench/eval scripts | Build fixed task/benchmark sets before changing defaults | P1 | `package.json:61-69`, `docs/agents-tool-bridge.md:25-39`, `server/decider/room-routing.eval.test.ts` |
| Live evals gated by env | Avoid spend/noise in CI | ✅ | Build opt-in live evals with cost bounds | P2 | `docs/decision-model.md:213-220` |
| Avoid giant monolithic tests | Maintainability | ⚠️ `index.test.ts` 12k lines | Split tests by domain; avoid one mega API test file | P1 (avoid) | measured file size |

## 7.15 Packaging / Release

| Capability | Why it matters | Duskbot status | Aleph should build / avoid | Priority | Evidence |
|---|---|---|---|---|---|
| Electron packaging for mac/win/linux | Real desktop distribution | ✅ electron-builder | Build signed installers + notarization + auto-update | P1 | `package.json:86-97`, `docs/releasing.md:1-30` |
| Bundled server/companion/native helpers | No user toolchain install | ✅ extensive prepare scripts | Build deterministic bundling with hashes; avoid runtime downloads | P1 | `package.json:72-86`, `docs/computer-use-integration.md:1-80` |
| Signed release metadata + SHA256SUMS | Supply-chain integrity | ✅ | Build signed manifest, checksums, update policy | P0 | `docs/releasing.md:20-50`, `:95-130` |
| Delta updates / block maps | Smaller updates | ✅ | Build content-defined chunk maps + full fallback | P2 | `docs/releasing.md:63-95` |
| Docker/server package/CLI package | Self-hosting/headless | ✅ | Build reproducible server image + npm package + systemd docs | P1 | `docs/releasing.md:32-40`, `deploy/` |
| Release gate requires full-platform CI | Avoid shipping untested OS | ✅ | Build CI gate on exact release commit/tree | P0 | `docs/releasing.md:10-25` |
| Changelog/release notes pipeline | User-facing change history | ✅ | Build curated release notes + links | P2 | `docs/releasing.md:115-130` |
| Avoid huge platform matrix early | Cost/time | ⚠️ very heavy | Start with one primary platform; add OS via CI matrix after core stabilizes | P1 (avoid overreach) | `package.json:86-104`, `.github/workflows/` |

---

# 8. P0 / P1 / P2 Adoption List for Aleph

## P0 — Build First (inference)

1. **Durable job runtime contract** — one assignment record/tree, typed outcomes, SQLite event log, exactly-once wake/report, restart reconciliation, outward-action idempotency. This is Duskbot's strongest architectural idea. (`docs/runtime-contract.md:3-131`, `server/runtime/runtime.ts`, `server/runtime/store.ts`)
2. **Layered approval + safety floor + secret vault** — levels, exact-scope grants, read-only exemptions, non-overridable forbidden actions, redaction, credential references. Default to **Ask/edits**, not Full. (`docs/approval-levels.md:34-60`, `:135-197`, `server/safety-floor-gate.ts`, `server/drivers/chat-tool-approval.ts`)
3. **Context discipline** — context window budgeting, structured compaction, cache-stable memory snapshots, bounded tool results, delta replay for resumed sessions. (`server/context-budget.ts`, `server/compaction-summary.ts`, `server/memory-snapshot.ts`, `server/delta-context.ts`, `server/drivers/chat-turn-budget.ts`)
4. **Provider SPI + capability matrix** — thin adapters with declared resume/reviewer/approval/subagent capabilities; never special-case provider names in core policy. (`server/contracts.ts`, `server/runtime/capabilities.ts`, `server/runtime/level.ts`)
5. **Per-turn checkpoints + verifiable completion** — shadow-git snapshot/restore, explicit acceptance checks, evidence-backed “done” claims, loop/stuck guards. (`server/checkpoints.ts`, `server/host/finish-guard.ts`, `server/host/loop-guard.ts`)
6. **Sandbox boundary** — process/network/filesystem isolation with egress policy and internal capability tokens for tool calls. (`docs/bot-box.md:1-117`)
7. **Usage/cost ledger + trace propagation** — per-turn tokens/cost/model/trigger/parent, caps and forecasts. (`server/usage-ledger.ts`, `server/spend.ts`)
8. **Real Git worktree isolation and safe checkpointing** — Duskbot has shadow checkpoints but no first-class worktree/PR flow; Aleph Code should own this. (`server/checkpoints.ts:1-8`; search result)

## P1 — High-Value Differentiators

- **Trusted memory model:** Markdown source of truth + FTS/local embeddings + RRF + provenance/taint tracking + journal/undo. (`docs/memory.md`, `server/memory-recall.ts`, `server/memory-trust.ts`)
- **Steer queue + stop-then-steer + persisted queue.** (`server/steer-queue.ts`)
- **MCP client with per-turn scoped tokens, tool hints, result budgets, allow/exclude selection.** (`server/contracts.ts`, `docs/tool-selection.md`, `docs/approval-levels.md:24-32`)
- **Background job supervisor + event-triggered routines + cron/timezone/DST/missed-run policy.** (`docs/background-jobs.md`, `docs/routine-schedules.md`)
- **Human-in-the-loop cards:** typed `needs_input`, approvals, credential/sign-in cards, takeover; live browser/computer view. (`docs/runtime-contract.md:40-44`, `README.md:90-105`)
- **Local/remote pairing + encrypted relay** with hashed sessions, lockout, revocation. (`server/sessions.ts`, `README.md:220-258`)
- **Import/export with strict sanitization and paused-by-default imports.** (`docs/team-sharing.md`)
- **CI with isolated fixtures, fake providers, no-sleep tests, release gates.** (`docs/verification/README.md`, `docs/ci.md`)
- **Diff review, PR/issue integration, CI status, merge gating** for coding workflows. (Inference; Duskbot only partial via shell/connectors)

## P2 — Later / Optional

- Voice calls/dictation, notch/ambient UI, rich widget/HTML apps, multi-agent rooms, decision model routing (Jev/OpenRouter fail-open), team/cloud dashboards, phone companion, PWA, delta app updates, sentinel health scanner, cloud/VPS computer fleets.

---

# 9. What Aleph Should Avoid

1. **Do not copy Duskbot code into commercial Aleph** without resolving PolyForm Noncommercial licensing. Reimplement contracts/ideas cleanly. (`LICENSE`, `README.md:364`, `:379`)
2. **Do not default to Full access.** Duskbot's own docs make Full the default and allow instant escalation from any API client; Aleph should default to supervised Ask/edits and require explicit, confirmed escalation. (`docs/approval-levels.md:34-60`)
3. **Do not trust loopback as owner on shared/hosted deployments.** Require explicit auth mode and bind loopback only by default. (`README.md:251-258`, `:286`)
4. **Do not copy the 16k-line monolith.** Keep server composition modular; route/domain modules should not import a giant `index.ts`. (`server/index.ts`, measured)
5. **Do not depend on subscription-CLI impersonation or borrowed consumer tokens.** Duskbot's own proposal flags account-ban and terms risk; use official APIs/CLIs and per-provider legal review. (`docs/providers-unified.md:13-17`, `:62-72`, `:149-158`)
6. **Do not ship opt-out analytics by default.** Aleph should be opt-in, local-first, with preview/delete. (`docs/analytics.md:3-17`)
7. **Do not rely on regex/heuristic guards as security boundaries.** Use them as UX/loop-quality aids, backed by sandboxing, allowlists, and deterministic checks. (Inference from `server/host/finish-guard.ts`, `server/memory-trust.ts`, `server/host/loop-guard.ts`)
8. **Do not spread across every platform/cloud/mobile surface early.** Duskbot's scope (desktop + mobile + companion + relay + cloud + dashboard + site + multiple integrations) creates huge maintenance cost. (Inference from repo tree and docs)
9. **Do not build background jobs only for Unix or routines that silently fail on sleep.** If Aleph promises automation, support Windows process control and explicit missed-run semantics. (`docs/background-jobs.md:68-75`, `docs/routine-schedules.md:85-115`)
10. **Do not leave provider keys unbrokered in sandboxes.** Duskbot documents this gap for some CLIs; Aleph should broker all credentials or clearly flag unsupported ones. (`docs/bot-box.md:58-97`)
11. **Do not over-invest in deferred tool discovery unless measured.** Duskbot's live eval found no cost win for normal models, only small-window benefit. (`docs/agents-tool-bridge.md:25-39`)
12. **Do not treat proposal docs as shipped features.** Example: unified provider handling is explicitly research-only. (`docs/providers-unified.md:3`)

---

# 10. Confirmed vs Inferred Note

## Confirmed facts

Duskbot is an active, large, source-available Electron/Node multi-agent product. It has:

- a durable assignment/job runtime with SQLite events, restart reconciliation, budgets, envelopes, and invariants;
- many provider drivers via CLI/ACP/API and an explicit capability matrix;
- SQLite persistence with branching conversations and steer queues;
- sophisticated context compaction, delta replay, and hybrid long-term memory;
- approval levels, safety floor, vault, sandboxing, egress/harness gates, and pairing/session security;
- shadow-git checkpoints, routines, background jobs, and team goal runs;
- desktop/mobile/remote surfaces and extensive tests/release automation.

It also has confirmed gaps and risks:

- PolyForm Noncommercial license;
- 16k-line server monolith and 12k-line test file;
- Full access default;
- loopback owner trust;
- opt-out analytics;
- provider-CLI/ToS coupling;
- partial sandbox credential brokering;
- Windows background-job gap;
- no first-class worktree/PR orchestration found;
- several docs explicitly labeled proposals or known gaps.

## Inferences / recommendations

Aleph Code should adopt the **contracts and mechanics**—durable assignment lifecycle, capability-driven adapters, layered approvals with safe defaults, context compaction/cache stability, trusted memory, checkpoints, usage tracing, isolated fixtures, and pairing/remote security—while avoiding the license, monolith, unsafe defaults, telemetry posture, provider-ToS shortcuts, and excessive product breadth.

Priorities P0/P1/P2, “should build / avoid” statements, and risk judgments in this document are recommendations for Aleph, not claims about Duskbot or Aleph's current implementation.
