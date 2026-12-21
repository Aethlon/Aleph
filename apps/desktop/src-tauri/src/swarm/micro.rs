//! Lightweight micro profile for explicitly marked supervised pure tasks.
//!
//! Ordinary `research`, `read` and `plan` tasks keep their full existing
//! context, tools and budgets. The micro profile applies only to explicit
//! opt-in kinds:
//!
//! - **prompt-only** `micro` / `pure`: no tools, no memory, no repo context —
//!   for simple prompt-only counts and direct answers;
//! - **marked read-only** kinds such as `research:micro`, `read:pure`,
//!   `micro-research` or `pure-plan`: compact read-only context and the pure
//!   read-only tool allowlist.
//!
//! Editing, verification, PR/bug review, memory writes and unknown kinds keep
//! their existing behaviour unchanged.

use crate::agent::kernel::tools::is_mutating_tool;

/// Tools a micro (pure) task may ever be offered.
///
/// This is an explicit allowlist, not "everything that is not a write": a new
/// mutating or opaque tool must not silently become available to pure tasks.
/// Every entry is a workspace-scoped read or a read-only index/world query.
pub const PURE_READ_TOOLS: &[&str] = &[
    "view_file",
    "view_file_range",
    "read_lines",
    "batch_read",
    "list_dir",
    "grep_search",
    "rg_search",
    "find_files",
    "check_diagnostics",
    "lsp_definition",
    "lsp_references",
    "lsp_hover",
    "lsp_document_symbols",
    "memory_search",
    "memory_graph",
    "graph_search",
    "dependencies",
    "git_status",
    "git_diff",
    "world_board",
];

/// The micro execution profile.
///
/// All limits are caps: a caller may request a smaller turn/timeout budget and
/// the runner honours the smaller value, but a caller cannot lift a micro task
/// above these limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MicroProfile {
    /// Base kind whose tool schema catalogue is filtered by [`Self::allows_tool`].
    pub schema_kind: &'static str,
    /// Prompt-only profile (`micro` / `pure`): no tools, memory or repo context.
    pub prompt_only: bool,
    /// Maximum provider turns for a micro run.
    pub max_turns: u64,
    /// Maximum wall-clock budget in milliseconds (paused time excluded).
    pub timeout_ms: u64,
    /// Token budget for the rendered context sections.
    pub max_section_tokens: usize,
    /// Maximum characters of rendered context admitted into the prompt.
    pub max_context_chars: usize,
    /// Maximum target files considered while building context.
    pub max_target_files: usize,
    /// Maximum characters of project instructions included.
    pub max_instructions_chars: usize,
    /// Maximum memory excerpts included.
    pub max_memory_excerpts: usize,
    /// Maximum memory search queries issued.
    pub max_memory_queries: usize,
    /// Maximum target-file summaries included.
    pub max_file_summaries: usize,
    /// Maximum characters per target-file summary.
    pub max_file_summary_chars: usize,
    /// Maximum key files rendered from a cached repo snapshot.
    pub max_snapshot_files: usize,
    /// Maximum characters of code evidence included.
    pub max_evidence_chars: usize,
    /// Whether to query the knowledge graph (disabled for lightweight startup).
    pub include_graph: bool,
    /// Whether to query the living code index (disabled for lightweight startup).
    pub include_code_evidence: bool,
}

impl MicroProfile {
    /// Default marked-micro limits. Deliberately small but still enough for a
    /// read-only research/read task with a few tool turns.
    pub const DEFAULT: Self = Self {
        schema_kind: "read",
        prompt_only: false,
        max_turns: 8,
        timeout_ms: 120_000,
        max_section_tokens: 1_600,
        max_context_chars: 12_000,
        max_target_files: 8,
        max_instructions_chars: 4 * 1024,
        max_memory_excerpts: 3,
        max_memory_queries: 2,
        max_file_summaries: 3,
        max_file_summary_chars: 900,
        max_snapshot_files: 6,
        max_evidence_chars: 1_200,
        include_graph: false,
        include_code_evidence: false,
    };

    /// Explicit prompt-only micro limits (`micro` / `pure`): no tools, memory
    /// or repo context, for simple prompt-only counts and direct answers.
    pub const PROMPT_ONLY: Self = Self {
        schema_kind: "read",
        prompt_only: true,
        max_turns: 2,
        timeout_ms: 30_000,
        max_section_tokens: 400,
        max_context_chars: 2_000,
        max_target_files: 0,
        max_instructions_chars: 0,
        max_memory_excerpts: 0,
        max_memory_queries: 0,
        max_file_summaries: 0,
        max_file_summary_chars: 0,
        max_snapshot_files: 0,
        max_evidence_chars: 0,
        include_graph: false,
        include_code_evidence: false,
    };

    /// The profile for a task kind, or `None` when the kind is not explicitly
    /// micro/pure/marked (ordinary `research`/`read`/`plan`, editing,
    /// verification, PR/bug review, memory writes and unknown kinds keep their
    /// existing full profile).
    ///
    /// Accepted explicit kinds:
    /// - `micro` / `pure`: prompt-only (no tools, memory or repo context);
    /// - marked read-only kinds: `research:micro`, `read:pure`, `micro-read`,
    ///   `pure-plan`, `micro:research`, `plan:pure`, etc.
    pub fn for_kind(kind: &str) -> Option<Self> {
        let normalized = kind.trim().to_ascii_lowercase();
        if normalized == "micro" || normalized == "pure" {
            return Some(Self::PROMPT_ONLY);
        }
        let base = marked_base_kind(&normalized)?;
        Some(Self {
            schema_kind: base,
            ..Self::DEFAULT
        })
    }

    /// All micro kinds are explicit now; kept as a compatibility alias for
    /// callers that used to distinguish shared context paths.
    pub fn explicit_for_kind(kind: &str) -> Option<Self> {
        Self::for_kind(kind)
    }

    /// Whether this profile may offer `name` to the model.
    pub fn allows_tool(&self, name: &str) -> bool {
        !self.prompt_only && PURE_READ_TOOLS.contains(&name) && !is_mutating_tool(name)
    }

    /// Filter a schema list down to the pure read-only allowlist.
    pub fn filter_schemas(&self, schemas: Vec<serde_json::Value>) -> Vec<serde_json::Value> {
        schemas
            .into_iter()
            .filter(|schema| {
                schema
                    .get("name")
                    .and_then(|name| name.as_str())
                    .is_some_and(|name| self.allows_tool(name))
            })
            .collect()
    }

    /// True when a rendered context string exceeds the profile's character cap.
    pub fn context_exceeds_budget(&self, context: &str) -> bool {
        context.chars().count() > self.max_context_chars
    }
}

/// Resolve the base of a *marked* kind. A marker is mandatory: ordinary
/// `research`/`read`/`plan` return `None` and keep their full existing profile.
fn marked_base_kind(normalized: &str) -> Option<&'static str> {
    let mut base = normalized;
    let mut marked = false;
    for marker in ["micro:", "pure:"] {
        if let Some(rest) = base.strip_prefix(marker) {
            base = rest;
            marked = true;
            break;
        }
    }
    if !marked {
        for marker in [":micro", ":pure", "-micro", "-pure"] {
            if let Some(rest) = base.strip_suffix(marker) {
                base = rest;
                marked = true;
                break;
            }
        }
    }
    if !marked {
        for marker in ["micro-", "pure-"] {
            if let Some(rest) = base.strip_prefix(marker) {
                base = rest;
                marked = true;
                break;
            }
        }
    }
    if !marked {
        return None;
    }
    match base {
        "read" | "plan" => Some("read"),
        "research" => Some("research"),
        _ => None,
    }
}

/// The tool schemas a sub-agent of `kind` may be offered.
///
/// Non-micro kinds keep the exact catalogue from `llm::sub_agent_tool_schemas`.
/// Prompt-only `micro`/`pure` get no tools; marked read-only kinds are mapped to
/// a read/research base and filtered by the pure allowlist.
pub fn schemas_for_kind(kind: &str) -> Vec<serde_json::Value> {
    match MicroProfile::for_kind(kind) {
        Some(profile) => {
            let schemas = super::llm::sub_agent_tool_schemas(profile.schema_kind);
            profile.filter_schemas(schemas)
        }
        None => super::llm::sub_agent_tool_schemas(kind),
    }
}

/// Effective `(max_turns, timeout_ms)` for a run.
///
/// Micro profiles cap both values. A smaller caller request still wins; a
/// larger request is clamped down to the micro limit.
pub fn resolve_budget(
    profile: Option<&MicroProfile>,
    requested_max_turns: Option<u64>,
    requested_timeout_ms: Option<u64>,
) -> (u64, u64) {
    match profile {
        Some(profile) => {
            let turns = requested_max_turns
                .unwrap_or(profile.max_turns)
                .min(profile.max_turns)
                .max(1);
            let timeout = requested_timeout_ms
                .unwrap_or(profile.timeout_ms)
                .min(profile.timeout_ms)
                .max(1);
            (turns, timeout)
        }
        None => (
            requested_max_turns.unwrap_or(20).max(1),
            requested_timeout_ms.unwrap_or(180_000).max(1),
        ),
    }
}

/// True when `kind` is a pure/micro task kind.
pub fn is_pure_kind(kind: &str) -> bool {
    MicroProfile::for_kind(kind).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema(name: &str) -> serde_json::Value {
        serde_json::json!({ "name": name, "description": "test", "input_schema": {} })
    }

    #[test]
    fn maps_only_explicit_and_marked_kinds_and_keeps_bare_read_kinds_full() {
        for kind in [
            "micro",
            "pure",
            "research:micro",
            "read:pure",
            "micro-read",
            "pure-research",
            "pure:plan",
            " RESEARCH:MICRO ",
        ] {
            assert!(is_pure_kind(kind), "{kind} should be a micro kind");
        }
        for kind in [
            "research",
            "read",
            "plan",
            "edit",
            "create",
            "verify",
            "pr",
            "bug",
            "knowledge",
            "unknown",
            "",
        ] {
            assert!(
                MicroProfile::for_kind(kind).is_none(),
                "{kind} must keep its existing full profile"
            );
        }
        let micro = MicroProfile::for_kind("micro").unwrap();
        assert!(micro.prompt_only);
        assert_eq!(micro.max_turns, 2);
        assert_eq!(micro.timeout_ms, 30_000);
        assert_eq!(micro.max_memory_excerpts, 0);
        assert_eq!(micro.max_snapshot_files, 0);

        let pure = MicroProfile::for_kind("pure").unwrap();
        assert!(pure.prompt_only);

        let marked = MicroProfile::for_kind("research:micro").unwrap();
        assert!(!marked.prompt_only);
        assert_eq!(marked.schema_kind, "research");
        assert_eq!(marked.max_turns, MicroProfile::DEFAULT.max_turns);
        assert_eq!(marked.timeout_ms, MicroProfile::DEFAULT.timeout_ms);

        assert_eq!(
            MicroProfile::for_kind("pure-read").unwrap().schema_kind,
            "read"
        );
        assert_eq!(
            MicroProfile::for_kind("micro:research")
                .unwrap()
                .schema_kind,
            "research"
        );
        assert_eq!(
            MicroProfile::for_kind("pure:plan").unwrap().schema_kind,
            "read"
        );
    }

    #[test]
    fn explicit_micro_and_pure_are_prompt_only_with_no_tools() {
        for kind in ["micro", "pure"] {
            let profile = MicroProfile::for_kind(kind).unwrap();
            assert!(profile.prompt_only, "{kind} must be prompt-only");
            for denied in ["view_file", "grep_search", "world_board", "git_diff"] {
                assert!(
                    !profile.allows_tool(denied),
                    "{kind} must not allow {denied}"
                );
            }
            assert!(
                profile
                    .filter_schemas(vec![schema("view_file"), schema("grep_search")])
                    .is_empty(),
                "{kind} must offer no schemas"
            );
            assert!(
                schemas_for_kind(kind).is_empty(),
                "{kind} must expose no tools"
            );
        }
    }

    #[test]
    fn marked_micro_tool_allowlist_is_read_only_and_excludes_mutators_and_delegation() {
        let profile = MicroProfile::for_kind("micro-read").unwrap();
        for allowed in ["view_file", "grep_search", "world_board", "git_diff"] {
            assert!(profile.allows_tool(allowed), "{allowed} should be allowed");
        }
        for denied in [
            "write_to_file",
            "edit_file",
            "apply_patch",
            "run_command",
            "save_memory_item",
            "delegate",
            "delegate_task",
            "code_mode",
            "cancel_background",
            "unknown_tool",
        ] {
            assert!(!profile.allows_tool(denied), "{denied} must be denied");
        }
    }

    #[test]
    fn filter_schemas_keeps_only_pure_tools_for_marked_kinds() {
        let profile = MicroProfile::for_kind("read:pure").unwrap();
        let filtered = profile.filter_schemas(vec![
            schema("view_file"),
            schema("run_command"),
            schema("write_to_file"),
            schema("grep_search"),
            schema("save_memory_item"),
        ]);
        let names: Vec<&str> = filtered
            .iter()
            .filter_map(|s| s.get("name").and_then(|n| n.as_str()))
            .collect();
        assert_eq!(names, vec!["view_file", "grep_search"]);
    }

    #[test]
    fn marked_micro_schema_catalogue_is_never_the_editing_fallback() {
        let schemas = schemas_for_kind("micro-read");
        let names: Vec<&str> = schemas
            .iter()
            .filter_map(|s| s.get("name").and_then(|n| n.as_str()))
            .collect();
        assert!(names.contains(&"view_file"), "{names:?}");
        assert!(names.contains(&"grep_search"), "{names:?}");
        assert!(!names.contains(&"write_to_file"), "{names:?}");
        assert!(!names.contains(&"apply_patch"), "{names:?}");
        assert!(!names.contains(&"run_command"), "{names:?}");
        assert!(!names.contains(&"save_memory_item"), "{names:?}");
        let profile = MicroProfile::for_kind("micro-read").unwrap();
        assert!(names.iter().all(|name| profile.allows_tool(name)));
    }

    #[test]
    fn ordinary_read_kinds_keep_their_existing_schema_lookup() {
        for kind in ["edit", "research", "read", "plan"] {
            assert!(MicroProfile::for_kind(kind).is_none(), "{kind}");
        }
        let edit = schemas_for_kind("edit");
        let names: Vec<&str> = edit
            .iter()
            .filter_map(|s| s.get("name").and_then(|n| n.as_str()))
            .collect();
        assert!(names.contains(&"write_to_file"));
        assert_eq!(edit, crate::swarm::llm::sub_agent_tool_schemas("edit"));
        assert!(!schemas_for_kind("research").is_empty());
    }

    #[test]
    fn resolve_budget_caps_only_explicit_micro_and_leaves_ordinary_kinds_alone() {
        let marked = MicroProfile::for_kind("research:micro").unwrap();
        let (turns, timeout) = resolve_budget(Some(&marked), Some(24), Some(900_000));
        assert_eq!(turns, marked.max_turns);
        assert_eq!(timeout, marked.timeout_ms);

        let prompt_only = MicroProfile::for_kind("micro").unwrap();
        let (turns, timeout) = resolve_budget(Some(&prompt_only), Some(24), Some(900_000));
        assert_eq!((turns, timeout), (2, 30_000));

        let (turns, timeout) = resolve_budget(Some(&marked), Some(2), Some(5_000));
        assert_eq!((turns, timeout), (2, 5_000));

        let (turns, timeout) = resolve_budget(None, Some(24), Some(900_000));
        assert_eq!((turns, timeout), (24, 900_000));
        let (turns, timeout) = resolve_budget(None, None, None);
        assert_eq!((turns, timeout), (20, 180_000));
    }

    #[test]
    fn context_budget_helper_counts_chars_not_bytes() {
        let profile = MicroProfile::for_kind("read:pure").unwrap();
        let text = "x".repeat(profile.max_context_chars);
        assert!(!profile.context_exceeds_budget(&text));
        let over = "x".repeat(profile.max_context_chars + 1);
        assert!(profile.context_exceeds_budget(&over));
    }
}
