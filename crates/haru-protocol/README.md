# haru-protocol

Canonical ARK protocol types: IDs, run lifecycle, typed events and generated
TypeScript contracts. Dependency-light by design (`serde` + `serde_json`), with
no Tauri, database, provider or frontend coupling.

## Modules

| Module | Contents |
|---|---|
| `ids` | `ProjectId`, `ThreadId`, `SessionId`, `RunId`, `TurnId`, `OperationId`, `MailboxId`, `CheckpointId`, `AgentId`, `TriggerId` - validated, serde-transparent newtypes. |
| `status` | `RunStatus` (queued ... exhausted) with `is_terminal`, `is_live`, `vanta_outcome`; `VantaOutcome`. |
| `agents` | `AgentStatus`, `AgentProfile` (durable daemon-agent definition), `AgentSummary` (live read model). |
| `triggers` | `TriggerKind` (`webhook`/`schedule`/`manual`), `TriggerConcurrency` (`skip`/`queue`), `TriggerDefinition`, `TriggerSummary`, `TriggerFireRequest`, `TriggerFireResult`. Webhook secrets appear only as `webhook_secret_ref` (a hash/store reference), never raw. |
| `events` | `EventEnvelope<P>`, `EventScope`, `EventKind`, the versioned namespace registry, and lifecycle/recovery/quality plus daemon `agent.*`/`trigger.*` payloads with explicit project/agent(/trigger) scope. |
| `permission` | `PermissionDecision` (`allow` / `deny` / `ask`) shared by host and tool paths. |
| `contracts` | Deterministic TypeScript emitter. |

## Generate the TypeScript contracts

```powershell
node scripts/generate-contracts.mjs           # write apps/desktop/src/packages/contracts/generated/index.ts
node scripts/generate-contracts.mjs --check   # fail on drift
```

Or directly:

```powershell
cargo run -p haru-protocol --bin generate-contracts -- --check
```

## Workspace membership

This crate is added to the `backend` workspace by the integration slice. The
exact line for the root `Cargo.toml`'s `[workspace] members` is:

```toml
    "crates/haru-protocol",
```

Place it with the other `crates/*` members (alphabetically near
`"crates/haru-orchestrator"`). Until that line lands, `cargo` commands for this
crate must run from an isolated copy with its own `[workspace]` table.
