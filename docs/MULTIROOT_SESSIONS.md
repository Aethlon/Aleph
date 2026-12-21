# Multi-root sessions — cross-package work in one session

Status: accepted design (investigation complete). Implementation pending, phased below.

## Recommendation

**Workspace = a set of roots with one primary.** A session keeps its primary
dir as its identity key everywhere (DB file, pool key, project lease, pending
queue, mailbox `project_dir`, claim `dir`, run `project_dir`, memory scope).
A new additive `roots` capability widens where tools may read/write. Scope-to-
one-package stays the default and the fast path; cross-package access is an
explicit per-session opt-in.

True multi-root composite keys are **rejected**: they would break the
mailbox+continuation single-transaction admission, single-file claim recovery,
and pool semantics, and would require destructive DB migration. Cross-project
**delegation** (bots/supervision) remains the complement for parallel isolated
work — not the answer to interactive cross-package sessions.

## Core type (additive)

```rust
// HarnessOptions
#[serde(default)]
pub roots: Vec<RootGrant>,   // empty ≡ [dir] (legacy behaviour, byte-identical)

pub struct RootGrant {
    pub path: String,                 // canonical absolute secondary root
    pub access: String,               // "read" | "write" (secondary default: read)
    pub repo_root: Option<String>,    // git toplevel resolved at start
    pub worktree_path: Option<String>, // mapped checkout when thread is isolated
}
```

Validation at start (next to the existing trust gate): every root trusted,
exists, is a directory; primary deduplicated; overlapping roots collapse to
the outermost with the stronger access; untrusted secondary root = hard error.

## Key invariants

- **Primary DB is the session's durable home; secondary roots get no rows.**
  Claims, mailbox, ownership, queue, leases stay in/ keyed by primary.
- **Sandbox check becomes root-set aware** via one internal type
  (`SandboxRoots::resolve / owning_root / check`) threaded through the three
  choke points: `agent_tools::check_scope`, `TauriHost`, and the router grant.
  Relative paths resolve against primary; absolute paths must fall under some
  root; write tools require the owning root to be write-granted (denial before
  any approval prompt).
- **Resource claims** stay absolute-path keyed; in multiroot mode relative
  claim resources are refused, and acquisition uses owning-root-resolved
  absolutes.
- **Worktrees:** same repo (the common monorepo case) = one worktree, each
  grant mapped by subpath, per-root `node_modules` junctions; distinct repos =
  one worktree per repo with per-repo merge-back results (never hidden,
  never claimed atomic). Checkpoints: one snapshot per repo under one id.
- **Memory:** primary-only preferences/episodes writes; secondary roots
  contribute a read-only episode digest at prompt-build time; cross-package
  writes go through the existing opt-in `shared_memories`. Secondary roots are
  never merged into the primary Vanta index; the system prompt carries a
  bounded, data-only root map stating index coverage.
- **Compaction/ledger:** untouched (transcript-local; ledger evidence uses
  root-qualified paths the router already resolves).
- **Downgrade guard:** `roots_schema = 1` marker; an older binary resuming a
  multiroot claim fails closed ("created by a newer HARU/Aleph with extra
  workspace roots") instead of silently running primary-only.
- **UI:** the IDE stays single-project; multi-root is an ADE composer property
  (+ add root chips, read/write toggle, primary locked to the thread's
  project). Thread header shows "primary +N roots".

## Phases (each ships behind `roots` defaulting empty; rollback = stop sending the field)

| Phase | Scope | Exit criteria |
|---|---|---|
| 0 | Types & plumbing, additive `roots_json` columns, resume guard | suite green, single-root byte-identical |
| 1 | Read access across roots (read/grep/list/LSP/batch_read) | multiroot read-only session + escape/`..`/symlink/case tests |
| 2 | Write + permissions + claims (owning-root resolution, access check before approvals) | cross-root write session + claims contention test |
| 3 | Worktrees & checkpoints (same-repo mapping, multi-repo per-repo merge-back) | monorepo E2E: edit desktop+crates from one thread, one merge-back |
| 4 | Memory & context (continuity digest fan-out, shared-memory recall filter, root-map block) | no cross-writes to foreign project DBs (asserted) |
| 5 | Durability hardening (union lease check or durable claims, downgrade tests) | crash-recovery eval passes multiroot |

## Top risks (guarded)

1. Silent downgrade on resume by older binary → `roots_schema` marker + fail-closed.
2. Relative-path ambiguity → write tools resolve via owning root; root map states the rule.
3. Claim-key collision across roots → owning-root absolutes; relative claims refused.
4. Checkpoint partial failure across repos → per-repo rows + reported progress.
5. Merge-back non-atomicity (multi-repo) → per-repo results; same-repo default avoids it.
6. Memory confidentiality bleed → primary-only writes; read-only digests; shared-memory opt-in.
7. Index blind spots → root map states coverage; per-root grep/LSP from Phase 1.
8. Saved permission rules resolution drift → Phase 2 migrates resources to owning-root absolutes.
9. Lease/queue blind spot between overlapping sessions → Phase 5 union lease / durable claims.
10. Primary vs IDE workspace divergence confusion → ADE-only feature, explicit primary labels.

Evidence base: read-only audit of `db/mod.rs`, `projects.rs`, `agent/harness.rs`,
`agent/turn_claims.rs`, `agent/mailbox/*`, `agent/runs.rs`, `agent/worktree.rs`,
`agent/checkpoints.rs`, `agent/permissions.rs`, `agent/permission_store.rs`,
`agent/bots.rs`, `agent/kernel/ledger.rs`, `host.rs`, `agent_tools.rs`,
`router/*`, `memory/*`, `remote_servers.rs`, `supervision.rs`, frontend stores,
and the mobile composer.
