# Provider configuration (headless server)

How `haru-server` finds a model provider, how it validates that configuration
at startup, and how to point it at OpenAI-compatible, Anthropic, Google, or
OpenCode endpoints — without ever putting a key in a URL, a log line, or the
profile file.

Routing itself lives in `haru-gateway` (`ModelCatalog`): the catalog decides
**which** model runs; `crates/haru-server/src/provider.rs` turns that decision
into an OpenAI-compatible chat-completions request and owns the startup
validation and per-agent override resolution described here. Keys stay where
they already live: the server environment, the in-memory/encrypted model
store (`<data>/model_keys.json`), or — standalone `run` mode only —
`~/.haru/cli.toml`.

## Aethlon stack (planned): Gateway for API calls, Connect for cloud agents

The Aethlon-native deployment uses two sibling services instead of each client
holding vendor keys:

- **Aethlon Gateway** (`C:\Users\jenit\Desktop\BuildPublic\aethlon-gateway`) is
  the OpenAI-compatible front door for **all model API calls**. It owns
  providers, models, aliases (`fast`, `smart`, …), prices, `ae_...` API keys and
  usage/spend tracking. For local testing it runs on
  `http://127.0.0.1:8080/v1`; the hosted target is `https://api.aethlon.xyz/v1`.
  A catalog entry simply points at it:

  ```json
  {"id":"smart","provider":"aethlon-gateway","model":"smart",
   "endpoint":"http://127.0.0.1:8080/v1","api_key_env":"AETHLON_GATEWAY_KEY",
   "tier":"smart","capabilities":["chat","tools","coding"]}
  ```

  The key is an `ae_...` token minted in the gateway admin UI; the wire model is
  the gateway alias (or `provider/model`). `haru-gateway`'s `ModelCatalog` still
  decides *which tier/capability* a task needs; the Aethlon Gateway resolves that
  alias to a real provider/model and records cost.
- **Aethlon Connect** (`C:\Users\jenit\Desktop\BuildPublic\Aethlon-Connect`) is
  the remote-access / reverse-tunnel layer used to **host and reach cloud AI
  agents**: the relay (`relay.aethlon.xyz`) + Rust connector expose approved
  loopback services through private, authenticated tunnels. HARU Desktop
  already links devices this way (`aleph-remote` → `127.0.0.1:4318`); the same
  mechanism is the planned path for cloud-hosted agent runners (e.g. a
  `haru-server` on a VM) so agents can be reached without opening inbound ports
  or publishing public endpoints.

In short: **model calls → Aethlon Gateway; cloud AI agents → Aethlon Connect.**

## Sources and precedence

For `serve` mode, highest priority first:

1. **Per-agent override** (`ProviderOverride { provider, model }`) and the
   profile defaults (see below) — names only, never keys.
2. **Per-request `model`** on a task/orchestration (`POST /v1/tasks`).
3. **`HARU_PROVIDER_MODEL`** / profile `model` default.
4. **Gateway routing** by task kind, tier, and required capabilities
   (`chat` + `tools`, plus `coding` for writable runs).

For the model list itself:

- **`HARU_MODEL_CATALOG_JSON`** wins when set: a JSON array of model specs, or
  `{"models": [...], "default_id": "..."}`. Each entry names its own
  `endpoint` and `api_key_env` (the *name* of the env var holding its key).
- Otherwise the **legacy single-provider variables** build a one-model
  catalog: `HARU_PROVIDER_ENDPOINT`, `HARU_PROVIDER_MODEL`, `HARU_PROVIDER`,
  `HARU_MODEL_ID`, `HARU_MODEL_TIER`, keyed by `HARU_PROVIDER_KEY`.
- Runtime models registered with `POST /v1/admin/models` merge on top and
  persist as metadata in `<data>/models.json` (keys encrypted, never
  plaintext).

Key lookup for a routed model, in order: a key registered in-process, the
encrypted `<data>/model_keys.json` entry, the model's `api_key_env`
environment variable, then the global fallback (`HARU_PROVIDER_KEY`, else
`OPENAI_API_KEY`).

Standalone `run`/`runner` mode (`standalone.rs::resolve_provider_config`)
additionally accepts `--api-key`/`--endpoint`/`--model` flags and falls back
to `~/.haru/cli.toml` (`haru connect`). The startup validator in
`provider.rs` (`validate_models`, `validate_endpoint_url`) is the same check
that path should call; see the integration notes at the end.

## Startup validation (fail fast)

`provider::validate_startup` runs before the listener accepts work and fails
the process with a message naming the variable to fix — never its value —
when:

- **No usable provider.** No model has a key (its `api_key_env` unset/empty,
  no registered or encrypted key) and no fallback key is present. The error
  lists the env var names to set, e.g.
  `no usable provider: no API key is configured for any model; set ANTHROPIC_API_KEY or OPENAI_API_KEY (or HARU_PROVIDER_KEY / OPENAI_API_KEY as a fallback)`.
- **Invalid endpoint.** Every catalog endpoint must be a base URL:
  `http://`/`https://`, a real host (optional numeric port 1–65535), no
  whitespace, no credentials (`user:pass@host` is rejected and the rejected
  value is never echoed), no query string, no fragment, and no trailing
  `/chat/completions` (the server appends it). A local mock at
  `http://127.0.0.1:4318/v1` is fine.
- **Unknown or malformed model.** Empty/whitespace model ids or wire model
  names, empty providers, and duplicate ids are rejected. An explicitly set
  `HARU_PROVIDER_MODEL` must name a catalog id or wire model.
- **Conflicting settings** (`ProviderEnv::validate_against`). When
  `HARU_MODEL_CATALOG_JSON` is set it is authoritative: a legacy
  `HARU_PROVIDER_ENDPOINT`, `HARU_PROVIDER`, or `HARU_MODEL_ID` that disagrees
  with the catalog is an error instead of being silently ignored. On the
  legacy path, an unknown `HARU_MODEL_TIER` is an error rather than a silent
  fall back to `fast`.

A successful check returns a `ProviderSummary` (default model id/provider,
providers with a usable model, usable-model count) — configuration names
only, safe to log.

## Environment variables

Provider-related variables read by `haru-server serve`:

| Variable | Required | Purpose |
|---|---|---|
| `HARU_PROVIDER_KEY` | one key source required | Key for the legacy single model; also the global fallback key for catalog models. Wins over `OPENAI_API_KEY` when both are set. |
| `OPENAI_API_KEY` | alternative | Fallback key when `HARU_PROVIDER_KEY` is unset. |
| `HARU_MODEL_CATALOG_JSON` | no | Full model catalog (JSON array or `{"models": [...], "default_id": ...}`). Replaces the legacy variables below. |
| `HARU_PROVIDER_ENDPOINT` | no (default `https://api.openai.com/v1`) | Legacy OpenAI-compatible base URL. Must not end in `/chat/completions`. |
| `HARU_PROVIDER_MODEL` | no (default `gpt-4o-mini`) | Legacy wire model name; must match the catalog when a catalog is set. |
| `HARU_PROVIDER` | no | Legacy provider label; inferred from the endpoint when unset. Must agree with the catalog default when a catalog is set. |
| `HARU_MODEL_ID` | no (default: the model name) | Legacy catalog id for the single model. |
| `HARU_MODEL_TIER` | no (default `fast`) | Legacy routing tier: `smart`, `coding`, `security`, `design`, `ops`, `search`, `fast`. |
| `<model's api_key_env>` | per catalog entry | Any env var name a catalog entry chooses, e.g. `ANTHROPIC_API_KEY`, `GOOGLE_API_KEY` / `GEMINI_API_KEY`, `OPENCODE_GO_API_KEY`, `DEEPSEEK_API_KEY`. Only presence is checked at startup; the value is never printed. |
| `HARU_ENCRYPTION_KEY` | no | 64 hex chars; encrypts keys registered via `POST /v1/admin/models`. Without it, a per-data-dir key file is generated. |
| `HARU_PROVIDER_TIMEOUT_SECS` | no (default 600, range 10–3600) | Upstream provider call timeout. |
| `HARU_PROVIDER_TEMPERATURE` | no (default `0.2`) | Sampling temperature sent to OpenAI-compatible providers. Set a number to override, or `omit` to leave the field out entirely (e.g. SubQ Savant only accepts `1`). |

Standalone `run`/`runner` mode additionally reads `HARU_PROVIDER_KEY`,
`OPENAI_API_KEY`, `HARU_PROVIDER_ENDPOINT`, `HARU_PROVIDER_MODEL` (flag
values `--api-key`/`--endpoint`/`--model` win) and the `[provider]` block of
`~/.haru/cli.toml` (`id`, `model`, `endpoint`, `api_key`, `api_key_env` —
written by `haru connect`).

Per-model catalog fields: `id`, `provider`, `model`, `endpoint`, `api_key_env`
(name only), `tier`, `capabilities` (a runnable worker needs `chat` +
`tools`; writable runs also need `coding`), `context_window`,
`input_cost_per_mtok`, `output_cost_per_mtok`.

### Provider presets (OpenAI-compatible base URLs)

The headless transport speaks one shape — `POST {endpoint}/chat/completions`
with a bearer key — so use each vendor's OpenAI-compatible base URL:

| Provider | `endpoint` | `api_key_env` example | Example wire models |
|---|---|---|---|
| OpenAI | `https://api.openai.com/v1` | `OPENAI_API_KEY` or `HARU_PROVIDER_KEY` | `gpt-4o-mini` |
| Anthropic | `https://api.anthropic.com/v1` (OpenAI-compatible layer) | `ANTHROPIC_API_KEY` | `claude-sonnet-5`, `claude-haiku-4-5` |
| Google Gemini | `https://generativelanguage.googleapis.com/v1beta/openai` | `GOOGLE_API_KEY` or `GEMINI_API_KEY` | `gemini-2.5-flash`, `gemini-2.5-pro` |
| OpenCode Go | `https://opencode.ai/zen/go/v1` | `OPENCODE_GO_API_KEY` | `deepseek-v4.1-flash`, `deepseek-v4-pro`, `kimi-k3` |
| DeepSeek | `https://api.deepseek.com` | `DEEPSEEK_API_KEY` | `deepseek-chat`, `deepseek-v4-flash` |
| OpenRouter | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` | `anthropic/claude-sonnet-5`, `deepseek/deepseek-v4-pro` |
| Custom / local | your base URL, e.g. `http://127.0.0.1:11434/v1` | any name you choose | whatever the endpoint serves |

Examples:

```bash
# Legacy single provider (OpenCode Go):
export HARU_PROVIDER_ENDPOINT=https://opencode.ai/zen/go/v1
export HARU_PROVIDER_MODEL=deepseek-v4.1-flash
export HARU_PROVIDER_KEY=sk-...

# Multi-provider catalog (keys stay in their own env vars):
export HARU_MODEL_CATALOG_JSON='{
  "default_id": "smart",
  "models": [
    {"id":"smart","provider":"anthropic","model":"claude-sonnet-5",
     "endpoint":"https://api.anthropic.com/v1","api_key_env":"ANTHROPIC_API_KEY",
     "tier":"smart","capabilities":["chat","tools","coding"]},
    {"id":"fast","provider":"openai","model":"gpt-4o-mini",
     "endpoint":"https://api.openai.com/v1","api_key_env":"HARU_PROVIDER_KEY",
     "tier":"fast","capabilities":["chat","tools","coding"]}
  ]}'
export ANTHROPIC_API_KEY=sk-ant-...
export HARU_PROVIDER_KEY=sk-...
```

(PowerShell: `$env:HARU_PROVIDER_KEY = "sk-..."` etc.)

`GET /v1/models` lists the effective catalog (ids, providers, tiers,
capabilities) without keys or key-variable names.

## Profile defaults and per-agent overrides

`PUT /v1/profile` accepts two optional name-only defaults:

```json
{ "provider": "anthropic", "model": "claude-sonnet-5" }
```

- `provider` is stored lowercased; `model` keeps its case. A present-but-empty
  value (`""`) clears that default; an absent field leaves it unchanged.
- They persist in `<data>/profile.json` alongside the identity fields. There
  are no secrets in this file — a key field is never read from or written to
  it.

Agents and tasks resolve through
`provider::resolve_with_override(config, override, selector, task, writable)`
with this precedence: override `model` → override `provider` (first catalog
model of that provider) → explicit request selector → gateway tier routing.
`ProviderOverride::new(provider, model)` trims/lowercases and treats empty as
unset (pass `profile.provider_defaults()` for the profile-level pin).

An override naming a provider that is not in the catalog, a model that is not
in the catalog, or a mismatched provider/model pair is rejected before any
routing or key lookup, e.g.
`provider 'cohere' is not configured; configured providers: anthropic, openai`.
`provider::validate_override` exposes the same check for registry load time,
and `provider::configured_providers` lists what is configured.

## Redaction guarantees

- Startup and resolution errors name env vars and model/provider names, never
  key values. Endpoint validation never echoes the rejected value (it may
  contain credentials).
- `ProviderTarget`'s `Debug` output prints `api_key: "[redacted]"`.
- Provider HTTP error bodies pass through `redact_provider_error` (configured
  secrets plus any `Bearer …` / `?token=…` fragment) **before** being capped
  into an error string, so headers and keys cannot leak through an upstream
  error. Prompt content is never logged by this module.

## Example: run a headless task

```bash
export HARU_API_TOKEN=$(openssl rand -hex 16)   # 16+ chars, your choice
export HARU_PROVIDER_ENDPOINT=https://api.openai.com/v1
export HARU_PROVIDER_MODEL=gpt-4o-mini
export HARU_PROVIDER_KEY=sk-...
export HARU_DATA_DIR=$PWD/haru-data HARU_OUT_DIR=$PWD/haru-data/out

haru-server serve            # exits immediately with a named-variable error if provider config is invalid

curl -s -X POST http://127.0.0.1:8080/v1/tasks \
  -H "Authorization: Bearer $HARU_API_TOKEN" -H 'content-type: application/json' \
  -d '{"kind":"pr","dir":"'$PWD'","goal":"Review the latest diff for bugs"}'
# → {"id":"task-..."}     then: GET /v1/tasks/<id>, GET /v1/tasks/<id>/events (SSE), GET /v1/tasks/<id>/artifact
```

One-shot without the daemon:

```bash
haru-server run --kind pr --dir . --goal "Review the latest diff" \
  --endpoint https://api.openai.com/v1 --model gpt-4o-mini \
  --api-key "$HARU_PROVIDER_KEY" --json
```

Fail-fast check (no server, no network): point the endpoint at garbage and
start `serve`; it must exit naming `HARU_PROVIDER_ENDPOINT` without printing
the value or any key.

## Testing with a mock/local endpoint

No real key is needed: any OpenAI-compatible stub works, because startup
validation is local (URL shape, model known-ness, key *presence*). This
minimal Python stub answers one chat completion with no tool calls:

```python
# mock_provider.py
import json
from http.server import BaseHTTPRequestHandler, HTTPServer

class H(BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        body = {"choices": [{"message": {"role": "assistant", "content": "mock ok"}}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1}}
        data = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def log_message(self, *a):  # never log headers or bodies
        pass

HTTPServer(("127.0.0.1", 4319), H).serve_forever()
```

```bash
python3 mock_provider.py &
export HARU_PROVIDER_ENDPOINT=http://127.0.0.1:4319/v1
export HARU_PROVIDER_MODEL=mock-1
export HARU_PROVIDER_KEY=mock-key-not-real
haru-server run --kind pr --dir . --goal "say ok" --json   # reaches the mock, no real provider
```

Loopback `http://` endpoints are accepted by validation; non-loopback
endpoints should use `https://`.

Unit tests (no network, no ambient env keys): `cargo test -p haru-server`

- `provider::tests::missing_provider_key_fails_and_names_the_variable`
- `provider::tests::one_valid_provider_passes`
- `provider::tests::invalid_urls_are_rejected_without_echoing_secrets`
- `provider::tests::unknown_explicit_model_and_conflicting_env_are_rejected`
- `provider::tests::per_agent_override_resolution`
- `provider::tests::redaction_covers_targets_and_error_text`
- `provider::tests::registry_startup_validation_uses_registered_keys`
- `profile::tests::provider_defaults_persist_and_clear`

## Integration points for the owning modules

This slice intentionally does not edit `main.rs`, `standalone.rs`,
`orchestration.rs`, `agent.rs`, or the orchestrator crate. Wiring is three
small hunks:

1. **`main.rs` (`serve`, after the `ModelRegistry` is built, before serving)**
   — fail fast at startup:

   ```rust
   let provider_env = crate::provider::ProviderEnv::from_env();
   provider_env
       .validate_against(&gateway)
       .map_err(|error| anyhow::anyhow!("provider configuration: {error}"))?;
   let summary = crate::provider::validate_startup(
       &models,
       !api_key.trim().is_empty(),
       provider_env.model.as_deref(),
   )
   .map_err(|error| anyhow::anyhow!("provider configuration: {error}"))?;
   tracing::info!(default_model = %summary.default_model_id,
                  providers = ?summary.configured_providers,
                  "provider configuration validated");
   ```

   (`gateway` must be cloned before it moves into `ModelRegistry::new`, or
   `validate_against` can run on the pre-move value.)

2. **`standalone.rs::resolve_provider_config`** — call
   `crate::provider::validate_endpoint_url(&endpoint)` on the resolved
   endpoint and `validate_models(&[spec], ...)` on the single-model spec, so
   one-shot runs fail with the same named-variable messages instead of
   failing on the first provider call.

3. **Per-agent overrides (agent registry in `agents.rs`)** — the registry
   already stores `provider`/`model` strings on each agent profile
   (empty = unset), and `create_agent_task` currently forwards only `model`
   as the task selector; `provider` does not reach routing yet. To wire it
   through (all in `agents.rs` / `main.rs` / `agent.rs`, owned by those
   slices):

   ```rust
   // agents.rs: reject an agent whose provider/model is not configured,
   // at create/update time (400 invalid_request) and before task creation:
   let provider_override = crate::provider::ProviderOverride::new(
       Some(&agent.provider),
       Some(&agent.model),
   );
   crate::provider::validate_override(&state.config, &provider_override)
       .map_err(|error| AgentError::Invalid(error))?;
   ```

   Then carry the override on the task and resolve with it:

   ```rust
   // main.rs: CreateTask gains a transient (not wire-required) field:
   //   #[serde(default, skip)] pub provider_override: Option<crate::provider::ProviderOverride>,
   // agents.rs create_agent_task: set it from the agent profile above
   //   (request.model still wins for the selector merge already done there;
   //   pass the override with model=None in that case, or drop the merge and
   //   let resolve_with_override's precedence apply).
   // agent.rs run(): replace provider::resolve(...) with
   provider::resolve_with_override(
       config,
       request.provider_override.as_ref(),
       request.model.as_deref(),
       task_kind,
       writable,
   )
   ```

   `ProviderOverride::new` accepts the registry's plain strings directly
   (`Some("")` → unset). The orchestrator roster (`haru-orchestrator`) has no
   provider/model fields; workers there resolve through the same
   `resolve_with_override` seam with `None` (or a profile-derived override
   from `config.profile.provider_defaults()`) until roster entries pin one.
   `resolve` keeps its current signature and behavior, so existing callers
   are unaffected until migrated.
