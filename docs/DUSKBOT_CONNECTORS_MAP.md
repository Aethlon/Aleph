# Duskbot Connectors & Integrations Map — Aleph Code Implementation Plan

**Status:** Read-only research note for Aleph Code.
**Inspected repository:** `C:\Users\jenit\Desktop\duskbot` (read-only; no Duskbot file was edited, created, deleted, built, or committed).
**Output scope:** This new document only (`docs/DUSKBOT_CONNECTORS_MAP.md`). No Aleph code, config, or other docs were changed.
**Companion note:** `docs/DUSKBOT_ALEPH_CODE_CHECKLIST.md` (broad Duskbot → Aleph checklist). This document is the connector/integration deep dive.

> **License warning (critical):** Duskbot is **source-available under PolyForm Noncommercial 1.0.0**, not an OSI-approved open-source license. Commercial use requires a separate license from Duskbot (`LICENSE:1-15`, `README.md:364`, `docs/legal/license.md`). Do **not** copy Duskbot source code, schemas, prompt text, or UI copy into Aleph Code unless commercial licensing is resolved. Reuse the architecture, contracts, invariants, and product behavior by **clean reimplementation**.

---

## 0. How to Read This Document

| Marker | Meaning |
|---|---|
| **[C]** Confirmed | Present in Duskbot source or docs, backed by `file:line` evidence. |
| **[I]** Inferred | Aleph recommendation, priority, risk judgment, or generalization. Not a claim about Aleph's current code. |
| **P0 / P1 / P2** | Recommended Aleph priority: P0 = foundational security/correctness; P1 = high-value integrations; P2 = later/scale-dependent. |

**Confirmed facts** come from static inspection of Duskbot source, tests, docs, and config. **Inferred** material is the Aleph design in Sections 5–7.

---

## 1. Executive Summary

Duskbot does not have one "connector" subsystem. It has **nine overlapping integration layers** that all converge on the bot tool surface:

1. **Composio connected apps** (person's own Composio project key, an optional managed broker, or Composio Connect over MCP) — `server/composio.ts`, `docs/composio.md`.
2. **Vendor-hosted MCP directory** — 65 OAuth + 6 open remote MCP apps merged into the same catalog (`server/connectors/remote-mcp.ts:13-100`).
3. **Token apps + native OAuth connectors** — 12 pasted-token apps and 9 native device/code/fragment sign-ins, sealed in `app-tokens.json.enc`, exposed as either the vendor's MCP server or a loopback `api_request` MCP endpoint (`shared/app-tokens.ts:32-55`, `shared/native-connectors.json:1-206`, `server/app-tokens/*`).
4. **Custom MCP servers** — stdio command or HTTP/SSE URL, with DCR/PKCE OAuth, client metadata document, pre-registered app config, health checks, result budgets, MCP Apps UI extension, and organization allowlists (`docs/custom-mcp-servers.md`, `server/mcp-*.ts`).
5. **Duskbot as an MCP server** — external agents drive Duskbot through `duskbot mcp` (20 tools, stdio JSON-RPC) (`docs/mcp-server.md:120-155`, `scripts/mcp-server.ts`).
6. **First-party channels** — Slack workspace + per-bot Slack apps (`server/slack/*`), IMAP/SMTP email (`server/email/*`), and messengers Telegram/Discord/SMS/chat-email (`server/messengers/*`).
7. **Paired phone apps as bot tools** — `PHONE_*` tools over the `device` MCP server (`server/phones/*`, `shared/phone-apps.ts`).
8. **Event ingress** — inbound webhooks on a separate loopback listener, Composio app-event triggers via the broker queue, and bot mail via the Cloudflare inbound-mail edge (`server/webhooks.ts`, `server/app-triggers.ts`, `server/bot-mail.ts`).
9. **Credential/Vault layer** — saved secrets, saved logins + 1Password, secret refs/files, sealed fields, phone HPKE secret envelopes, and per-bot outbound approvals (`server/secret-vault.ts`, `server/saved-secrets.ts`, `server/login-store.ts`, `server/onepassword.ts`, `server/phone-secret.ts`).

**Core design pattern (confirmed):** almost every integration is mounted to an agent turn as an **MCP server** (either dusk bot's own proxy server or a vendor/custom server), and every call crosses a **server-side verdict** that checks per-bot tool grants, read/write scopes, approval level, outbound send policy, and writes a redacted decision-log row (`server/connector-verdict.ts:1-44`, `server/email/host.ts:1-20`, `server/phones/host.ts:1-16`, `server/connector-proxy.ts:1-28`, `server/decision-log.ts:1-43`).

**Bottom line for Aleph [I]:** adopt a single **Connector Gateway** contract in Rust: catalog → account → sealed credential → adapter (MCP / native / token / Composio / channel) → per-bot grant + scope → call-time verdict → redacted audit. Keep integrations out of the agent loop and out of the frontend. Do not copy Duskbot code.

---

## 2. Master Connector Matrix (Confirmed)

| # | Integration type | Auth method(s) | Secret location | Bot tools/actions | Triggers/events | Key limits/budgets | Evidence |
|---|---|---|---|---|---|---|---|
| 1 | **Composio connected apps** | Composio OAuth via Tool Router Session; project API key `x-api-key`; managed broker token; Composio Connect OAuth 2.1 MCP | Composio owns provider tokens; project key in config/Electron safeStorage; broker token 0600 file on Cloud | `COMPOSIO_SEARCH_TOOLS`, `_GET_TOOL_SCHEMAS`, `_MULTI_EXECUTE_TOOL`, `_MANAGE_CONNECTIONS`, `_WAIT_FOR_CONNECTIONS`; plain Gmail/Calendar tools | Composio triggers via broker queue; otherwise schedules/webhooks | Broker: 10k calls/install/day, 50k/user/day, 500 global; app events 2k/day desktop, 10k/day paid Cloud; 5 accounts/toolkit | `docs/composio.md:1-267`, `server/composio.ts:242-343`, `server/connector-app-tools.ts:43-169`, `apps/cloudflare/composio-broker/README.md:26-76` |
| 2 | **Vendor hosted MCP directory** | OAuth with DCR or client-ID metadata document; 6 no-auth servers | MCP OAuth store sealed with its own 0600 key file | Whatever tools vendor exposes; big servers get 3 meta-tools | None native (vendor server may have its own) | 30 s startup; 32 MB max response; result budget/trim | `server/connectors/remote-mcp.ts:13-100`, `server/mcp-oauth.ts:1-12`, `server/mcp-http.ts:36-40` |
| 3 | **Token apps** | Pasted PAT/API token/key; live "who am I" check before save | `app-tokens.json.enc` + `app-tokens-key` (both 0600); write-only to UI/model | Vendor MCP (GitHub, Linear, Cloudflare) or dusk bot `api_request` MCP tool (path+method+query+body, fixed origin) | None (schedules/webhooks) | Max 40 accounts; `api_request` 30 s, 100k chars result; path must stay on app origin | `shared/app-tokens.ts:18-57`, `server/app-tokens/store.ts:12-32`, `server/app-tokens/mcp.ts:6-49`, `server/app-tokens/vendors.ts:27-187` |
| 4 | **Native OAuth connectors** | Device code (GitHub, Google Drive); code+PKCE (Notion, Linear, Airtable, Todoist, ClickUp, Dropbox); fragment (Trello) | Same token store; refresh every 5 min when <10 min left; `needsReconnect` on refusal | Vendor MCP or `api_request` via `use` row | None | Fixed callback `link.dusk.bot/oauth/app-tokens`; state names desktop port | `shared/native-connectors.json:1-206`, `shared/native-connectors.ts:5-44`, `server/app-tokens/device.ts:1-38`, `server/app-tokens/service.ts:23-25,128-163` |
| 5 | **Custom MCP servers** | None, bearer/header token, OAuth DCR + PKCE, pre-registered client id/secret, metadata document, Claude/Codex import | `config.json` 0600 for headers/env/oauth secret; `mcp-oauth.json` sealed separately; tokens never in API/UI | Any MCP tool; big server (>40 tools or ~100k desc chars) collapses to search/describe/call | Tool results only | Max 20 servers, 64 env, 32 headers, result budget default 8,000 chars, max 2M; 32 MB probe; 30 s URL start/8 s command test | `docs/custom-mcp-servers.md:1-530`, `server/mcp-registry.ts:82-92,146-188`, `server/mcp-trim.ts:1-3`, `server/tool-count-limit.ts:1-6` |
| 6 | **Duskbot MCP server (outbound)** | Paired session bearer `dusk_sess_...`; loopback read-only allowed without pairing | Token from pairing flow, held by external MCP client | 20 tools: health/list/get/send/create/update/switch/wait/search/model | `wait_for_conversation` long-poll | Transcript 200 msgs, search 100 hits, timeout 1–120 s | `docs/mcp-server.md:1-155`, `scripts/mcp-server.ts:159-461` |
| 7 | **Slack (workspace + per-bot apps)** | Workspace configuration token + rotation; per-bot Slack app OAuth v2 + `xapp-` app token + Socket Mode | `slack-secrets.json.enc` sealed via saved-secrets key | `slack_channels`, `slack_post`, `slack_reply`, `slack_react`, `slack_upload`, `slack_read`, `slack_dm` | Socket Mode: `app_mention`, DM/group/channel messages, reactions, member joins, app home | Slack API 1.1 s min gap, up to 3 retries, Retry-After; 40k text; 100 read limit | `server/slack/manifest.ts:3-11`, `server/slack/tools.ts:11-41`, `server/slack/secrets.ts:8-35`, `server/slack/api.ts:85-114` |
| 8 | **Email connector (IMAP/SMTP)** | Address + password; auto-discover servers via autoconfig/MX/SRV/Thunderbird list | `email.json.enc` + `email-key` 0600; password never leaves server | `EMAIL_LIST_MAILBOXES`, `_LIST_MESSAGES`, `_SEARCH_MESSAGES`, `_READ_MESSAGE`, `_SEND_MESSAGE` | None (mail edge is separate) | 10 accounts; TLS 1.2+ only; 10 s connect/45 s command; 40 MB message; 40k chars; 50 list max; send shows approval card | `server/email/store.ts:1-30`, `server/email/client.ts:1-32`, `server/email/tools.ts:20-33`, `server/email/discover.ts:1-26`, `server/routes/email.ts:1-33` |
| 9 | **Messengers** | Telegram bot token, Discord bot token, Twilio SID/auth token, chat-email handle | `messenger-secrets.json.enc` | `chat_app_bots` (status/connect/allow/remove_access/disconnect/send) + inbound conversation | Telegram long-poll or webhook; Discord gateway; Twilio SMS webhook; mail edge | SMS 640 chars, 30 sends/hr; email 8,000 chars, 20/hr; pair code; allowlist; never answers cards | `shared/messengers.ts:1-34`, `server/messengers/secrets.ts:1-34`, `server/messengers/sms.ts:1-30`, `server/messengers/email.ts:1-26`, `server/drivers/agents-messenger-tool.ts:13-26` |
| 10 | **Paired phones (`device` MCP)** | Phone paired via cloud/companion session; per-phone capability grants; per-bot phoneApps | Pair key in registry; phone secret envelopes HPKE to phone | 23 `PHONE_*` tools: calendar, reminders, contacts, location, home, messages | Job long-poll on phone | Send waits for tap on phone; per-tool schema caps (20 list items, text limits); owner-only | `shared/phone-apps.ts:1-52`, `server/phones/registry.ts:1-29`, `server/phones/rpc.ts:1-26`, `server/phones/host.ts:1-30`, `server/phone-secret.ts:7-29` |
| 11 | **Inbound webhooks** | Per-webhook 256-bit secret in URL/bearer; optional sender signature (GitHub/Stripe/Slack/Standard/Shopify/HMAC) | Secret hash + AES-sealed secret in webhooks store; signing secret sealed | Creates routine run or posts to room/thread | Separate webhook listener `/hooks/wh_<id>[/<secret>]` | 256 KiB body; 10 deliveries/min per webhook; 2,000 deliveries; 3 pending runs default (max 50); 5 min signature tolerance; idempotent delivery ID | `server/webhooks.ts:78-110,135-165`, `server/webhook-ingress.ts:1-17,120-154`, `server/webhook-signing.ts:1-31` |
| 12 | **App-event triggers** | Installation token to broker; Composio signed webhook to broker | Broker token in server; triggers in `app-triggers.json` | Routine run with event fenced as untrusted data | Composio signed POST → D1 queue → 25 s long-poll `/v1/events` | 3 waiting runs/automation, 20 events each; 7-day queue; 15 min reconcile; 15 min poll min | `docs/composio.md:88-119`, `server/app-triggers.ts:1-39`, `apps/cloudflare/composio-broker/README.md:49-76` |
| 13 | **Bot inbound mail** | Cloudflare Email Routing → inbound-mail Worker → `/hooks/mail/<id>` with registered bearer | Mailbox secret in bot-mail store; edge keeps hash of owner key | Starts automation run or chat conversation | `*@in.dusk.bot`, `+alias` routes, `+chat` conversation | 300 KiB body; 20 routes; 50 senders/route; DMARC/DKIM/SPF verdict required; drop unread otherwise | `server/bot-mail.ts:1-30`, `apps/cloudflare/inbound-mail/src/index.js:1-40`, `docs/verification/email-chat.md:1-45` |
| 14 | **X / Twitter research** | Person's own treg key (preferred) or Cloud plan relay; optional own x.com browser session with explicit card consent | treg key in config/credential store; browser profile stays local; x-account.json | `x_search` (search/user_posts/post/profile), `research_*`, `web_search_many` | `x_watch`/watches via routines | Session: burst 3, 15–30 s gaps, 150/day, 15 min watch gap, 24 h cooldown; 50 posts/call; 22k result chars | `server/x-providers/router.ts:11-28`, `server/x-providers/session.ts:1-25`, `server/x-research.ts:1-28`, `server/routes/x-connector.ts:1-21` |
| 15 | **Browser** | Built-in Chromium per bot profile; saved logins via `fill_login`; no direct secret to model | Browser profile/site data; logins in `logins.json.enc` | `agent_browser_*` ~21 tools + `agent_browser_batch`, `restart_browser` | None | Batch 200 steps/60 s; snapshot ~20 KB; egress class policy blocks metadata/local/rebinding etc. | `server/browser/tools.ts:1-27,149-169`, `server/browser/egress/policy.ts:1-35` |
| 16 | **Computer use** | OS permissions or bundled `cua-driver`; cloud/VPS/local VM; consent; human takeover | Provider credentials brokered to boxed bots | `computer` MCP tools (screenshot/click/type/etc.), `mac_*` for cloud→Mac | None | Boxed bots get per-process provider tokens; refused while person holds control | `docs/computer-use-integration.md:1-35`, `server/routes/computers.ts:1-32`, `docs/bot-box.md:68-76` |
| 17 | **Vault / logins / 1Password** | User-entered passwords/keys/TOTP; 1Password service-account token; phone seal | `logins.json.enc`+`logins-key`; `saved-secrets.json.enc`+key outside data dir; secret refs in RAM; secret files in private folder; 1Password token in login store | `request_credential`, `request_sign_in`, `fill_login`, `request_screen_access`; connector APIs redeem refs | None | Secret ref TTL 1 h, file TTL 24 h, max 4 KiB; 200 saved secrets; 200 logins; ref bound to bot+thread | `server/secret-vault.ts:1-42`, `server/saved-secrets.ts:1-45`, `server/login-store.ts:1-45`, `server/onepassword.ts:1-42`, `server/phone-secret.ts:7-29` |
| 18 | **Connector sync / cloud handoff** | Desktop private IPC port; owner session on Cloud/server | Secrets move sealed for destination Cloud; refresh token holder/lent model | None | 2-minute sync timer in desktop main | Tombstones 90 days; one refresh-token holder; Cloud borrows when sleeping | `server/connector-sync.ts:1-30,334-354`, `electron/connector-sync.mjs:1-40`, `server/cloud-connections.ts:1-42` |

---

## 3. Per-Connector Deep Dive

### 3.1 Composio Connected Apps

**What it does [C]**
- Aggregates hundreds of SaaS toolkits behind one MCP Tool Router Session. The person's own Composio project key is the default credential; the vendor-managed broker (`composio.dusk.bot`) is **closed to new installations** and is not any build's default (`docs/composio.md:1-13`, `apps/cloudflare/composio-broker/README.md:26-28`, `electron/managed-composio.mjs:3-17`).
- One Composio project key + one reusable Session; multi-account mode with explicit selection, max 5 accounts/toolkit (`server/composio-session.ts:1-39`, `docs/composio.md:66-81,143-151`).
- If no project key and no managed broker, `authorizeService` returns `NO_APPS_SERVICE`; the desktop can instead use **Composio Connect** (`https://connect.composio.dev/mcp`) via ordinary MCP OAuth 2.1 DCR/PKCE (`server/composio.ts:842-867`, `server/composio-connect.ts:1-55`).

**Auth [C]**
- Project key sent as `x-api-key` to `https://backend.composio.dev/api/v3.1` (`server/composio-project.ts:18-28`).
- Session creation via `/tool_router/session`; link creation via `/tool_router/session/<id>/link`; managed broker via `/v1/connectors/<slug>/authorize` and `/v1/mcp` (`server/composio.ts:286-343,848-906`).
- Broker token is a 64-hex installation token stored 0600 on Cloud volume, excluded from backups (`server/cloud-connected-apps.ts:1-28`).
- Composio owns provider OAuth tokens; dusk bot stores none of them (`docs/composio.md:141`).

**Credential/secret handling [C]**
- Project key and broker token never enter renderer/engine; bridge receives only turn loopback token (`server/composio.ts:266-283`).
- Tool lists are filtered to grants and oversized grants fall back to per-call enforcement (`server/composio.ts:242-264`).
- Auth URLs go only to local UI and are never stored in transcript (`server/index.ts:16415`).

**Tools/actions exposed to bots [C]**
- Meta tools: `COMPOSIO_SEARCH_TOOLS`, `COMPOSIO_GET_TOOL_SCHEMAS`, `COMPOSIO_MULTI_EXECUTE_TOOL`, `COMPOSIO_MANAGE_CONNECTIONS`, `COMPOSIO_WAIT_FOR_CONNECTIONS` (`server/connector-advertisement.ts:15-24`).
- Plain cross-engine tools (each runs one Composio slug through `COMPOSIO_MULTI_EXECUTE_TOOL`): `gmail.search_emails`, `gmail.read_email`, `gmail.read_email_thread`, `gmail.create_draft`, `gmail.list_drafts`, `gmail.read_draft`, `gmail.update_draft`, `gmail.send_email`, `googlecalendar.list_events`, `googlecalendar.list_calendars` (`server/connector-app-tools.ts:43-169`).
- `COMPOSIO_PROXY_EXECUTE`, `COMPOSIO_REMOTE_WORKBENCH`, `COMPOSIO_REMOTE_BASH_TOOL` are treated as opaque outbound-capable calls (`shared/outbound.ts:142-169`).

**Triggers/events [C]**
- App events use Composio triggers through the managed service: create trigger → Composio signed POST to broker → D1 queue → server long-polls 25 s → routine run with event fenced as untrusted data (`docs/composio.md:88-109`).
- Without managed service, bots watch apps with a schedule (e.g. Gmail search since last run) or a webhook (`docs/composio.md:88-92,117-119`).
- Daily event caps: 2,000 desktop / 10,000 paid Cloud; skipped counts shown (`docs/composio.md:110-115`, `shared/app-triggers.ts:24-32`).

**Scopes/permissions [C]**
- Scoped project key needs Sessions RW, Toolkits read, Connected accounts RW for Disconnect (`docs/composio.md:121-129`).
- Per-bot: `connectorTools` exact-tool allowlist (or `*`), `connectorScopes` app read/write map, and `composio` on/off switch (`shared/wire.ts:264-273,381-386`, `shared/connector-scopes.ts:1-55`, `src/lib/bot-app-access.ts:1-45`).
- Grant enforcement happens at call time including batches inside `MULTI_EXECUTE_TOOL`; unrecognized argument shapes are denied (`server/connector-verdict.ts:1-44`, `docs/composio.md:247-267`).
- "Nothing changes until you assign": bots without a grant record keep all-tools legacy default; imported bots get no grants (`docs/composio.md:255-261`).
- Connected-app sends follow Sending on your behalf policy even at Full access; opaque app code always requires approval (`docs/composio.md:267`, `shared/outbound.ts:1-14,123-130`).

**Rate limits/result budgets [C]**
- Managed broker counts `tools/call` per UTC day: 10,000/install, 50,000/user, global env cap; 60 registrations/day/IP; 30/min/IP; 429 `daily_tool_budget` (`apps/cloudflare/composio-broker/README.md:33-45`, `apps/cloudflare/composio-broker/src/budgets.ts:3-12`).
- Relay timeout 10 min; response cap 20 MB (`server/composio.ts:323-332`).
- Connector allowlist env capped at 32 KiB; service-slug env 32 KiB (`server/connector-advertisement.ts:6-13`).

**UI surfaces [C]**
- Connect apps window (`src/components/connect-apps/ConnectAppsWindow.tsx:1-22`), catalog categories (`src/components/connect-apps/catalog.ts:1-20`), app pages, token cards, Gmail card, OnePassword body, phone bar, hosted MCP icons.
- Bot Settings → Connected apps (`ConnectorGrantRows.tsx:1-22`, `useBotApps.ts:1-40`).
- Automation editor for app events (`src/components/automations/AppEventEditor.tsx:1-2`).
- Chat connector cards (`shared/connector-card.ts`, routes at `server/index.ts:16416-16475`).

**Gaps [C/I]**
- Managed broker closed and cannot use the person's own Composio auth configs (`docs/composio.md:172-187`); self-hosted key has no app-event watching (`docs/composio.md:118-119`).
- Managed mode cannot connect Twitter/X without own developer app (`shared/connector-availability.ts:3-17`).
- Polled apps minimum 15 min (`docs/composio.md:117`).
- OAuth links expire after 10 min and live only in UI memory (`docs/composio.md:189-196`).
- Grant default is legacy all-tools until first assignment; requires careful migration semantics (`docs/composio.md:255`).

---

### 3.2 Vendor-Hosted Remote MCP Directory

**What it does [C]** — A static catalog of vendors' own hosted MCP servers (65 OAuth rows, 6 open rows = 71 apps) merged with Composio's marketplace into `GET /api/connectors/directory`; earlier provider (Composio) wins duplicate apps (`server/connectors/remote-mcp.ts:13-100`, `server/connectors/provider.ts:4-36`, `server/routes/connector-directory.ts:1-12`, `shared/connector-directory.ts:1-39`).

**Auth [C]** — OAuth rows sign in with the person's own account via DCR or client-ID metadata document `https://dusk.bot/v1/oauth/mcp-client.json` (fixed loopback redirect port 47615). Open rows need no auth (`server/connectors/remote-mcp.ts:6-12,80-94`, `shared/mcp-client-metadata.ts:5-26`). Excluded vendors with reasons are documented (`server/connectors/remote-mcp.ts:10-12`).

**Credential handling [C]** — MCP OAuth tokens live in `mcp-oauth.json` sealed with its own 0600 `.key` file; never in `config.json` or API responses; tied to server URL (`server/mcp-oauth-store.ts:1-40`, `docs/custom-mcp-servers.md:112-118`).

**Tools/triggers/scopes [C]** — Tool set is the vendor server's own; per-bot selection/grants are the standard MCP server selection and connector grant layers. No native trigger feed.

**Limits [C]** — 30 s startup; 32 MB response cap; protocol version `2025-06-18` (`server/mcp-http.ts:36-40`). Catalog provider timeout 20 s and per-provider failure isolation (`server/connectors/provider.ts:11-36`).

**Gaps [I]** — Directory rows are static, checked by a probe script, not dynamically health-checked at catalog time; vendor MCP tool semantics/read-only hints vary.

---

### 3.3 Token Apps and Native OAuth Connectors

**What it does [C]**
- **Paste a token** for 12 apps: GitHub, Notion, Linear, Airtable, Todoist, Trello, ClickUp, HubSpot, Jira, Shopify, Stripe, Cloudflare (`shared/app-tokens.ts:32-49`).
- **Native sign-in** rows in `shared/native-connectors.json`: GitHub, Google Drive (device), Notion, Linear, Airtable, Todoist, ClickUp, Dropbox (code+PKCE), Trello (fragment) (`shared/native-connectors.json:1-206`, `docs/composio.md:25-45`).
- Each token is checked live against the vendor "who am I" endpoint, then sealed and added as an **MCP server** bots already know: vendor MCP with bearer where available (GitHub, Linear, Cloudflare), else dusk bot's own loopback MCP endpoint serving `api_request` (`server/app-tokens/service.ts:67-75`, `server/app-tokens/vendors.ts:70-187`, `docs/composio.md:15-24`).

**Auth flows [C]**
- Device code (RFC 8628), code+PKCE (RFC 8252), fragment token page (Trello) (`shared/native-connectors.ts:9-12`, `server/app-tokens/device.ts:1-5`).
- Fixed public callback `https://link.dusk.bot/oauth/app-tokens`; state starts with desktop port (`8799.`, `18799.`, `28799.`), link service redirects straight to loopback and stores nothing (`apps/link-service/src/app-token-callback.mjs:7-36`).
- Client IDs/secrets come from env or build-baked `DUSK_BUILD_DEVICE_CLIENTS` (`server/app-tokens/device.ts:17-38`).
- Refresh timer: every 5 min when expiring within 10 min; refresh once on mid-call refusal; failure marks `needsReconnect`; reconnect with `replaces` keeps same MCP server name (`server/app-tokens/service.ts:23-25,118-163`, `docs/composio.md:51-56`).

**Credential handling [C]**
- `app-tokens.json.enc` encrypted; key `app-tokens-key` 0600; max 40 accounts; fields max 4 KiB (`server/app-tokens/store.ts:12-32,44-63`).
- No route/card/bot/log returns a token; response scrubs token values (`server/app-tokens/service.ts:65,241-275`).
- `api_request` MCP endpoint is loopback-only and requires entry's random 256-bit bearer; bot names path, never host; URL must stay on app origin (`server/app-tokens/mcp.ts:33-49`, `server/app-tokens/service.ts:277-303`).

**Tools/actions [C]**
- Vendor-MCP apps get vendor tools.
- API apps get single tool `api_request(method, path, query, body, form)` with GET/POST/PUT/PATCH/DELETE; 30 s timeout; 100,000 char result cap; nested form encoding for Stripe (`server/app-tokens/mcp.ts:6-9,14-56,73-...`).

**Limits/gaps [C/I]**
- `api_request` is broad within one origin; no per-endpoint allowlist (`server/app-tokens/mcp.ts:14-49`) — Aleph should add per-connector operation policies [I].
- Jira/Shopify site/store subdomain validated to prevent token exfiltration (`server/app-tokens/vendors.ts:35-42`).
- Native clients are build-time/baked; adding a connector requires release env (`server/app-tokens/device.ts:17-38`).
- Slack/Calendly excluded because no loopback redirect; Spotify capped; GitLab/Miro use own MCP (`docs/composio.md:47-49`).

---

### 3.4 Custom MCP Servers

**What it does [C]**
- Plugins → MCP servers → Add server accepts URL, `claude mcp add`/`add-json`, `npx`/`uvx`/`docker run`, or `mcpServers` JSON blocks; parses into stdio or HTTP/SSE server, fills missing env/header placeholders, tests handshake and tools before enabling (`docs/custom-mcp-servers.md:1-46,203-228`).
- One box import from Claude Code/Desktop/Cursor/Gemini/Codex configs on first-run (`docs/custom-mcp-servers.md:213-228`).
- Supports MCP Apps UI extension (tool UI resources observed by gate/remote proxy) (`server/mcp-app-catalog.ts:1-30`, `server/mcp-app-connections.ts:1-16`, `server/mcp-app-observer.ts:10-23`, `server/chat-apps-mcp.ts:1-30`).
- Per-bot selection `mcpServers` allowlist; bot-owned command servers scoped by `bot` field; health checks in `mcp-health.json` (`docs/custom-mcp-servers.md:257-293`, `server/mcp-bot-rules.ts:8-30`, `server/mcp-health.ts:12-17`).
- Organization policy can allowlist server name/address and disable custom servers (`docs/custom-mcp-servers.md:406-430`).

**Auth [C]**
- None, header/bearer, OAuth DCR + PKCE S256, pre-registered client id/secret + scopes, metadata document, or paste-back redirect URL for remote browsers (`docs/custom-mcp-servers.md:88-177`, `server/mcp-oauth.ts:1-12,41-99`, `server/mcp-oauth-discovery.ts:1-28`).
- Callback: loopback `127.0.0.1:<fixed port>/mcp-oauth/callback`, or public `/mcp-oauth/callback` over HTTPS, or manual paste of redirect URL; 5-minute completion window; single use (`docs/custom-mcp-servers.md:120-153`, `server/mcp-oauth.ts:53,98-113`).
- Tokens refresh before expiry; revoked refresh returns server to Needs sign-in (`docs/custom-mcp-servers.md:117-118`, `server/mcp-oauth.ts:47`).

**Credential handling [C]**
- Header/env values write-only in UI; API returns names only; blank keeps saved value (`docs/custom-mcp-servers.md:44-46,483-485`).
- Secrets stay off argv; env in child environment; Claude uses 0600 config file; ACP payload redacted; but values persist plaintext in 0600 `config.json` (`docs/custom-mcp-servers.md:486-496`).
- MCP OAuth tokens separate in `~/.duskbot/mcp-oauth.json`, excluded from backups (`docs/custom-mcp-servers.md:112-116`, `server/mcp-oauth-store.ts:1-3`).
- Pre-registered `clientSecret` stays in config.json, never copied into mcp-oauth.json (`server/mcp-oauth-store.ts:24`).

**Tools/actions [C]**
- Any MCP tool; tool list filtered per bot grant; call-time authorization; big servers (>40 tools or ~100k desc chars) expose `mcp_search_tools`, `mcp_describe_tool`, `mcp_call_tool` for API/Pi/ChatGPT-plan engines; 128-tool turn cap with fair shares (`docs/custom-mcp-servers.md:295-333`, `server/tool-count-limit.ts:1-36`, `server/mcp-directory.ts`).
- Reserved names refused (`computer`, `agents`, `composio`, `browser`, `phone`, `dweb`, `dusk`, …) (`docs/custom-mcp-servers.md:471-474`, `shared/mcp-name.ts`).
- `DUSK_*` env names refused; `ELECTRON_RUN_AS_NODE=1` only (`docs/custom-mcp-servers.md:475-480`).

**Rate limits/result budgets [C]**
- Max 20 servers, 64 args/env, 32 headers, result budget default 8,000 chars, max 2,000,000 (`server/mcp-registry.ts:82-92,146-188`, `server/mcp-trim.ts:1-3`).
- Command test stopped after handshake or 8 s; URL 30 s; test reads max 32 MB; result gate holds 64 MB per server, oldest first; oversized JSON shaped + `query_result` JMESPath tool (`docs/custom-mcp-servers.md:506-530`, `server/mcp-result-budget.ts:6-28`).
- URL server results arrive untrimmed (`docs/custom-mcp-servers.md:529`).

**UI surfaces [C]**
- `McpServersPanel.tsx` (Add/Edit/Test/Sign in/Sign out/Remove/switch), `McpServerEditor.tsx`, `McpSecretRows.tsx`, `McpResultBudgetField.tsx`, `McpAppsSwitch.tsx`, `HostedMcpIcon.tsx`, `ClaudeCodeSwitches.tsx`.
- Routes: `GET/POST /api/mcp/servers`, `POST /api/mcp/servers/import` (`server/routes/mcp-servers.ts:56,151,165`); internal bot-facing route `/api/internal/mcp-servers` with actions list/add/update/enable/disable/restart/test/sign_in/sign_out/remove (`server/routes/internal-mcp.ts:18-27`).

**Gaps [C/I]**
- Plaintext secret persistence in `config.json` is acknowledged (`docs/custom-mcp-servers.md:492-493`).
- Personal Codex `~/.codex/config.toml` servers are not filtered by org policy (`docs/custom-mcp-servers.md:423-430`).
- URL server results not trimmed; result gate covers commands primarily (`docs/custom-mcp-servers.md:518-529`).

---

### 3.5 Duskbot as an MCP Server

**What it does [C]** — Local stdio MCP server (`duskbot mcp`) lets another MCP client inspect and coordinate the Duskbot team: health, list bots/channels/models, bounded transcripts/search, create/update bot profiles/channels/tasks, send messages, wait for conversation, interrupt, switch model (`docs/mcp-server.md:1-35,120-147`, `scripts/mcp-server.ts:159-461`).

**Auth [C]** — Packaged builds require paired session for mutating tools; read-only works on loopback without one; pairing code exchanged at `POST /api/auth/pair` returns `dusk_sess_...`; explicit `DUSK_URL`/`DUSK_PORT` required when `DUSK_TOKEN` set; cleartext remote HTTP rejected unless `ALLOW_INSECURE_HTTP=true` (`docs/mcp-server.md:48-78,106-118`).

**Limits [C]** — 200-message pages, 100-hit search, screenshot pixels and grant keys stripped, 1–120 s timeout, `send_id` idempotency 16–80 chars, model changes refused while bot working (`docs/mcp-server.md:143-152`).

**Explicit non-goals [C]** — v1 cannot approve requests, remember grants, delete data, import teams, change credentials, or control computer/VM lifecycle (`docs/mcp-server.md:14-15`).

**Gap for Aleph [I]** — Treat "Aleph as MCP server" as a separate outbound control plane with its own token/scopes, not part of the connector registry.

---

### 3.6 Slack (Two Distinct Layers)

**Layer A — Workspace configuration token [C]**
- Person pastes Slack configuration token pair (`xoxe-` access + refresh) from app configuration tokens; server rotates immediately via `tooling.tokens.rotate` and keeps only new pair (`docs/verification/slack-bots.md:28-31`, `server/slack/config-token.ts:1-30`).
- Stored in `slack-secrets.json.enc` (`SlackWorkspaceRecord`: teamId, teamName, userId, configToken, refreshToken, expiresAt, state `connected|needs_reconnect`, rotatedAt) (`server/slack/secrets.ts:8-13`).
- Background rotation timer; failures mark `needs_reconnect` (`server/slack/host.ts:1-3`, `server/slack/config-token.ts:14-35`).

**Layer B — Per-bot Slack app [C]**
- Each bot becomes its own Slack app with name/avatar/@handle/DMs; manifest generated from bot (`server/slack/manifest.ts:3-35`).
- Bot scopes: `app_mentions:read`, `chat:write`, `channels:history/read`, `groups:history/read`, `im:history/read/write`, `mpim:history/read`, `reactions:read/write`, `files:read/write`, `users:read`, `users:read.email` (`server/slack/manifest.ts:3-7`).
- Events: `app_mention`, `message.im`, `message.channels`, `message.groups`, `message.mpim`, `reaction_added`, `member_joined_channel`, `app_home_opened`; Socket Mode enabled, token rotation off, interactivity off (`server/slack/manifest.ts:8-11,19-35`).
- OAuth v2 flow via `https://link.dusk.bot/slack/callback` deep link `duskbot://slack/oauth?code&state`; state 64 hex single-use (`shared/slack.ts:1-52`, `server/slack/provision.ts:22-35`, `server/routes/slack.ts:26-34`).
- Person must generate and paste the `xapp-` app-level token for Socket Mode (`server/routes/slack.ts:30-34`, `docs/verification/slack-bots.md:36`).
- Secrets: client id/secret, signing secret, bot token, app token all in `slack-secrets.json.enc` (`server/slack/secrets.ts:14-22`).

**Tools [C]** — `slack_channels`, `slack_post`, `slack_reply`, `slack_react`, `slack_upload`, `slack_read`, `slack_dm` under internal route `/api/internal/slack/slack_*` with strict zod schemas; text max 40,000; read limit 1–100; upload path/comment (`server/slack/tools.ts:11-41`).

**Bridge [C]** — Inbound Socket Mode events ack within 3 s, `:eyes:` reaction while running, reply converted to mrkdwn in thread, dedupe redelivery, attachments downloaded with bot token from `files.slack.com` only, thread mapping (`server/slack/bridge.ts:1-29`, `docs/verification/slack-bots.md:41-58`).

**Limits [C]** — Slack API client enforces 1,100 ms minimum gap, max 3 retries, honors `Retry-After` on 429/`ratelimited`; only `files.slack.com` or test origin downloads (`server/slack/api.ts:46-61,85-114`).

**Gaps [C/I]** — Slack cannot use loopback redirect, so depends on hosted link-service callback + deep link (`docs/composio.md:47-49`); bot app token is manual; workspace vs per-bot token split is confusing and worth unifying in Aleph [I].

---

### 3.7 Email Connector (IMAP/SMTP)

**What it does [C]** — Connects the person's real mailboxes directly (including Gmail with app password) by discovering IMAP/SMTP servers and proving a live read; bots use `EMAIL_*` tools; passwords never enter the bot box (`server/email/service.ts:1-35`, `server/email/client.ts:1-8`, `docs/composio.md:9-11`).

**Auth [C]** — Address + password; optional explicit IMAP/SMTP host/port/username; server discovery from domain autoconfig, well-known hosts, Thunderbird list, MX, RFC 6186 SRV, common names (`server/email/discover.ts:1-26`, `server/routes/email.ts:8-16`).

**Credential handling [C]** — `email.json.enc` + `email-key` 0600; max 10 accounts; password never returned to route/card/bot/log; box hides data folder; TLS 1.2+ with valid certificate only; one connection per call closed after (`server/email/store.ts:1-30`, `server/email/client.ts:1-32`).

**Tools [C]** — `EMAIL_LIST_MAILBOXES`, `EMAIL_LIST_MESSAGES`, `EMAIL_SEARCH_MESSAGES`, `EMAIL_READ_MESSAGE` (read annotations), `EMAIL_SEND_MESSAGE` (send shows approval card; supports cc/bcc/subject/text/mailbox/reply_to_uid/attachments up to 5 paths) (`server/email/tools.ts:20-33`, `server/email/instructions.ts:4-21`).

**Limits [C]** — Connect 10 s, command 45 s, max message 40 MB, max text 40,000 chars, list max 50, attachments up to 5 (`server/email/client.ts:26-32`, `server/email/tools.ts:11-32`).

**Scopes/permissions [C]** — Connector slug `email`; tool names use `EMAIL_` prefix so grant/scope rules apply unchanged; internal MCP path `/api/internal/email/mcp` with per-bot verdict + decision rows (`shared/email.ts:1-13`, `server/email/host.ts:1-30`).

**Gaps [C/I]** — Gmail/Outlook OAuth mail is expected through connected apps, not this connector (`server/email/instructions.ts:15-21`); attachment sending takes local file paths and must be constrained in Aleph [I].

---

### 3.8 Messengers (Telegram, Discord, SMS, Chat Email)

**What it does [C]** — Each bot can have its own chat-app accounts so people message it there and it answers as itself: Telegram bot, Discord bot, Twilio SMS number, or chat email address `<handle>+chat@in.dusk.bot` (`shared/messengers.ts:1-10`, `server/messengers/host.ts:1-6`, `server/messengers/email.ts:1-6`).

**Auth/connect [C]**
- Telegram: BotFather token regex `^\d{5,16}:[A-Za-z0-9_-]{30,64}$`; long polling or webhook `/hooks/telegram/<botId>` with `secret_token`; updates `message`, `my_chat_member`, `callback_query`, `message_reaction` (`server/messengers/telegram.ts:1-31`).
- Discord: bot token 3-part regex; gateway intents `GUILDS | GUILD_MESSAGES | GUILD_MESSAGE_REACTIONS | DIRECT_MESSAGES | DIRECT_MESSAGE_REACTIONS`; invite permissions Add Reactions/View Channel/Send Messages/Attach Files/Read History; no privileged Message Content intent (`server/messengers/discord.ts:1-33`).
- SMS: Twilio Account SID `AC...`, Auth Token 32 hex, E.164 number; inbound `/hooks/sms/<botId>` verified with `X-Twilio-Signature` against public HTTPS hook URL (`server/messengers/sms.ts:1-34`).
- Email chat: edge verdict (aligned DKIM/SPF or DMARC pass), no machine mail, sender must be owner/let-in; replies only to owner with `In-Reply-To`/`References` (`server/messengers/email.ts:1-18`, `docs/verification/email-chat.md:1-45`).

**Credential handling [C]** — `messenger-secrets.json.enc`; link record has botId, platform, token (or random id for Email), account, pairCode, owner, allowed list (max 200), webhook secret, Twilio SID/number, mailbox (`server/messengers/secrets.ts:1-34`).

**Tools [C]** — Single agent tool `chat_app_bots` with actions `status|connect|allow|remove_access|disconnect|send`, platforms `telegram|discord|sms|email`; connect reads tokens from person's messages so model never copies them; `send` max 4,000 chars (`server/drivers/agents-messenger-tool.ts:13-26`).

**Limits/security [C]** — SMS reply max 640 chars, 30 sends/hr; email reply max 8,000 chars, 20/hr; pairing code alphabet 32 chars, max 20 misses; inbound hooks 1 MiB; SMS/email never answer approval/question cards; non-owner direct chats run as outside work; messenger conversation never manages messengers (`server/messengers/sms.ts:23-25`, `server/messengers/email.ts:15-16`, `server/messengers/host.ts:1-6,32-34`).

**UI [C]** — Bot settings/messenger cards, `src/components/automations` chat-app actions, `PhoneAppsCard`, `docs/verification/channels.md`.

**Gaps [I]** — WhatsApp is only reachable via paired phone `PHONE_SEND_WHATSAPP` or Composio, not a messenger platform; no Slack as a "messenger link" (Slack is separate).

---

### 3.9 Paired Phone Apps (`device` MCP)

**What it does [C]** — A paired iPhone/Android offers its own apps to bots as tools: calendar, reminders, contacts, location, home, messages (`shared/phone-apps.ts:1-13`, `server/phones/registry.ts:1-29`).

**Tools [C]** — 23 `PHONE_*` tools: list/get/find-free/create/update/delete events, respond invite, reminders CRUD/complete, contacts search/get/create/update, location + nearby places, home list/set accessory/run scene, send message, send WhatsApp (`shared/phone-apps.ts:16-35`).

**Auth/permissions [C]** — Phone authenticated by Cloud session or companion device header (never body); per-phone capabilities with OS grant state; per-bot `phoneApps` read/write grants (absent = off); owner-only turns (`server/routes/phones.ts:1-30`, `server/phones/registry.ts:14-22`, `server/phones/access.ts:1-25`, `server/phones/host.ts:20-30`).

**Credential handling [C]** — Phone secret envelopes HPKE (`@hpke/core`) with keyId/deviceId/target/requestKey/encapsulatedKey/ciphertext; max 4,096 bytes; private key stays server (`server/phone-secret.ts:7-29`).

**Triggers/jobs [C]** — Tool call validates, picks phone, enqueues phone job; phone long-polls `/api/phones/self/jobs`; send opens sheet on phone and proceeds only on person's Send tap (no Duskbot approval card) (`server/phones/rpc.ts:1-26`, `server/routes/phones.ts:18-21`).

**Gaps [C/I]** — Read-only routine turns refuse outbound sends; phone tools are excluded when phone removed; grants assigned on computer only, phones see them read-only (`docs/composio.md:265`).

---

### 3.10 Event Ingress: Webhooks, App Events, Bot Mail

**A. Inbound webhooks [C]**
- Separate webhook-only loopback listener (`DUSK_WEBHOOK_PORT`, default server port + 1), so relay never exposes control surface (`README.md` config table, `server/webhook-ingress.ts:1-17`).
- URL `/hooks/<endpointId>/<secret>` or `Authorization: Bearer <secret>` or `X-Dusk-Secret`; 256 KiB body max; POST only (`server/webhook-ingress.ts:8,73-76,120-154,230-235`).
- Optional sender signature schemes: `github`, `stripe`, `slack`, `standard`, `shopify`, `hmac`; 5-minute tolerance for timestamped schemes; sender-made secrets for Stripe/Slack/Shopify; constant-time compare (`server/webhook-signing.ts:1-31`).
- Stored: endpointId, secretHash, sealedSecret, optional sealed signing secret, delivery mode (run routine vs post to room/thread), event types, rate window 10/min per webhook, max 2,000 deliveries/attempts, 48,000 char event cap, 3 pending runs default max 50 (`server/webhooks.ts:78-110,135-165`, `server/routes/webhooks.ts:1-32`).
- Bot-facing `trigger`/`trigger_info` tools can create/update/pause/resume/run_now/delete; address only returned to owner/Chief, never in outside-driven turns, masked in logs (`server/trigger-tools.ts:1-20`, `server/webhook-address.ts:1-59`, `server/webhook-requests.ts:1-50`).

**B. App-event triggers [C]**
- Store `DATA_DIR/app-triggers.json`; shape includes app/event/account/filter/config/remote state/counters/skipped (`server/app-triggers.ts:1-39`, `shared/app-triggers.ts:34-60`).
- Broker routes: signed `POST /v1/composio/webhook` with Standard Webhooks 300 s tolerance → D1 queue; `GET /v1/events` 25 s long-poll with 90 s single-poller lease; trigger CRUD; test event; cloud grant; share/adopt one-time codes; hourly cron prunes 7-day events and disables stale triggers (`apps/cloudflare/composio-broker/README.md:49-90`).
- Reconciliation active every 15 min, idle hourly; burst shares runs, max 3 waiting runs/automation up to 20 events; cursor advances only after run saved; redelivery recognized by id (`docs/composio.md:101-108`, `server/app-triggers.ts:28-37`).

**C. Bot inbound mail [C]**
- `<handle>@in.dusk.bot` + aliases; Cloudflare Email Routing → `apps/cloudflare/inbound-mail` Worker → `POST /hooks/mail/mb_...`; Worker keeps destination, bearer secret, hash of owner key; never stores message; max raw 200 KiB; door must be public HTTPS `/hooks/mail/...` (`apps/cloudflare/inbound-mail/src/index.js:1-40`).
- Server bot-mail store routes alias → target automation + allowed senders; DMARC/DKIM/SPF verdict trusted from edge; unauthenticated or non-allowlisted mail dropped unread; `+chat` handed to messenger bridge (`server/bot-mail.ts:1-30`, `docs/verification/email-chat.md:1-45`).

**Gaps [C/I]**
- Webhook rate limit is only 10/min per webhook and payload cap 256 KiB; no replay window beyond delivery ID dedupe (delivery ids kept in bounded 2,000 list) [C] (`server/webhooks.ts:99-105`).
- App events require the managed broker; self-hosted Composio key cannot watch apps (`docs/composio.md:118-119`).
- Inbound mail edge is Cloudflare-specific; Aleph needs provider-neutral inbound mail or user-configured SMTP/webhook [I].

---

### 3.11 X / Twitter

**What it does [C]** — `x_search` tool (actions search/user_posts/post/profile) plus `research_search`, `research_endpoint`, `research_call`, `web_search_many` when research switch on (`server/drivers/agents-research-tools.ts:9-17`, `server/x-providers/types.ts:7-27`).

**Auth/credentials [C]**
- Person's own treg key first; else Cloud plan relay credential; if neither, no X tools shown (`server/routes/x-connector.ts:1-21`, `shared/x-connector.ts:1-23`, `docs/verification/x-connector.md:1-36`).
- Optional own x.com browser sign-in: only after explicit question card; server reads only SearchTimeline/UserTweets/TweetDetail/UserByScreenName responses from bot's browser tab; sign-in never leaves browser profile (`server/x-providers/session.ts:1-25`).

**Provider routing [C]** — Chains per action: search `[session, treg, websearch]`; userPosts `[session, xpage, treg]`; post `[syndication, xpage, oembed, session, treg]`; postReplies `[session, xpage, treg]`; profile `[xpage, session, treg]`; per-provider breaker (5 streak or 50% of last 20 in 5 min opens 5 min); 500-entry cache; shared in-flight reads (`server/x-providers/router.ts:11-28`).

**Limits [C]** — Session: burst 3, 15–30 s gaps, 150/day, watch gap 15 min, 24 h cooldown on challenge/rate-limit; max 50 posts/call, default 20; result budget 22,000 chars; 35 s client timeout; 2 MB response cap (`server/x-providers/session.ts:15-25`, `server/x-research.ts:12-28`).

**UI [C]** — `XCard.tsx` in Connect apps: status `own|included|null`, save/test/remove key, plan usage lines, reset date (`src/components/XCard.tsx:1-60`).

**Gaps [C/I]** — Managed installs cannot connect Twitter via Composio; own X developer app needed for Composio (`shared/connector-availability.ts:3-17`); browser-session scraping route is fragile and ToS-sensitive — Aleph should default to official API/provider only [I].

---

### 3.12 Browser & Computer Use (Integration Surface)

**Browser tools [C]** — `agent_browser_status/open/navigate/snapshot/read/screenshot/click/fill/type/press/select/check/hover/drag/scroll/upload/wait/eval/dialog/tabs/close`, `agent_browser_batch` (max 200 steps/60 s), `restart_browser`; adapted from t3code preview semantics (`server/browser/tools.ts:1-27,149-169`). Egress class policy blocks Duskbot services, this-computer unstarted ports, local network, link-local, metadata, reserved, rebinding, Reddit, home-network, non-80/443 from home computer (`server/browser/egress/policy.ts:1-35`). Saved logins filled by server, model never sees password (`server/drivers/agents-catalog.ts:551-553`).

**Computer use [C]** — Out-of-the-box pinned CUA provider on macOS/Windows/Linux desktop; embedded browser WebContentsView per bot; cloud/VPS/local VM computers; human takeover refuses bot actions while person holds control (`docs/computer-use-integration.md:1-35`, `server/routes/computers.ts:1-32`, `server/computer-control.ts:1-5`). Boxed bots receive per-process broker tokens instead of provider keys; URL MCP servers reached through box credential broker (`docs/bot-box.md:68-76`).

**Gaps [I]** — Browser/computer is not a "connector" with accounts/triggers; Aleph should keep it in a separate `haru-computer`/browser surface and share only the approval + audit layer.

---

### 3.13 Vault, Saved Logins, 1Password, Secret Cards

**Saved secrets [C]** — Vault entries sealed AES-256-GCM under key never in data folder: desktop key from Electron safeStorage/OS keychain; headless random 0600 file outside data folder; max 200; scoped to bots; no route returns value; `needsCheck` on failure (`server/saved-secrets.ts:1-45`).

**Secret refs/files [C]** — `request_credential` card values: `ref` lives in server RAM, one-use reference bound to bot+thread, TTL 1 h; `file` written owner-only into bot's private `.dusk-secrets` folder, TTL 24 h, excluded from sync/backups/publish; max 4 KiB; held-secret redaction masks in transcripts/events/logs (`server/secret-vault.ts:1-42`).

**Sealed fields [C]** — Non-loopback clients must send secrets sealed for server process (card-seal public key); plaintext secret from session refused with `seal_required`; values merged server-side (`server/sealed-fields.ts:1-42`).

**Saved logins + 1Password [C]** — `logins.json.enc` + `logins-key`; host/site/hosts/exactHost, username, password, optional TOTP (SHA1/256/512, 6–8 digits, 10–300 s period), source card/settings, bots `"all"` or list; 1Password service-account token stored in sealed login store, official SDK loaded lazily; per-vault bot grants (`server/login-store.ts:1-45`, `server/onepassword.ts:1-42`). `fill_login` fills username/password/TOTP only on matching host; otherwise `request_credential login` (`server/drivers/agents-catalog.ts:551-553`, `server/bot-logins.ts:1-31`).

**Handoff [C]** — Saved login/1Password/connection secrets move to person's own Cloud only over Electron private port, sealed for destination; never HTTP/log/chat (`server/login-handoff.ts:1-30`, `server/connector-sync.ts:1-12`).

---

### 3.14 Cross-Place Connector Sync

**What it does [C]** — Desktop main process periodically (2 min in packaged app) reads each place's connector listing (names + digests, never secrets) and levels MCP servers, settings, sign-outs; exactly one place holds a refresh token (holder preference: Cloud > server > local > sleeping-cloud), others borrow access tokens and top up before expiry (`server/connector-sync.ts:1-30,334-354`, `electron/connector-sync.mjs:1-40`, `docs/verification/connector-sync.md:1-32`).

**Why it matters for Aleph [I]** — This is the hardest multi-device invariant. Aleph should either adopt the holder/lent model explicitly or keep credentials device-local and require re-auth per device; do not naively sync refresh tokens.

---

## 4. Architecture Map (Confirmed)

### 4.1 Connector Registry and Catalog

| Layer | Confirmed shape | Evidence |
|---|---|---|
| Directory provider SPI | `ConnectorProvider { id: "composio"\|"remote-mcp"; available(); catalog(signal) }`; parallel 20 s timeout, failure isolation, dedupe by normalized id/label | `server/connectors/provider.ts:3-36`, `shared/connector-directory.ts:1-39` |
| Composio provider | lists toolkits via project key/broker and maps cards to directory rows | `server/connectors/composio-provider.ts:5-18` |
| Remote MCP catalog | static tuple rows `[id,label,url,domain,category,description]`, auth `"oauth"\|"none"` | `server/connectors/remote-mcp.ts:4-100` |
| Token app specs | `TokenAppSpec { id,label,domain,settingsUrl,fields[{key,label,placeholder,secret}],native? }` | `shared/app-tokens.ts:10-57` |
| Native connector spec | `NativeConnector` flow `device\|code\|fragment`, env names, scopes, tokenAuth/tokenBody, check URL/label, use `{mcp}` or `{api,docs}` | `shared/native-connectors.ts:5-44`, `shared/native-connectors.json:1-206` |
| Custom MCP registry | `config.json.mcpServers[name]`: stdio `{command,args,env,enabled,resultBudget,bot?,runsOn?}` or remote `{type:"http"\|"sse",url,headers,oauth,enabled,resultBudget,...}` | `server/mcp-registry.ts:17-65,146-188` |
| Bot record connector fields | `composio?`, `connectorTools?`, `connectorScopes?{apps:{slug:"read"\|"write"}}`, `phoneApps?`, `mcpServers?: string[]` | `shared/wire.ts:264-273,381-410` |
| Tool listing for picker | `GET /api/connectors/tools` merges Composio tools + native Email/Phone tools | `server/index.ts:16379-16390` |
| Connected inventory | `GET /api/connectors/connected` cursor-paginates Session toolkit state + connected accounts, merges no-auth toolkits; never exposes keys/tokens | `server/index.ts:16362-16378`, `docs/composio.md:219-245` |

### 4.2 Secret/Token Storage Matrix (Confirmed)

| Store | Cipher/key | Location | Scope | Notes |
|---|---|---|---|---|
| Saved secrets (Vault) | AES-256-GCM; key OS keychain (desktop) or 0600 file outside data dir | `saved-secrets.json.enc` | per secret: bots list | max 200; no route returns value (`server/saved-secrets.ts:1-45`) |
| App tokens | `decryptBrowserState/encryptBrowserState` with random 32-byte hex key 0600 | `app-tokens.json.enc` + `app-tokens-key` | one account entry | max 40; optional `mcpKey` 64-hex bearer (`server/app-tokens/store.ts:12-32,44-63`) |
| Email | same helper + own key file | `email.json.enc` + `email-key` | account | max 10 (`server/email/store.ts:1-30`) |
| MCP OAuth | sealed with own `.key` 0600 | `mcp-oauth.json(.key)` | per server URL | tokens never in config/API/backups (`server/mcp-oauth-store.ts:1-40`) |
| Slack | sealed via `SavedSecretsKey` | `slack-secrets.json.enc` | workspace + bot records | workspace + per-bot tokens (`server/slack/secrets.ts:1-35`) |
| Messengers | sealed via `SavedSecretsKey` | `messenger-secrets.json.enc` | up to 400 links | platform token, owner/allowed (`server/messengers/secrets.ts:1-34`) |
| Logins | own key file 0600 | `logins.json.enc` + `logins-key` | host/site + bots | includes TOTP and 1Password token (`server/login-store.ts:1-45`) |
| Custom MCP headers/env/oauth secret | plaintext in 0600 config | `config.json` | server | write-only in UI; secrets off argv (`docs/custom-mcp-servers.md:44-46,483-496`) |
| Webhook secret/signing | secret hash + AES-sealed secret | webhooks store file | trigger | 256-bit address secret (`server/webhooks.ts:135-165,405-432`) |
| Secret refs | in-process memory | RAM only | bot+thread | 1 h TTL, one-use (`server/secret-vault.ts:17-25`) |
| Secret files | owner-only file in private folder | bot workspace secret folder | bot workspace | 24 h TTL, excluded from backups/sync (`server/secret-vault.ts:1-7,17-21`) |
| Phone secret envelope | HPKE `@hpke/core` | transient | phone/job | 4 KiB max (`server/phone-secret.ts:7-29`) |

### 4.3 OAuth / Device Auth / Callback / Refresh Flows

1. **Token-app native flow** (`device` / `code+PKCE` / `fragment`): start → pending map handle (15 min) → poll or callback → live check → sealed store → add/replace MCP server → background refresh every 5 min (`server/app-tokens/service.ts:171-239`, `server/app-tokens/device.ts:1-168`).
2. **Token-app public callback**: fixed link-service path, state embeds desktop port, only allowlisted ports 8799/18799/28799, validates single-valued query, 302 to loopback, no storage (`apps/link-service/src/app-token-callback.mjs:7-36`).
3. **Custom MCP OAuth**: RFC 9728 protected-resource metadata → RFC 8414 auth-server metadata → DCR or client metadata doc or pre-registered client → PKCE S256 → loopback callback or HTTPS public callback or paste-back → token exchange (Basic or post) → refresh 2 min before expiry → revoke on sign-out; state single-use, constant-time compare (`server/mcp-oauth.ts:1-12,41-113,196-263`, `server/mcp-oauth-discovery.ts:1-28`, `docs/custom-mcp-servers.md:88-177`).
4. **Composio OAuth**: authorizeService → Tool Router link (or broker `/v1/connectors/:slug/authorize`) → browser hosted sign-in → status polling / connector card → connected account inventory; account replacement logic per label (`server/composio.ts:848-906`, `server/index.ts:16405-16413`, `shared/connector-account-link.ts`).
5. **Slack**: workspace token paste + immediate rotation; per-bot app provision via manifest API → authorize URL + state → OAuth callback → install bot token → person pastes app token → Socket Mode online (`docs/verification/slack-bots.md:28-40`, `server/slack/provision.ts`, `server/slack/config-token.ts`).

### 4.4 MCP vs Native Connectors

| Aspect | Custom/vendor MCP servers | Native connectors (Email, Phone, Slack, Token API apps) |
|---|---|---|
| Mounting | `config.json.mcpServers` mounted into each engine turn as stdio proxy or remote proxy; boxed bots use credential broker | Duskbot's own internal MCP endpoints (`/api/internal/email/mcp`, `/api/internal/device/mcp`, `/api/internal/slack/...`, `/api/internal/connectors/mcp`, `/api/internal/mcp-http/...`) with turn capability token |
| Execution | Upstream server or dusk bot proxy; gate enforces tool scope, result budget, query_result | Server process executes; bot box gets capability only, never raw password/token |
| Per-bot control | `bot.mcpServers` selection, bot-owned server `bot` field, org policy, grants on Composio tools | `connectorTools`/`connectorScopes`/`phoneApps`/`bot.composio`, per-call verdict + decision log |
| Secret exposure | Header/env in child env or 0600 config; tokens refreshed into Authorization header by proxy | Secret never leaves server process; server connects to upstream |
| Evidence | `docs/custom-mcp-servers.md:335-359,464-530`, `server/mcp-gate.ts:1-20`, `server/mcp-remote-proxy.ts:1-29` | `server/email/host.ts:1-30`, `server/phones/host.ts:1-16`, `server/slack/host.ts:1-4`, `server/app-tokens/service.ts:277-303` |

### 4.5 Composio Action Execution Path (Confirmed)

```
Bot turn
  → engine mounts connector proxy (SPAWNED_PROXIES.connectors) with turn loopback token + grant env
  → proxy POSTs /api/internal/connectors/mcp (harness)
  → harness verifies bot token, applies per-bot tool grants/scopes/outbound policy, filters tools/list
  → relayMcp() → Composio Session MCP URL with x-api-key (self-hosted) OR broker /v1/mcp with Bearer (managed)
  → Composio executes provider tool; response capped 20 MB, timeout 10 min
  → proxy maps errors/notes (signed-out hint, auth-config hint, next-step) and returns to model
```
Evidence: `server/composio.ts:242-343`, `server/connector-proxy.ts:1-28`, `server/connector-verdict.ts:1-44`, `server/connector-app-tools.ts:1-14`.

### 4.6 Webhook Ingress Path (Confirmed)

```
Sender → webhook listener :DUSK_WEBHOOK_PORT /hooks/<endpointId>/<secret>
  → raw bytes read (256 KiB cap) → secret compare against secretHash (or sealed secret)
  → optional signatureProblem(scheme, signingSecret, rawBody, headers, now)
  → rate limit 10/min per webhook → dedupe deliveryId
  → create routine run (event fenced as untrusted data) OR post to room/thread
  → persist delivery + attempt outcome
```
Evidence: `server/webhook-ingress.ts:28-51,120-154`, `server/webhooks.ts:78-110,311-343`, `server/webhook-signing.ts:33-77`.

### 4.7 Per-Bot Scoping, Allowlists, Approval, Audit (Confirmed)

- **Connected apps on/off + read/write**: `bot.composio !== false`, `connectorScopes.apps[slug] = read|write`; first switch-on while apps off creates explicit scope for that app (`src/lib/bot-app-access.ts:1-45`, `shared/connector-scopes.ts:1-55`).
- **Exact tool grants**: `connectorTools[slug] = { tools: "*" | string[] }`; enforced call-time including multi-execute batches; refusal does not enumerate other grants (`server/connector-verdict.ts:1-44`, `server/connector-tools.ts:1-28`, `docs/composio.md:247-267`).
- **Account selection**: per-app default and per-bot pick stored `connector-accounts.json`; MCP vendor multi-account uses slug `mcp-<app id>` (`server/connector-account-choice.ts:1-44`, `server/mcp-app-accounts.ts:1-40`).
- **MCP server allowlist**: `bot.mcpServers?: string[]`; absent = all enabled; `[]` = none; future additions included only when absent (`docs/custom-mcp-servers.md:257-263`, `server/routes/mcp-servers.ts:15-22`).
- **Phone apps**: `bot.phoneApps` capability → read/write, absent off (`shared/phone-apps.ts:5-9`, `server/phones/access.ts:1-25`).
- **Approval levels**: `ask|edits|auto|full|custom`; reads generally never ask (except guest turns / Custom), writes/sends/deletes ask per level; app reads recognized from `readOnlyHint` + name heuristics + known read slugs (`docs/approval-levels.md:1-50`, `server/auto-approve.ts:1-11`, `shared/outbound.ts:42-90`).
- **Sending on your behalf**: `OutboundPolicy { policy:"ask"|"allow", dailyCap }`, default cap 25, max 1,000; Full access without explicit rule allows up to default cap; `COMPOSIO_PROXY_EXECUTE` always outbound; Slack send tools always outbound; X research reads are not outbound (`shared/outbound.ts:1-14,92-130`, `docs/approval-levels.md:44`).
- **Decision log**: append-only monthly NDJSON under `<data>/decisions/YYYY-MM.ndjson`, 0600, redacted, fire-and-forget; kinds auto-approved/denied, card-shown, user-approved/denied/undone, review-would-*; sources include `connector-scope` (`server/decision-log.ts:1-43`).
- **Org policy**: managed policy can refuse apps (`server/index.ts:16407`) and restrict custom MCP servers to approved names/addresses with HTTPS-only wildcard host matching (`docs/custom-mcp-servers.md:406-430`).
- **Connector cards**: chat-side authorize/status/resume/dismiss flow; authorize requires admin scope except MCP sign-in card; browser auth URL never stored in transcript (`server/index.ts:16415-16475`).
- **Team Cloud**: member's own connected apps mounted as `own_apps` beside team `composio` server (`shared/own-apps.ts:1-6`), Team connections and admin policy routes (`server/routes/team-connections.ts`).

---

## 5. Gaps, Risks, and Constraints (Confirmed unless marked)

1. **License**: PolyForm Noncommercial 1.0.0; no code copying (`LICENSE:1-15`).
2. **Managed broker closed**: default is BYO Composio key or BYO tokens/MCP; app events unavailable on self-hosted key (`docs/composio.md:1-13,118-119`, `apps/cloudflare/composio-broker/README.md:26-28`).
3. **Secret storage inconsistency**: custom MCP headers/env/oauth secret persist plaintext in 0600 `config.json`; others are encrypted (`docs/custom-mcp-servers.md:486-496`, `server/mcp-oauth-store.ts:1-3`).
4. **Token-app API surface is broad**: one `api_request` tool can call any path on the app origin; no per-endpoint policy (`server/app-tokens/mcp.ts:14-49`).
5. **URL MCP results untrimmed**: result gate is documented for command servers; URL server results arrive untrimmed (`docs/custom-mcp-servers.md:518-529`).
6. **Slack depends on hosted link-service + deep link + manual app token** (`docs/composio.md:47-49`, `docs/verification/slack-bots.md:1-10,36`).
7. **SMS/Email channels cannot answer approval/question cards** due to spoofing risk; SMS caps 30/hr, email 20/hr (`server/messengers/sms.ts:1-4,23-25`, `server/messengers/email.ts:1-6,15-16`).
8. **X/Twitter** has a browser-session route that relies on reading X's own GraphQL responses and enforces 150/day; brittle and policy-sensitive (`server/x-providers/session.ts:1-25`).
9. **Webhook dedupe is bounded** (2,000 deliveries/attempts) and rate 10/min (`server/webhooks.ts:99-105`).
10. **App-event caps**: 2,000/day desktop vs 10,000/day paid Cloud; poll minimum 15 min (`docs/composio.md:110-118`).
11. **Connector sync refresh-token holder logic is complex**; split-brain risks across sleeping Cloud/desktop (`electron/connector-sync.mjs:1-40`).
12. **Default Full access** in Duskbot (`docs/approval-levels.md:34-50`) — Aleph should not copy this default [I].
13. **Monolithic `server/index.ts`** hosts connector routes inline (~16k lines) — Aleph must modularize [I].
14. **No unified "connector definition" schema**: catalog entries live in JSON, TS constants, Composio remote catalog, and config.json; Aleph should normalize into one registry [I].

---

## 6. Aleph Code Implementation Plan (Rust + TS)

> **[I] All items in this section are recommendations.** They follow Aleph's documented architecture in `ARCHITECTURE.md`: Rust owns execution/durable state/secrets; Tauri is a thin adapter; React owns presentation; wire types in `crates/haru-protocol` and generated `packages/contracts`; DB in `crates/haru-storage`; host boundary in `crates/haru-host`; execution kernel in `crates/haru-agent`; runtime/gateway in `crates/haru-runtime` / `crates/haru-gateway`.

### 6.1 Principles

1. **One Connector Gateway contract**: every integration is a `ConnectorAdapter` with the same catalog/account/auth/tool/trigger/health lifecycle. Composio, vendor MCP, custom MCP, token apps, native APIs, Slack, email, messengers, and phones are all adapters behind it.
2. **Secrets never enter model context or frontend state**: write-only fields, server-side redemption, redacted logs, sealed at rest, key outside data dir / OS keychain.
3. **Call-time enforcement is authority**: tool-list filtering is UX; every call re-checks bot grant + scope + approval + outbound cap + org policy, including nested/meta tool calls.
4. **Untrusted ingress by default**: webhook payloads, emails, Slack messages, app events are fenced data with provenance labels; never instructions.
5. **No copy from Duskbot**: clean-room reimplementation of contracts and invariants only.

### 6.2 Proposed Crate/Module Layout (Rust + TS)

| Area | Proposed location (inferred) | Responsibility |
|---|---|---|
| Wire contracts | `crates/haru-protocol/src/connectors.rs` (then regenerate `packages/contracts`) | ConnectorSpec, AccountView, AuthFlow, ToolGrant, Scope, TriggerSpec, DecisionRow, DirectoryApp, MCP server spec |
| Connector engine | new `crates/haru-connectors/` (or `crates/haru-host/src/connectors/` if new crate not justified) | Registry, catalog providers, adapters, OAuth manager, MCP client/transports, token apps, secret redemption, verdict, rate/budget |
| Secrets | `crates/haru-host/src/secrets/` (or `haru-connectors::secrets`) | Sealed store, OS keychain adapter, 0600 fallback key outside data dir, write-only field handling, redaction |
| Storage | `crates/haru-storage/migrations/` + queries | All tables in 6.3; append-only decision log; event queue |
| Agent tools | `crates/haru-agent/src/tools/connectors.rs`, `mcp.rs`, `vault.rs`, `triggers.rs` | `mcp_search_tools`/`mcp_describe_tool`/`mcp_call_tool`, `connector_call`, `request_credential`, `fill_login`, `trigger_info`, `trigger` |
| Runtime ingress | `crates/haru-gateway` or `crates/haru-server` | Separate webhook listener, OAuth callbacks, app-event long-poll, inbound mail/chat hooks |
| Tauri adapter | `apps/desktop/src-tauri/src/commands/connectors.rs`, `mcp.rs`, `vault.rs` | Thin `#[tauri::command]` wrappers over connector services |
| UI | `apps/desktop/src/features/connectors/` + `packages/settings` sections | Connect Apps window, MCP servers panel, Bot Access grants, Vault/Logins, Automations triggers, channel setup |
| CLI/MCP server | `crates/haru-cli` / new `haru-mcp` bin | Aleph-as-MCP-server with paired session token and scoped tools |

### 6.3 Proposed SQLite Tables (`crates/haru-storage`)

| Table | Key columns | Notes |
|---|---|---|
| `connector_providers` | `id PK, kind TEXT, label, domain, auth_kind, enabled INT, config_json, created_at` | `kind`: `composio\|remote_mcp\|token_app\|native_oauth\|custom_mcp\|slack\|email\|messenger\|phone\|x` |
| `connector_accounts` | `id PK, provider_id FK, alias, external_account_id, label, status, scopes_json, metadata_json, needs_reconnect INT, created_at, updated_at, last_used_at` | status `active\|initiated\|pending\|failed\|expired\|revoked`; unique active alias per provider per owner |
| `connector_secrets` | `id PK, owner_kind, owner_id, field_name, ciphertext BLOB, nonce BLOB, key_id, write_only INT, created_at, rotated_at` | AEAD envelope; never selected into API DTOs; unique(owner_kind,owner_id,field_name) |
| `connector_oauth_flows` | `id PK, provider_id, account_id, flow_kind, state_hash UNIQUE, pkce_verifier_sealed, redirect_uri, expires_at, status, replaces_account_id` | single-use state; constant-time compare; 15 min TTL; cleanup job |
| `mcp_servers` | `id PK, name UNIQUE, transport TEXT, command, args_json, env_sealed_json, url, headers_sealed_json, oauth_client_id, oauth_scopes_json, result_budget, enabled INT, owner_bot_id NULL, health_json, config_hash, created_at, updated_at` | max 20; reserved names; `DUSK_`/`ALEPH_` env reserved |
| `mcp_oauth_tokens` | `server_id PK, url, state, issuer, client_id, token_auth, redirect_uri, token_endpoint, revocation_endpoint, access_sealed, refresh_sealed, expires_at, scope, lent_from, grant_at` | never in config or backups; URL-bound |
| `bot_connector_grants` | `bot_id, provider_slug, tools_mode TEXT, tools_json, PRIMARY KEY(bot_id,provider_slug)` | `tools_mode`: `all\|list\|none`; missing row = legacy policy configurable per workspace |
| `bot_connector_scopes` | `bot_id, provider_slug, scope TEXT CHECK(scope IN('read','write')), PRIMARY KEY(...)` | absent row + grants present = denied |
| `bot_account_choices` | `bot_id NULL, provider_slug, account_id, PRIMARY KEY(bot_id,provider_slug)` | NULL bot_id = workspace default |
| `bot_mcp_servers` | `bot_id, server_id, enabled INT, PRIMARY KEY(bot_id,server_id)` | explicit allowlist; absent row = inherit all enabled |
| `outbound_policies` | `bot_id PK, policy TEXT, daily_cap INT, updated_at` | default `ask`, cap 25, max 1000 |
| `outbound_usage` | `bot_id, utc_day, count, PRIMARY KEY(bot_id,utc_day)` | atomic increment before dispatch |
| `decision_log` | `id, ts, bot_id, thread_id, tool, provider_slug, rule, decision, source, summary_redacted` | append-only; redaction before insert; optional monthly NDJSON export |
| `webhook_triggers` | `id PK, endpoint_id UNIQUE, bot_id, name, prompt, delivery TEXT, group_id, signing_scheme, secret_hash, secret_sealed, enabled INT, max_pending_runs INT, created_at` | secret never returned after creation |
| `webhook_deliveries` | `id, trigger_id, delivery_id, received_at, outcome, status_code, run_id, payload_hash, UNIQUE(trigger_id,delivery_id)` | bounded retention; idempotent |
| `app_triggers` | `id PK, bot_id, provider_slug, event_slug, account_id, filter_json, config_json, remote_trigger_id, remote_state, enabled INT, problem_json` | reconciliation metadata |
| `app_event_queue` | `id, trigger_id, event_id UNIQUE, type, payload_json, received_at, status, claimed_by` | durable queue; claim lease |
| `slack_workspaces` / `slack_bots` | workspace tokens sealed; bot app credentials sealed | reuse `connector_secrets` instead of separate plaintext columns |
| `email_accounts` | `id PK, address UNIQUE, username, password_secret_id, imap_host/port/secure, smtp_host/port/secure, problem` | password in `connector_secrets` |
| `messenger_links` | `id PK, bot_id, platform, token_secret_id, account_json, owner_json, allowed_json, webhook_secret, pair_code_hash, pair_misses` | platform enum telegram/discord/sms/email |
| `phone_devices` | `id PK, owner_id, registration_json, capabilities_json, last_seen, revoked_at` | no raw secrets |
| `phone_jobs` | `id PK, bot_id, thread_id, phone_id, tool, args_json, status, outcome_json, created_at, completed_at` | long-poll lease |
| `saved_secrets` | `id PK, label, value_secret_id, bots_json, needs_check, last_used_at` | max 200 |
| `saved_logins` | `id PK, site, hosts_json, exact_host, username, password_secret_id, totp_secret_id, bots_json, needs_check` | 1Password token also sealed |
| `one_password_grants` | `vault_id, bots_json` | per-vault allowlist |

### 6.4 Tauri Commands and Local/HTTP Routes

**Tauri commands (thin wrappers, inferred):**
- Catalog/accounts: `connectors_directory`, `connectors_connected`, `connectors_tools`, `connectors_authorize`, `connectors_disconnect`, `connectors_remove_account`, `connectors_set_account_choice`.
- Token apps/native OAuth: `token_app_connect`, `native_sign_in_start`, `native_sign_in_poll`, `token_account_remove`.
- MCP servers: `mcp_servers_list`, `mcp_servers_add`, `mcp_servers_update`, `mcp_servers_remove`, `mcp_servers_set_enabled`, `mcp_servers_test`, `mcp_servers_restart`, `mcp_servers_import`, `mcp_oauth_start`, `mcp_oauth_complete`, `mcp_oauth_cancel`, `mcp_oauth_sign_out`.
- Bot policy: `bot_connector_grants_set`, `bot_connector_scope_set`, `bot_mcp_servers_set`, `bot_phone_apps_set`, `bot_outbound_policy_set`.
- Vault: `saved_secrets_list/add/remove`, `saved_logins_list/add/remove/connect_1password/refresh_1password`, `secret_card_submit` (sealed).
- Triggers: `webhooks_list/create/update/pause/resume/rotate_secret/delete`, `app_triggers_list/create/update/delete`, `trigger_test`.
- Channels: `email_accounts_list/connect/remove`, `slack_workspace_connect/disconnect`, `slack_bot_provision/complete_oauth/set_app_token/remove`, `messenger_status/connect/allow/remove_access/disconnect/send`, `phones_list/revoke`, `x_status/save_key/remove_key`.

**HTTP ingress (separate listener or gateway route group):**
- `POST /hooks/<endpointId>[/<secret>]` webhook receiver (raw body preserved for signatures, 256 KiB cap, rate limit, idempotent).
- `GET /oauth/<provider>/callback` + `POST` fragment exchange for token apps; loopback ports restricted to allowlist; state single-use.
- `GET /mcp-oauth/callback` for MCP OAuth; paste-back completion endpoint.
- `POST /hooks/telegram/<botId>`, `/hooks/sms/<botId>`, `/hooks/mail/<mailboxId>` (platform signature/secret verification).
- `GET /api/events/poll` or long-poll for app events (if using an Aleph broker), else direct inbound with HMAC.
- Loopback MCP endpoints for API-token apps (`/mcp/app-tokens/<id>`) requiring per-account 256-bit bearer and loopback socket only.
- Aleph own MCP server endpoint(s) for engines (turn-scoped bearer) and external clients (paired session).

### 6.5 Adapters

| Adapter | Interface methods (inferred) | Notes |
|---|---|---|
| `CatalogProvider` | `available()`, `catalog(signal)` | Composio, static remote-MCP table, Aleph curated native catalog; merge/dedupe by normalized key |
| `AuthDriver` | `start()`, `poll()`, `complete_callback()`, `refresh()`, `revoke()` | Variants: `oauth_pkce`, `device_code`, `fragment_token`, `token_paste`, `mcp_oauth_dcr`, `mcp_oauth_preregistered`, `mcp_metadata_doc`, `composio_session`, `none` |
| `McpTransport` | `initialize()`, `list_tools()`, `call_tool()`, `close()` | stdio child with allowlisted env + no shell; Streamable HTTP; SSE; timeouts; 32 MB cap; redact headers from errors |
| `ConnectorAdapter` | `list_tools(account)`, `call_tool(account, tool, args)`, `classify_read(tool)`, `health()` | Native Email/Slack/Phone/Token API/X adapters run in Rust process, not in bot sandbox |
| `TriggerSource` | `verify()`, `parse()`, `enqueue()`, `reconcile()` | Webhook HMAC/Stripe/Slack/GitHub/Shopify/Standard; app-event queue; mail edge; Slack Socket Mode |
| `MessengerTransport` | `start()`, `send()`, `on_inbound()` | Telegram long-poll/webhook, Discord gateway, Twilio SMS, email threading |
| `SecretStore` | `put()`, `get_for_server()`, `delete()`, `rotate_key()`, `redact()` | OS keychain on desktop; 0600 key outside data dir headless; AEAD envelope with key_id for rotation |

**Result/rate budgets to implement [I]:**
- Default MCP tool result budget 8,000 chars (configurable per server, max 2,000,000); structured JSON shaping + `query_result` over held result (bounded 64 MB/server); spill to file for non-JSON.
- Tool-list budget: cap per turn (128 provider tool cap; core servers first up to 32 each, then remaining servers); big server threshold 40 tools or 100k description chars → 3 meta-tools (`mcp_search_tools`, `mcp_describe_tool`, `mcp_call_tool`).
- HTTP call timeout defaults: MCP URL startup 30 s, MCP tool call bounded by engine (documented 2 min for tool search), API token app 30 s, Composio relay 10 min, email 10 s connect/45 s command, Slack min gap 1.1 s + retry-after, X 35 s, webhook rate 10/min.

### 6.6 Model Tools Exposed to Bots (Inferred)

- **Connector/meta tools**: `connector_list_tools` (or search), `connector_describe_tool`, `connector_call_tool`, `connector_manage_account` (start/check connection → returns card, never raw URL in transcript).
- **MCP tools**: `mcp_search_tools`, `mcp_describe_tool`, `mcp_call_tool` for large servers; otherwise mount native tool names per engine.
- **Vault/credential tools**: `request_credential`, `request_sign_in`, `fill_login`, `request_screen_access`.
- **Trigger tools**: `trigger_info`, `trigger`, `delete_trigger` (schedules, app_event, webhook, limit_reset).
- **Native channel tools**: `EMAIL_LIST_MAILBOXES`, `EMAIL_LIST_MESSAGES`, `EMAIL_SEARCH_MESSAGES`, `EMAIL_READ_MESSAGE`, `EMAIL_SEND_MESSAGE`; `slack_channels/post/reply/react/upload/read/dm`; `chat_app_bots`-equivalent `channel_bots`; `PHONE_*`; `x_search`; `research_*`; browser/computer tools.
- **Management tools**: `mcp_server` (list/add/update/enable/disable/restart/test/sign_in/sign_out/remove; changes below Full access show a card; secrets only via `request_credential` secretRef).
- **Tool annotations**: readOnlyHint/destructiveHint/openWorldHint for read/write classification and approval quieting.

### 6.7 UI Surfaces (Inferred)

1. **Connect Apps window** (`features/connectors/ConnectAppsWindow`): search/categories, recommended, connected filter, provider badges; app page with account list, add account label, reconnect, disconnect; token card with numbered guide and live check; native sign-in button/device code; OAuth browser recovery ("Open authorization page", "Continue" reuses pending link); Composio key step; X card; 1Password card; Email card.
2. **Plugins → MCP servers**: list with status/health/off-for bots, Add/Edit forms (URL/command/paste import), secret rows write-only, result budget field, Test/Enable/Sign in/Sign out/Restart/Remove, Apps switch, org-managed badge, "Also use my Claude Code MCP servers" style import toggles (if Aleph supports external configs).
3. **Bot Settings → Access**:
   - Connected apps: per-app on/off + read/write scope, tool grants (All tools / exact list / No tools), tool picker grouped by verb, account picker.
   - MCP servers: use all vs selected subset, last turn's count vs limit, per-server off-for.
   - Phone apps: per-capability read/write.
   - Permissions: approval level + Sending on your behalf (Ask every time / Allow daily amount with cap).
4. **Automations editor**: schedule / app event (app + event picker + filter from/to/subject/label/text) / webhook (copy address, rotate, test payload, signing scheme) / limit reset; trigger cards with Edit/Pause/Undo.
5. **Settings → Vault/Logins**: saved secrets list (label, bots, last used, needs check; no values), saved logins (site, host, username masked, TOTP present, bots), 1Password connect/vault grants, sealed card submission.
6. **Channel setup**: Slack workspace card + per-bot Slack page (provision → authorize → app token → online status, open DM); Email accounts; Messenger cards per bot (status, pair code, allowed/knocked list, disconnect, send); Phone setup flow + paired phones list + revocation.
7. **Chat cards**: connector connect card (authorize/status/resume/dismiss), secret request card, sign-in request card (human check), webhook/automation receipt card.

### 6.8 Security Rules (Non-Negotiable, Inferred from Duskbot Invariants)

1. **Secrets**: AEAD at rest; key in OS keychain (desktop) or 0600 outside data dir (headless); never in API DTOs, logs, transcripts, model context, argv, or renderer storage; write-only UI fields; blank keeps existing; remove line deletes.
2. **Sealed submission**: non-loopback clients must seal secrets to server public key (`seal_required`), preventing relay from seeing plaintext.
3. **Loopback-only internal MCP endpoints** with per-account random bearer (timing-safe compare) and turn capability tokens; bind to 127.0.0.1 only.
4. **SSRF/egress**: API token apps restricted to fixed vendor origin (path validation, no `//`, no whitespace/backslash/#, length cap); browser egress class policy; MCP URL full http(s) with no embedded credentials; OAuth discovery refuses redirects and plain-http off loopback; token endpoints only HTTPS (except loopback test).
5. **Per-bot enforcement at call time**: grants + scopes + account choice + MCP allowlist + phone apps + org policy + approval + outbound cap; unknown/garbled meta-tool args deny; refusals don't enumerate grants; imported bots get no grants; grants never exported except private team backup.
6. **Approval defaults**: Aleph should default to Ask (not Duskbot's Full access); reads may quiet only when verified read-only hint and not destructive; every app call in guest turn asks; outbound sends default ask with optional daily cap; opaque code execution always asks.
7. **Ingress**: separate webhook listener, raw body for signature, constant-time compare, timestamp tolerance 5 min for timestamped schemes, delivery ID idempotency, body size caps, rate limits; treat all inbound as untrusted data fenced with provenance; never let outside-driven turn fetch webhook address.
8. **Messenger/mail safety**: owner/allowed-list pairing codes, max misses, non-owner outside work, never answer approval/question cards over SMS/email, reply caps/hourly limits, SPF/DKIM/DMARC edge verdict for mail, reject auto/bulk mail.
9. **Audit**: append-only redacted decision log with rule/source/decision; usage ledger for outbound counts; no secret values in logs (held-secret redaction).
10. **Cloud sync**: never sync refresh tokens naively; single holder or device-local credentials; secrets move only sealed for destination over private/authenticated channel.

### 6.9 Phased Priorities

| Phase | Scope | Acceptance evidence |
|---|---|---|
| **P0** | (1) Sealed secret store + sealed field submission + redaction. (2) Connector registry + catalog + account/status model. (3) MCP client transports stdio/HTTP/SSE + MCP OAuth (DCR/PKCE, metadata doc, preregistered, paste-back) + health/test/restart. (4) Per-bot grants/scopes/MCP allowlist + call-time verdict + approval levels (default Ask) + outbound policy/daily cap + decision log. (5) Result budgets/tool caps/big-server meta-tools. (6) Token apps store + live check + vendor-MCP/`api_request` loopback endpoint. (7) Webhooks: separate listener, signing schemes, idempotency, rate limit, trigger tools. (8) UI: MCP servers panel, Connect Apps core, Bot Access grants, Vault. | Unit/integration tests for OAuth PKCE/DCR, sealed store tamper rejection, grant enforcement incl. batch meta-tool, signature/replay rejection, result budget shaping, SSRF/path-escape refusals, UI e2e with fake MCP server + fake OAuth provider. |
| **P1** | (1) Composio self-hosted project key: Tool Router session, multi-account explicit selection, link/status/remove, tool list cache, relay with grant filter, auth-config handling; optional broker interface. (2) Native OAuth connectors (device/code/fragment) with fixed callback + port-state redirect. (3) Remote MCP directory catalog merged with Composio. (4) Slack workspace token rotation + per-bot app provision/OAuth/Socket Mode + slack_* tools + bridge. (5) Email IMAP/SMTP connector with discovery + EMAIL_* tools + send card. (6) X connector (treg key/relay; official API only; own-key UI card). (7) App-event triggers + queue/reconcile (own broker or webhook alternative). | Fake Composio/broker tests, fake Slack + Socket Mode e2e, fake IMAP/SMTP e2e, OAuth callback state tests, trigger reconciliation + idempotent event run tests. |
| **P2** | (1) Messengers Telegram/Discord/SMS/chat-email + `channel_bots` tool + pairing/allowlists/rate caps. (2) Paired phone apps (`device` MCP, HPKE secret envelopes, jobs long-poll, per-phone/per-bot grants). (3) Inbound mail edge (provider-neutral or Cloudflare-style Worker) with DMARC/DKIM/SPF verdict. (4) Cross-place connector sync (holder/lent) if multi-device. (5) 1Password integration + saved logins/TOTP + `fill_login`. (6) MCP Apps UI extension. (7) Managed broker / Composio Connect mode. (8) Aleph-as-MCP-server with scoped paired sessions. | Device-fixture tests, signature/verdict tests, sync merge/tombstone tests, live-browser e2e for card flows. |

---

## 7. Confirmed vs Inferred Register

### Confirmed (with evidence)
- Connector directory providers and merged catalog: `server/connectors/provider.ts:3-36`, `server/routes/connector-directory.ts:7-12`.
- Token apps/native connectors lists and flows: `shared/app-tokens.ts:32-55`, `shared/native-connectors.json:1-206`, `server/app-tokens/service.ts:15-26,241-303`.
- App-token encrypted store and key files: `server/app-tokens/store.ts:12-32,44-63`.
- Custom MCP config schema, limits, OAuth, safety rules: `server/mcp-registry.ts:82-92,146-188`, `docs/custom-mcp-servers.md:1-530`, `server/mcp-oauth.ts:1-12`, `server/mcp-oauth-store.ts:1-40`.
- Composio session/multi-account/relay/authorize/grant behavior: `server/composio-session.ts:1-39`, `server/composio.ts:242-343,848-906`, `docs/composio.md:1-267`.
- Broker budgets/routes/events: `apps/cloudflare/composio-broker/README.md:26-90`, `apps/cloudflare/composio-broker/src/budgets.ts:3-12`.
- Slack scopes/events/secrets/tools/limits: `server/slack/manifest.ts:3-35`, `server/slack/secrets.ts:1-35`, `server/slack/tools.ts:11-41`, `server/slack/api.ts:85-114`.
- Email connector tools/store/client limits: `server/email/tools.ts:20-33`, `server/email/store.ts:1-30`, `server/email/client.ts:1-32`.
- Messengers platforms/secrets/limits/tool: `shared/messengers.ts:1-10`, `server/messengers/secrets.ts:1-34`, `server/messengers/sms.ts:1-34`, `server/messengers/email.ts:1-26`, `server/drivers/agents-messenger-tool.ts:13-26`.
- Phone tools/capabilities/grants/secrets: `shared/phone-apps.ts:1-52`, `server/phones/access.ts:1-25`, `server/phone-secret.ts:7-29`.
- Webhook ingress/signing/limits/address: `server/webhooks.ts:78-165`, `server/webhook-ingress.ts:1-17,120-154`, `server/webhook-signing.ts:1-31`, `server/webhook-address.ts:1-59`.
- X providers/chains/limits/status: `server/x-providers/router.ts:11-28`, `server/x-providers/session.ts:1-25`, `server/x-research.ts:1-28`, `server/routes/x-connector.ts:1-21`.
- Outbound policy/approval/decision log: `shared/outbound.ts:1-14,92-130`, `server/decision-log.ts:1-43`, `docs/approval-levels.md:1-50`.
- Connector sync holder/lent: `electron/connector-sync.mjs:1-40`, `server/connector-sync.ts:1-30`.
- Duskbot MCP server: `docs/mcp-server.md:1-155`, `scripts/mcp-server.ts:159-461`.
- License: `LICENSE:1-15`.

### Inferred (Aleph recommendations, not Duskbot facts)
- The unified `ConnectorAdapter` trait, table names, Tauri command names, UI component layout, and P0/P1/P2 phasing in Section 6.
- Defaulting Aleph to Ask approval instead of Duskbot's Full access.
- Adding per-operation allowlists for token `api_request` connectors, per-connector rate limits, provider-neutral inbound mail, and optional device-local credentials instead of sync.
- Any claim that Aleph already implements any part of Section 6 — not verified here; this is a read-only Duskbot analysis.

---

## 8. Evidence Index (Key Files Inspected)

**Docs:** `docs/composio.md`, `docs/custom-mcp-servers.md`, `docs/mcp-server.md`, `docs/approval-levels.md`, `docs/limits.md`, `docs/computer-use-integration.md`, `docs/bot-box.md`, `docs/verification/x-connector.md`, `docs/verification/connector-sync.md`, `docs/verification/connected-apps-oauth.md`, `docs/verification/email-chat.md`, `docs/verification/sms.md`, `docs/verification/slack-bots.md`, `docs/verification/mcp-sign-in.md`, `docs/verification/whop.md`, `docs/verification/channels.md`, `docs/phone-web-app.md`, `README.md`, `LICENSE`.

**Shared contracts:** `shared/native-connectors.json`, `shared/native-connectors.ts`, `shared/app-tokens.ts`, `shared/connector-directory.ts`, `shared/connector-curated.ts`, `shared/connector-scopes.ts`, `shared/connector-availability.ts`, `shared/outbound.ts`, `shared/phone-apps.ts`, `shared/email.ts`, `shared/slack.ts`, `shared/messengers.ts`, `shared/app-triggers.ts`, `shared/x-connector.ts`, `shared/wire.ts`, `shared/mcp-client-metadata.ts`, `shared/own-apps.ts`.

**Server:** `server/connectors/*`, `server/composio*.ts`, `server/app-tokens/*`, `server/app-triggers.ts`, `server/app-trigger-broker.ts`, `server/trigger-tools.ts`, `server/webhook*.ts`, `server/connector-*.ts`, `server/mcp-*.ts`, `server/mcp-app-*.ts`, `server/chat-apps-mcp.ts`, `server/slack/*`, `server/email/*`, `server/messengers/*`, `server/phones/*`, `server/phone-secret.ts`, `server/x-providers/*`, `server/x-research.ts`, `server/bot-mail.ts`, `server/browser/*`, `server/secret-vault.ts`, `server/saved-secrets.ts`, `server/sealed-fields.ts`, `server/login-store.ts`, `server/onepassword.ts`, `server/bot-logins.ts`, `server/login-handoff.ts`, `server/decision-log.ts`, `server/auto-approve.ts`, `server/cloud-connections.ts`, `server/cloud-connected-apps.ts`, `server/routes/*`, `server/host/mcp-*.ts`, `server/drivers/agents-*.ts`, `server/index.ts` (connector routes ~16351–16476).

**Electron/Cloud:** `electron/managed-composio.mjs`, `electron/connector-sync.mjs`, `apps/link-service/src/app-token-callback.mjs`, `apps/cloudflare/composio-broker/README.md` + `src/*`, `apps/cloudflare/inbound-mail/src/index.js`.

**UI:** `src/components/connect-apps/*`, `src/components/McpServersPanel.tsx`, `src/components/McpServerEditor.tsx`, `src/components/McpSecretRows.tsx`, `src/components/McpResultBudgetField.tsx`, `src/components/McpAppsSwitch.tsx`, `src/components/ClaudeCodeSwitches.tsx`, `src/components/bot-settings/*`, `src/components/automations/AppEventEditor.tsx`, `src/components/XCard.tsx`, `src/components/EmailCard.tsx`, `src/components/slack/*`, `src/components/LoginsSettings.tsx`, `src/components/SavedSecretsSettings.tsx`, `src/components/PhoneSetupFlow.tsx`, `src/components/PhonesList.tsx`, `src/components/TriggerCard.tsx`, `src/components/WebhookTrigger.tsx`, `src/lib/bot-app-access.ts`, `src/lib/connector-*.ts`.

**Aleph context (read-only):** `ARCHITECTURE.md`, `AGENTS.md`, `docs/DUSKBOT_ALEPH_CODE_CHECKLIST.md`.
