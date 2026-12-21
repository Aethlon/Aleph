//! HARU Source Control Management (SCM) backend engine.
//!
//! Provides multi-repository discovery & registry, background filesystem status
//! tracking, interactive commit-graph layout, structured diff/hunk staging,
//! centralized encrypted credentials, and provider-agnostic GitHub + Vanta Origin
//! pull request workflows.

pub mod commands;
pub mod credentials;
pub mod github_broker;
pub mod github_tools;
pub mod oauth_config;
pub mod ops;
pub mod providers;
pub mod registry;
pub mod types;
pub mod watcher;
