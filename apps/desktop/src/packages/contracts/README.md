# @haru/contracts

Shared ARK protocol types, generated from the Rust crate
[`crates/haru-protocol`](../../../../../crates/haru-protocol).

This is a **logical module** inside the single `haru` frontend package - there is
no separate npm package and no build step. Import it relatively:

```ts
import {
  contractVersion,
  type EventEnvelope,
  type RunLifecyclePayload,
  type RunStatus,
} from "../packages/contracts";
```

## What is here

| Export | Meaning |
|---|---|
| `contractVersion` | Version of the protocol contract (`ark.protocol.v1`). |
| `eventRegistryVersion` | Version of the event namespace registry. |
| `eventNamespaces` / `EventNamespace` | The registered ARK namespaces (`ark`, `core`, `skill`, ...). |
| `ProjectId`, `ThreadId`, `SessionId`, `RunId`, `TurnId`, `OperationId`, `MailboxId`, `CheckpointId`, `AgentId`, `TriggerId` | Canonical opaque IDs; plain strings on the wire. |
| `RunStatus`, `VantaOutcome` | Run lifecycle and settled outcome. |
| `AgentStatus`, `AgentProfile`, `AgentSummary` | Headless-daemon agent definition and live read model. |
| `TriggerKind`, `TriggerConcurrency`, `TriggerFireOutcome`, `TriggerDefinition`, `TriggerSummary`, `TriggerFireRequest`, `TriggerFireResult` | Headless-daemon triggers. Webhook secrets travel only as `webhook_secret_ref` (hash/store reference), never raw. |
| `PermissionDecision` | Shared decision for the host and tool gates (`allow`, `deny`, `ask`). |
| `EventKind`, `RegisteredEventKind`, `EventScope`, `EventEnvelope<P>` | Typed runtime event envelope. |
| `RunLifecyclePayload`, `TurnLifecyclePayload`, `CheckpointPayload`, `RecoveryPayload`, `QualityGatePayload`, `QualityFinding`, `MailboxPayload`, `PermissionPayload` | Payloads for lifecycle, recovery and quality events. |
| `AgentRegisteredPayload`, `AgentUpdatedPayload`, `AgentRetiredPayload`, `AgentStatusChangedPayload`, `TriggerCreatedPayload`, `TriggerUpdatedPayload`, `TriggerFiredPayload`, `TriggerSkippedPayload`, `TriggerDisabledPayload` | Daemon `agent.*`/`trigger.*` event payloads, each with explicit project/agent(/trigger) scope. |

## Generating

`generated/index.ts` is checked in and is **never edited by hand**. The Rust
types in `crates/haru-protocol` are the source of truth.

From the repository root:

```powershell
npm run contracts            # generate
npm run contracts -- --check  # verify no diff (CI)
```

The root `contracts` script is intentionally not added in this slice (the root
`package.json` is owned elsewhere). Until it is wired, run the script directly:

```powershell
node scripts/generate-contracts.mjs
node scripts/generate-contracts.mjs --check
```

Both forms run `cargo run -p haru-protocol --bin generate-contracts`, which works
offline with only `serde` and `serde_json`. `--check` exits non-zero when the
checked-in file is stale. `cargo test -p haru-protocol` also fails on drift
(`tests/contracts_no_drift.rs`).

## How the desktop and CLI consume it

- **Desktop (Rust):** `backend` depends on `haru-protocol` and serializes these
  types over the Tauri command/event boundary.
- **Desktop (React):** imports this package for envelope/payload types and the
  `contractVersion` it shows in diagnostics.
- **CLI / headless server:** `haru-cli` and `haru-server` speak the same Rust
  types over the loopback API, so a CLI client parses the same JSON the
  generated TypeScript describes.

Do not add a second copy of an ID, status or envelope type in the frontend:
extend `haru-protocol` and regenerate.
