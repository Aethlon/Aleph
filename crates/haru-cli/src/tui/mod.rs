//! The interactive terminal window (`haru` with no prompt).
//!
//! Stack: **ratatui** on the crossterm backend already used by the CLI. The
//! Rust OpenTUI binding was evaluated first (it has textarea/scrollbox/
//! markdown/diff widgets), but on this repo's `x86_64-pc-windows-gnu` target it
//! always links a shared `opentui.dll` that the single-exe release does not
//! ship, it is pre-1.0 (0.9.x) with a renamed crate history, and it needs a
//! downloaded Zig-built native archive per platform. ratatui is pure Rust,
//! works with the existing crossterm 0.27, and renders headlessly through
//! `TestBackend` for the snapshot tests.
//!
//! Layout:
//! * `ansi`       ANSI SGR → ratatui spans (the `ui` renderers are reused)
//! * `editor`     multiline prompt + history
//! * `completion` slash-command/path completion
//! * `app`        pure state machine (messages, phases, keys → actions)
//! * `render`     ratatui drawing + snapshot helpers
//! * `run`        terminal lifecycle, event loop, backend driving, commands
//! * `demo`       scripted stream for `haru --demo`

pub mod ansi;
pub mod app;
pub mod completion;
pub mod demo;
pub mod editor;
pub mod render;
pub mod run;

pub use run::{demo, run, supported_from_env};
