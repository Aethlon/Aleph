# OpenCode Go: account linking and HARU integration

**Status:** Implemented · November 2026
**Decision:** OpenCode Go supports OpenCode account sign-in (OAuth device flow,
as in OpenCode `/connect`) in HARU, with a Go personal API key as the
alternative for direct or scripted use.

---

## 1. What Go is

OpenCode Go is an optional monthly subscription for a curated set of open coding models. It is separate from OpenCode Zen (pay-as-you-go) and from the free models.

| Plan | Price | Scope |
|---|---|---|
| Go | $10 / month | Single-member workspace, base limits |
| Go Plus | $40 / month | Single-member workspace, higher limits |
| Go Teams | $20 / member / month | Multi-member workspace, 2-member minimum |

The model list changes. As of November 2026 it includes Grok 4.7, GLM-5.3 / 5.3-Flash / 5.2, Kimi K3, DeepSeek V4 Pro, Qwen3.8 Max, MiniMax M3, GPT 6 Luna / 5.6 Luna, and Claude Haiku 5.5. Query the live list instead of pinning it in code.

## 2. How linking actually works

Go accepts either the OpenCode account sign-in (as in OpenCode `/connect`) or a
Go personal API key.

1. Sign in to the [OpenCode Console](https://opencode.ai/console), subscribe to Go / Go Plus / Go Teams, and copy the API key.
2. In OpenCode, run `/connect`, choose **OpenCode Go**, and paste the key.
3. Run `/models` and select `opencode-go/<model-id>`.

### Where the v2 Console hides the Go key

The v2 Console moved the key out of the obvious **Keys** tab. That tab creates
workspace `oc_sk_` keys, which the Go endpoint rejects as an invalid credential.
The key that works is a **personal API key**:

1. Open the account menu in the top-right corner.
2. Go to **Account → Personal API keys → Add API key**.
3. Copy the new key and paste it into HARU (or `opencode auth login opencode-go
   --method key`).

This is an upstream onboarding bug, not a missing feature in Go:
[anomalyco/opencode#56498](https://github.com/anomalyco/opencode/issues/56498),
[#52227](https://github.com/anomalyco/opencode/issues/52227).
`opencode-go` also accepts the **Sign in with OpenCode** device flow, as in
OpenCode `/connect`; the Go personal API key remains available for direct or
scripted use.

The equivalent in a config file is:

```json
{
  "$schema": "https://opencode.ai/config.json",
  "model": "opencode-go/kimi-k3"
}
```

The Go client requirements matter:

- send typical coding-agent traffic;
- send a client-specific `User-Agent` (not a generic SDK name);
- send a stable `x-opencode-session` id per conversation.

A client that cannot send a session id cannot use Go models; it can still use pay-as-you-go models from the balance.

## 3. HARU integration

The current HARU catalog has one `opencode` preset named "OpenCode Zen" pointing at `https://api.opencode.ai/v1`. That is not the Go endpoint and its model list predates the current Go catalog. Split it into two providers:

| Provider id | Name | Base URL | Auth |
|---|---|---|---|
| `opencode-go` | OpenCode Go | `https://opencode.ai/zen/go/v1` | `Bearer` API key |
| `opencode-zen` | OpenCode Zen | existing Zen endpoint | `Bearer` API key |

### Request shape

```http
POST https://opencode.ai/zen/go/v1/chat/completions
Authorization: Bearer oc_sk_...
Content-Type: application/json
User-Agent: haru/<version>
x-opencode-session: <stable-conversation-id>
```

Model ids are `opencode-go/<model-id>` (for example `opencode-go/kimi-k3`).

The provider is OpenAI-compatible at the request level. The two non-standard pieces are the session header and the user agent. The session id should be stable for one conversation and unique across conversations; a UUID created when the run starts is enough.

### Connect flow in HARU

A small, honest flow is better than a fake sign-in:

1. **Settings → Models → Connect OpenCode Go.**
2. A short panel explains the subscription and opens the Console subscribe page.
3. The user pastes the API key. HARU validates it with `GET /models` before saving.
4. The key is stored in the OS keychain, never in `haru.json`, logs or crash reports.
5. The panel shows the connected workspace, the plan, and a "Manage subscription" link.
6. **Disconnect** removes the key and the provider; it does not cancel the subscription.

Do not scrape the Console or automate billing. The key is the contract.

### Session id

`x-opencode-session` is per conversation, not per install:

- create it when the harness session starts;
- reuse it for every turn and tool call in that session;
- do not reuse it across unrelated conversations;
- persist it with the session so a restart keeps the same id.

### Errors to surface

- `401`: the key is wrong or revoked.
- `403`: the plan does not cover the selected model, or the workspace is over a privacy restriction.
- `429`: a Go limit was reached. Say which window (5-hour, weekly, monthly) when the body carries it; offer a free model or the balance fallback.
- `x-opencode-session` missing: the request is treated as a non-Go client; surface that as a configuration error, not a generic 400.

## 4. What not to do

- The OpenCode account sign-in is supported for Go; do not remove the API-key
  path, which remains the alternative for direct or scripted use.
- Do not store the API key in the project config or in a world-readable file.
- Do not send the key in a URL.
- Do not assume the model list is stable; fetch `/models` and cache it with a short TTL.
- Do not use one session id for every conversation; it defeats routing and prompt caching.

## 5. Minimal acceptance test

1. Paste a valid Go key; `GET /models` returns a list.
2. Send one request with `x-opencode-session`; it succeeds.
3. Remove the header; the request fails with the documented client error.
4. Disconnect; the provider disappears and the key is gone from the keychain.
5. A 429 shows the limit window and a fallback action.

### Implementation notes

| Piece | Where |
|---|---|
| Catalog entry (`opencode-go`, base URL, models) | `apps/desktop/src-tauri/src/llm/catalog.rs` |
| Offline presets / thinking translation | `apps/desktop/src-tauri/src/provider_models.rs` |
| Default endpoint and key isolation | `apps/desktop/src-tauri/src/provider_store.rs` |
| `Authorization`, `User-Agent: haru/<version>`, `x-opencode-session` | `apps/desktop/src-tauri/src/swarm/llm.rs` and `apps/desktop/src-tauri/src/llm/mod.rs` |
| Stable per-conversation id (thread id, session id fallback) | `apps/desktop/src-tauri/src/agent/run_loop.rs` |
| Settings row + labels | `apps/desktop/src/components/settings/tabs/ProvidersTab.tsx`, `AgentTab.tsx` |
| Model fallback list | `apps/desktop/src/lib/models.ts` |

The live `/models` probe is authoritative; the preset list exists so the
provider is usable before the first probe. A Go request strips the
`opencode-go/` qualifier from the model id, because that prefix belongs to
OpenCode's config syntax, not the wire format.

## Sources

- OpenCode, [Go](https://opencode.ai/docs/console/go/) and [Go console](https://opencode.ai/console/go).
- OpenCode, [Providers](https://opencode.ai/docs/providers) — `/connect`, model ids.
- OpenCode, [Go harnesses](https://opencode.ai/docs/console/harnesses) — client requirements.
- LiteLLM, [OpenCode Go provider](https://docs.litellm.ai/docs/providers/opencode_go) — API key and base URL conventions.
- HARU, `apps/desktop/src-tauri/src/provider_models.rs` and `apps/desktop/src-tauri/src/llm/catalog.rs` — current presets.
