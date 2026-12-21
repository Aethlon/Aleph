//! HARU's service layer over the VANTA crates.
//!
//! The six crates under `crates/vanta-*` are the engine: entity ids,
//! grammars and fingerprints, the delta engine, the sparse influence matrices
//! and the SQLite store, the memoized query compiler, and the world of agents,
//! claims, rules and events. They are deliberately free of host-application
//! concepts — no Tauri, no project registry, no prompt prose, no persistence of
//! the world at all.
//!
//! This module is the seam. It supplies the four things the engine deliberately
//! lacks, and nothing else:
//!
//! 1. **A project registry** — [`service::VantaRegistry`] owns one
//!    [`service::VantaService`] per project root, which is what gives every
//!    project its own world, its own store and its own revision line.
//! 2. **Agent policy** — [`service::Capability`], [`service::AgentLimits`],
//!    [`service::AgentProfile`] and [`service::HarnessLifecycle`]. VANTA's
//!    `AgentStatus` has four states and no notion of what an agent may do; the
//!    harness has twelve states and a full tool policy. Neither is the right
//!    answer for the other, so both live here and are translated in both
//!    directions.
//! 3. **World persistence** — [`schema`] creates the nine `vanta_*` world tables
//!    that `vanta_core::tables` declares and nothing creates, plus the three
//!    code-aware knowledge tables (`vanta_memories`, `vanta_memory_links`,
//!    `vanta_notes`), and
//!    [`service::VantaService::save_world`] /
//!    [`service::VantaService::load_world`] round-trip agents, tasks, claims,
//!    rules and the event log through them.
//! 4. **Prompt rendering** — [`context::render_package`] turns a
//!    `ContextPackage` (data) into the markdown block an agent reads (prose).
//!    `vanta-core` refuses to hold prompt text and this crate refuses to invent
//!    retrieval, so the boundary in both directions stays where it was put.
//!
//! ## The name collisions to keep in mind
//!
//! `vanta_core::Claim` and `vanta_world::Claim` are different types (the core one
//! is a package field, the world one is a stored reservation); so are
//! `vanta_core::Rule` and `vanta_world::Rule`, and `vanta_core::AgentState` and
//! `vanta_world::Agent`. Every import of them in this module is aliased
//! explicitly, and re-exported under unambiguous names:
//!
//! * [`context::CoreClaim`], [`context::CoreRule`], [`context::CoreAgentState`]
//! * [`service::WorldRule`], [`service::WorldClaim`], [`service::RuleKind`]
//! * [`service::RuleViolation`]
//!
//! ## The world as the harness's shared surface
//!
//! [`agentlink`] is what the harness talks to. Until it existed the world was
//! a complete engine with no callers: `register_agent` and `claim_path` were
//! reachable only from tests, so two agents writing one file had no way to find
//! out about each other. It now:
//!
//! * names an agent (`harness:<session>` for a session, `sub:<kind>:<parent>:<n>`
//!   for a sub-agent, so two delegates in one turn are two agents),
//! * registers it and moves it through [`service::HarnessLifecycle`] on **every**
//!   exit path — success, error, abort, panic and task cancellation all land in a
//!   terminal state, because an agent stuck `Running` poisons every later claim,
//! * records the files it holds and who contests them, and
//! * renders them through `world_board` and a per-turn awareness line.
//!
//! The claims here are **advisory**: `claim_path` records a contested claim
//! rather than refusing it, because a refused claim leaves the collision
//! existing and invisible. The exclusive, path-prefix, TTL'd *lock* that denies
//! a conflicting write is `crate::router::claims`, and the sub-agent tool path
//! now reaches it.
//!
//! ## Gaps this layer does not close
//!
//! * **No planner and no retrieval.** [`service::VantaService::build_context`]
//!   takes a name the caller already resolved and asks
//!   `Index::direct().candidates` for it. It does not decide *which* symbols
//!   matter, does not rank by anything but the compiler's own match-kind order,
//!   and has no semantic/embedding search — `MatchKind::Semantic` can be
//!   *recorded* but nothing here produces it.
//! * **The world is in-memory by default.** [`service::VantaService::in_memory`]
//!   loses everything on drop. Only [`service::VantaService::save_world`] makes
//!   it durable, and the caller has to call it — [`ingest::reindex_project`]
//!   does, and [`commands::vanta_shutdown`] does.
//! * **Capabilities are not enforced by VANTA.** They are checked here, advisory
//!   in exactly the way [`vanta_world`] is: a violation is a fact a coordinator
//!   acts on, not a call that gets refused.
//! * **The world owns no delta engine.** `VantaWorld::commit` appends events but
//!   does not advance its internal `DeltaEngine`, and exposes no `log_mut`, so
//!   the service keeps its own engine and drives both.
//!
//! ## What was unwired, and what these four modules do about it
//!
//! Until this layer was finished, the crates were complete and the index was
//! empty: `index_source`, `index_sources`, `commit_batch`, `rebuild`,
//! `save_world`, `load_world` and `save_events` all existed and had no production
//! caller, so every read answered "not found" while a parallel `memory/graph`
//! subsystem did the actual work. Four modules close that, and the old subsystem
//! is gone:
//!
//! * [`ingest`] — walks a project with the *indexer's* ignore rules and hands the
//!   bytes to `index_sources`. This is what makes the index non-empty. It runs
//!   after every indexer scan, at every harness session start, and on project
//!   open.
//! * [`graph`] — the four bounded reads the memory panel is built on. Same
//!   payload types, same hard caps, same `invoke` names; the communities, cycles
//!   and routes now come from `vanta_index` rather than from a second
//!   implementation of each.
//! * [`digest`] — the "subsystems + key entities" block every system prompt
//!   embeds, rendered to the byte-for-byte same text.
//! * [`commands`] — the Tauri surface for all three, plus `vanta_reindex`.
//!
//! ## Gaps these modules do not close
//!
//! * **Ingest is a full re-parse of what changed, and a re-read of what did
//!   not.** `Store::content_fingerprints` exposes the content hash each indexed
//!   path was written at, and `ingest` skips every path whose bytes hash to the
//!   recorded value (`vanta_index::store::is_stale`). The walk and the file reads
//!   still happen — the decision needs the bytes — so a warm re-index costs one
//!   read and one hash per file and no parsing. It is not free, and on a large
//!   tree the reads are the whole cost; see [`ingest::MAX_INGEST_PASSES`] for the
//!   other half.
//! * **Cross-file relationships take two passes.** A reference resolves against
//!   the direct index, which only learns a path once that file's batch has been
//!   written, so the first pass sees in-file references and the second sees all
//!   of them.
//! * **Relationships are symbol-to-symbol only.** `index_sources` turns calls,
//!   type uses and value reads into edges; a module's *imports* are recorded on
//!   the file row and are not edges. The graph panel therefore shows usage
//!   rather than import structure.
//! * **The parser reads six languages.** `.rs`, `.ts`/`.tsx`, `.js`/`.jsx`,
//!   `.py`, `.go`, `.c`/`.h` and `.cpp`. Everything else on the indexer's
//!   allowlist is counted in `IngestReport::skipped_unsupported` rather than
//!   indexed.
//!
//! ## Defects found in the engine crates while wiring this up
//!
//! Four were found here and all four are now **fixed in the crates themselves**,
//! with regression tests. They are recorded rather than deleted because each one
//! is invisible from the service layer: a caller cannot tell that half the files
//! failed to index, or that a restored task landed on the wrong row.
//!
//! 1. **FIXED — `vanta-index` could not store a `u64` fingerprint.**
//!    `FileFingerprint`'s two fields and `SymbolFingerprint`'s five are `u64`, and
//!    `Store::apply` bound them into `params![]` without narrowing, so rusqlite
//!    refused any value above `i64::MAX` with `ToSqlConversionFailure` — about
//!    half of all real hashes, so roughly every second file failed to index.
//!    Fixed by `narrow_u64`/`widen_u64` in `vanta-index/src/store.rs`, applied
//!    through `narrow_file`/`narrow_symbol` on write and `widen_u64` on every
//!    read. `narrow_for_store` in `service.rs` is now redundant and kept only
//!    because removing it is a separate change.
//! 2. **FIXED — `vanta-world` restored tasks onto the wrong rows.**
//!    `VantaWorld::restore` minted a fresh id per task via `World::create_task`
//!    and then applied each saved state to the id it had been *given*. Ids are
//!    never reused, so any database with a deleted task has gaps — and every
//!    state landed on the wrong row. Fixed with `World::restore_task`, which
//!    inserts under the id the snapshot carries and advances the id source past
//!    it. `restored_tasks`/`adopt_tasks` in `service.rs` are now redundant.
//! 3. **FIXED — `vanta-world` discarded every TTL'd claim.**
//!    `VantaWorld::seal` and `restore` compared claim expiry against
//!    `u64::MAX / 2`, which reports every TTL'd claim as expired: expiring
//!    reservations were omitted from every sealed package and dropped on every
//!    load, while appearing to have been filtered correctly. Fixed by making the
//!    clock explicit — `VantaWorld::seal_at(package, now_ms)`, plus
//!    `prune_expired_claims(now_ms)` so expiry is the caller's decision rather
//!    than a constant. `claim_path` in `service.rs` no longer has to hand the
//!    world `None` to work around it.
//!
//! One more was found here and is also **fixed**, and it is the reason this
//! layer could not create a graph for *any* repository:
//!
//! 4. **FIXED — `vanta-index` could not open a writable store at all.**
//!    `Store::open(path, false)` set WAL with `Connection::pragma_update`, which
//!    is `execute_batch`, and rusqlite's `extra_check` feature refuses a
//!    statement that returns rows with `ExecuteReturnedResults` — and
//!    `PRAGMA journal_mode = WAL` returns the new mode as a row. `extra_check`
//!    comes from `bundled-full`, which the `haru` crate requests, and cargo
//!    unifies features across the build graph, so *every* application build had
//!    it. `Connection::open` had already created the file, so each failure left a
//!    4096-byte `vanta.db` with no tables behind it: the store existed, was the
//!    right size for an empty database, and could never be written.
//!
//!    **An earlier note here claimed this was NOT a bug**, on the grounds that
//!    `Index::open(path, false)` is exercised by `vanta-index`'s own tests and
//!    they pass. They pass because building `vanta-index` alone pulls only
//!    `bundled` and therefore never enables `extra_check` — the tests were
//!    running against a different rusqlite than the one that ships. That claim
//!    was wrong and the workaround it left in place was unnecessary.
//!
//!    Fixed in `vanta-index/src/store.rs`: WAL goes through `query_row` (which
//!    reads the row `pragma_update` chokes on), the error is deliberately
//!    swallowed because the mode is persistent in the file header and a lost
//!    race costs nothing, and `vanta-index`'s own `rusqlite` dependency now asks
//!    for `bundled-full` so its tests cannot drift from the application's
//!    feature set again. `Index::apply` was also made an incremental fold; it
//!    used to `rebuild` per batch, which made indexing a repository quadratic.
//!
//! ## Retraction: a deleted file is removed, and so is a deleted symbol
//!
//! **A whole-file deletion leaves nothing behind.** The indexer's watcher
//! observes the deletion — it is the same debounced callback that already handles
//! create and change — and hands the absolute path to [`pipeline::retract`],
//! which turns it into the repository-relative spelling the store keys files by
//! and calls [`service::VantaService::remove_path`]. That retires the file row
//! (and with it the symbols, by the schema's `ON DELETE CASCADE`), every edge
//! with one of those symbols at *either* end
//! ([`vanta_index::Store::removal_scope`]), the service's own metadata mirrors,
//! every memoised context that depended on the file or on any of its symbols,
//! and the project's cached whole-graph snapshot.
//!
//! The edges are the part that was previously impossible and the part that
//! mattered. `vanta_edges` has no foreign key, so nothing cascaded them: a
//! deleted file's symbols left every "who depends on this" walk terminating at
//! declarations the store no longer held. Dependency analysis and impact
//! analysis were reporting on code that was not there.
//!
//! **A symbol deleted from a file that still exists is now retracted too.** The
//! open question this module used to record — what happens to an edge whose
//! endpoint is retracted — is answered, and answered in the only way that keeps
//! the index meaning what it says:
//!
//! * [`vanta_index::StoreBatch`] gained `removed_symbols`, and
//!   [`vanta_index::Store::reindex_scope`] is the query that produces a re-index's
//!   whole retirement list in one place: the declarations the file no longer makes,
//!   the edges the **file itself sources** (which the new parse re-derives, and an
//!   out-edge it no longer produces has to be deleted or it lives forever), and
//!   the edges **other files** source into a declaration that is leaving.
//! * An edge from an untouched file *into* a **kept** declaration is left alone.
//!   It is still a true statement about a file that did not change, and deleting
//!   it would make a sibling's dependencies evaporate because someone edited an
//!   unrelated file.
//! * [`service::VantaService::reindex_source`] writes the retirement and the new
//!   rows in **one** [`vanta_index::StoreBatch`], so there is no instant at which
//!   the file is half re-indexed and a reader could be handed a dangling edge.
//!
//! The gap was real and measurable: after re-indexing one file without a symbol,
//! the store still listed it. `crates/vanta-lab/examples/retracted_symbol_probe.rs`
//! still demonstrates it against a real project, and now demonstrates its
//! absence.
//!
//! ## What the pipeline adds on top
//!
//! [`pipeline`] is the seam that made all of this reachable. Before it, a cold
//! start had to do everything before the app was useful, a single changed node
//! risked redoing all of it, and the graph was recomputed from the whole index on
//! the first read of every session with nothing written anywhere. Now:
//!
//! * **Three stages** — index, symbols, graph — each with a durable completion
//!   record in `haru_pipeline_stages`, and each with a *different* thing its
//!   completion is a claim about (the tree digest, the tree digest, the index
//!   shape). A restart resumes; a `running` row is never trusted.
//! * **Graph construction is a background stage** whose output is persisted to
//!   `haru_graph_snapshots` as a [`graph::SnapshotRecord`], so a restart hydrates
//!   rather than re-running Louvain and Tarjan. The derivation itself runs with
//!   **no lock held** — the inputs are copied out under the service lock and the
//!   whole-index passes run on the copy, which is the difference between one slow
//!   read and a lock every other read queues behind.
//! * **A changed file is an incremental update**, not a re-walk:
//!   [`pipeline::apply_file_change`] parses one file and writes one transaction.
//! * **Progress is published** as `indexing-stage`, additive to the existing
//!   `indexing-progress` / `indexing-done` / `indexing-error` family.
//!
//! ## What the pipeline does not fix
//!
//! * **The index stage's own resumption is the indexer's, not the ledger's.** A
//!   `complete` row at the current tree digest says a scan ran; deciding whether
//!   the tree has *moved* still needs a walk, which is what the indexer's
//!   size-and-mtime check does. The ledger records the scan; it does not replace
//!   the scan's own skip logic.
//! * **A deletion made while HARU was closed is not retracted on the next
//!   ingest.** [`ingest`] walks the tree and upserts what it finds; it does not
//!   diff the store against the walk. Doing so means deciding what "present"
//!   means for a file that grew past the indexer's size ceiling or lost its
//!   grammar — currently neither happens, since an extension cannot change — and
//!   that decision belongs with the same edge policy as above.

pub mod agentlink;
pub mod blast;
pub mod commands;
pub mod context;
pub mod digest;
pub mod graph;
pub mod graph_notes;
pub mod impact;
pub mod ingest;
pub mod memory;
pub mod notes;
pub mod pipeline;
pub mod relevance;
pub mod retrieval_feedback;
pub mod schema;
pub mod service;
pub mod test_mapping;
pub mod universe;
// The inspector window's read surface. Separate from `commands` because it
// answers "show me how it works" rather than "is it working" — the shape of the
// index, the Merkle tree, raw edges — and a debug surface should not drag the
// commands the harness depends on into its own scope.
pub mod viewer;

// The harness-facing seam. Only what production code calls is re-exported here;
// `set_lifecycle`, `release_all` and `sub_agent_capabilities` stay reachable as
// `agentlink::*` rather than being promoted into the crate root for callers that
// do not exist yet.
pub use agentlink::{
    claim, harness_agent_id, harness_profile, prune_finished, render_awareness, render_board,
    sub_agent_id, sub_agent_profile, ClaimNote, RunGuard, Shared,
};
pub use blast::{
    blast, blast_for, class_name, class_names, parse_class, resolve_seeds, AffectedFile,
    AffectedSymbol, AffectedSymbolLite, BlastRadius, CaveatEdge, Reach,
};
pub use commands::{IndexView, WorldView};
pub use context::{
    approx_render_tokens, empty_package, render_package, render_package_bounded, PackageClaim,
    PackageRule, RenderBudget, RenderedPackage,
};
pub use digest::{digest_text, render_digest_text, CommunityDigest, GraphDigest};
pub use graph::{
    file_adjacency, symbols, AdjacencyCell, AdjacencyMatrix, FileMatrix, GraphEdge, GraphGroup,
    GraphJson, GraphNode, HotspotRow, RecordCommunity, Snapshot, SnapshotRecord, SymbolRow,
};
pub use ingest::{ingest_into, ingest_shared, reindex_project, retract_path, IngestReport};
pub use pipeline::{FileOutcome, PipelineReport, Stage, StageEvent, StageRecord, StageStatus};
pub use service::{
    classify_tool, AgentLimits, AgentProfile, AgentUsage, Capability, ClaimConflict, ClaimOutcome,
    CommitOutcome, ContextRequest, HarnessLifecycle, IndexedFile, LimitBreach, TaskRecord,
    ToolDecision, ToolEffect, VantaRegistry, VantaService,
};
pub use vanta_world::{Agent as WorldAgent, RuleKind, RuleViolation, TaskState};
