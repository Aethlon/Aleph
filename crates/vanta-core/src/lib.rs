//! VANTA shared vocabulary.
//!
//! This crate holds the types every other VANTA crate codes against: entity
//! ids, the channel taxonomy, fingerprints and change classes, the `ContextPackage`
//! shape, and the resource policies. It deliberately depends on nothing but
//! `serde`.
//!
//! Two things are *not* here, and both are load-bearing:
//!
//! * **No SQLite.** The store is authoritative, but the store is not the
//!   vocabulary. Keeping `rusqlite` out of this crate is what lets the index and
//!   query layers be exercised in memory.
//! * **No prompt prose.** `ContextPackage` is data. Turning it into words is
//!   HARU's `PromptRenderer`, so a wording change can never regress the engine
//!   and the engine can never smuggle instructions into an agent's context.
//!
//! The layering, enforced by the workspace's dependency graph:
//!
//! ```text
//! vanta-core
//!   +- vanta-parser       grammars, Semantic IR, fingerprints
//!   +- vanta-incremental  merkle, batching, delta engine
//!   |    +- vanta-index     sparse influence matrices, store
//!   |         +- vanta-query    memoized queries, cutoff
//!   |              +- vanta-world   agents, claims, rules, events
//! ```

pub mod activity;
pub mod budget;
pub mod change;
pub mod channel;
pub mod context;
pub mod dirclass;
pub mod edge;
pub mod entity;
pub mod error;
pub mod fingerprint;
pub mod id;
pub mod revision;

pub use activity::{ActivityScore, Tier};
pub use budget::{Budget, Pressure, Residency, Resolver};
pub use change::ChangeClass;
pub use channel::{Channel, CHANNEL_COUNT};
pub use context::{
    AgentState, CacheOutcome, Change, Claim, ContextPackage, FileContext, MatchKind, PackageLimits,
    PackageTrace, Relationships, Rule, SymbolMatch,
};
pub use dirclass::{classify, classify_exact, classify_file, Depth, DirClass};
pub use edge::{Edge, EdgeSet, Evidence, DEFAULT_CONFIDENCE_FLOOR};
pub use entity::{EntityKind, FileEntity, SymbolEntity, SymbolKind};
pub use error::{Result, VantaError};
pub use fingerprint::{classify_symbol, FileFingerprint, Level, SymbolFingerprint};
pub use id::{EntityAllocator, EntityId, ShardId, ShardRouter, SingleShardRouter};
pub use revision::{Domain, EpochSnapshot, EpochTable, Revision};

/// Schema version for the tables this build creates.
///
/// Bumped when a table's shape changes in a way an older build cannot read.
/// A store written by a *newer* build is rejected rather than reinterpreted:
/// silently accepting a future schema is how a downgrade corrupts data.
pub const SCHEMA_VERSION: u32 = 1;

/// Table names, in one place so a rename cannot half-apply.
pub mod tables {
    pub const META: &str = "vanta_meta";
    pub const GRAMMARS: &str = "vanta_grammars";
    pub const FILES: &str = "vanta_files";
    pub const SYMBOLS: &str = "vanta_symbols";
    pub const FINGERPRINTS: &str = "vanta_fingerprints";
    pub const EDGES: &str = "vanta_edges";
    pub const CHANNELS: &str = "vanta_channels";
    pub const REVISIONS: &str = "vanta_revisions";
    pub const CHANGES: &str = "vanta_changes";
    pub const QUERIES: &str = "vanta_queries";
    pub const QUERY_DEPS: &str = "vanta_query_deps";
    pub const AGENTS: &str = "vanta_agents";
    pub const TASKS: &str = "vanta_tasks";
    pub const CLAIMS: &str = "vanta_claims";
    pub const RULES: &str = "vanta_rules";
    pub const EVENTS: &str = "vanta_events";
    pub const ACTIVITY: &str = "vanta_activity";
    pub const DOMAINS: &str = "vanta_domains";

    /// Every table, for migration iteration.
    pub const ALL: &[&str] = &[
        META,
        GRAMMARS,
        FILES,
        SYMBOLS,
        FINGERPRINTS,
        EDGES,
        CHANNELS,
        REVISIONS,
        CHANGES,
        QUERIES,
        QUERY_DEPS,
        AGENTS,
        TASKS,
        CLAIMS,
        RULES,
        EVENTS,
        ACTIVITY,
        DOMAINS,
    ];
}
