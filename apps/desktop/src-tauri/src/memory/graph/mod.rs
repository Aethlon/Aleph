//! Compatibility shim for the knowledge graph.
//!
//! # Deprecation
//!
//! Everything here moved to [`crate::vanta`]. The knowledge graph is now the
//! Vanta index: `ingest` fills it, [`crate::vanta::graph`] serves the four
//! bounded reads from it, and [`crate::vanta::digest`] renders the prompt block
//! from it. The `graphify` port that used to live here — its own extractor,
//! deduper, Louvain, Tarjan and SCC storage, and the four `graph_*` tables in
//! `haru.db` — is gone.
//!
//! This module exists for one reason: `src/lib.rs` registers
//! `memory::graph::commands::{graph_digest, graph_overview, graph_expand,
//! graph_search, graph_path}` and that file is owned by a different surface. Each
//! function below is a thin forwarder with the same name, the same arguments and
//! the same payload, so the registrations keep compiling and the frontend keeps
//! talking to the same `invoke` names. **Nothing new should import this path** —
//! call [`crate::vanta::commands`] directly.
//!
//! The `graph_*` tables are dropped by `db::schema` on the next connection, so a
//! project reclaims the space; the drop is best-effort and a failure only leaves
//! the rows in place.

pub mod commands;
