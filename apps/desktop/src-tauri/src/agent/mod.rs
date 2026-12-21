//! HARU agent harness — the Rust agentic loop (pi/opencode semantics port).
//!
//! Module layout (each file owned by a dedicated workstream):
//!   harness.rs    — session registry + steering + lifecycle (start/abort/get/list)
//!   run_loop.rs   — the turn engine (events, tool calls, guards, steering)
//!   action_tracker.rs - cross-position + alternating-pattern loop detection
//!   semantic_loops.rs - goal-level (embedding-based) loop detection
//!   prompt.rs     — system prompt builder (stable prefix + volatile context)
//!   guidance.rs   — runtime-owned per-turn guidance (investigate/edit/verify)
//!   kernel.rs     — workflow kernel: subtle stage markers + checkpoints
//!   compaction.rs — token-budget context compaction (pi/opencode port)
//!   permissions.rs— wildcard permission rules for tool execution
//!   permission_store.rs — persisted allow/deny rules (global DB) + app-handle registry
//!   revert.rs    — agent-edit snapshots and session revert
//!   context.rs    — harness context assembly (reuses swarm::context bundles)
//!   skills/       — SKILL.md loader, prompt injection, skill tool
//!   tools/        — (the shared tool executor lives in crate::swarm::tools)

pub mod acceptance;
pub mod action_tracker;
pub mod attachments;
pub mod bots;
pub mod browser_agent;
pub mod browser_inline;
pub mod browser_preview;
pub mod bug_hunter;
pub mod capabilities;
pub mod checkpoints;
pub mod cloud_runtime;
pub mod compaction;
pub mod complexity;
pub mod context;
pub mod crew_admin;
pub mod crew_audit;
pub mod crew_collab;
pub(crate) mod crew_local;
pub mod crew_memory;
pub mod crew_orchestrator;
pub mod crew_rooms;
pub mod crew_team;
pub mod design_mode;
pub mod dynamic_goal;
pub mod evo;
pub mod goals;
pub mod guidance;
pub mod harness;
pub mod harness_policy;
pub mod hub;
pub mod hub_store;
pub mod instructions;
pub mod kernel;
pub(crate) mod ledger_journal;
pub mod mailbox;
pub mod markers;
pub mod merge_proof;
pub mod permission_store;
pub mod permissions;
pub mod preview;
pub mod prompt;
pub mod reflection;
pub mod revert;
pub mod run_loop;
pub mod runs;
pub mod runtime_tasks;
pub mod semantic_loops;
pub mod simulation;
pub mod skills;
pub mod thread_cleanup;
pub mod todos;
pub mod turn_claims;
pub mod wake_gate;
pub mod workspace_roots;
pub mod worktree;
