//! Sub-agent context bundle — the "understanding the repo" slice handed to a
//! sub-agent before it starts. Built from the cached repo snapshot + project
//! memory, so sub-agents never re-explore the tree (context built once,
//! stored in memory, reused).

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;
use tauri::AppHandle;

use super::micro::MicroProfile;

/// Bounds for a context build. Standard tasks keep the original limits; pure
/// micro tasks use the lighter limits derived from [`MicroProfile`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextLimits {
    pub max_section_tokens: usize,
    pub max_context_chars: usize,
    pub max_instructions_chars: usize,
    pub max_memory_excerpts: usize,
    pub max_memory_queries: usize,
    pub max_file_summaries: usize,
    pub max_file_summary_chars: usize,
    pub max_file_summary_lines: usize,
    pub max_snapshot_files: usize,
    pub max_graph_nodes: usize,
    pub max_graph_edges: usize,
    pub max_evidence_chars: usize,
    pub include_graph: bool,
    pub include_code_evidence: bool,
    /// Micro tasks use the persisted snapshot if present instead of triggering
    /// a synchronous repo snapshot rebuild during startup.
    pub cached_snapshot_only: bool,
}

impl ContextLimits {
    pub fn standard(max_section_tokens: usize) -> Self {
        Self {
            max_section_tokens,
            max_context_chars: 48_000,
            max_instructions_chars: 12 * 1024,
            max_memory_excerpts: 6,
            max_memory_queries: 4,
            max_file_summaries: 5,
            max_file_summary_chars: 1_600,
            max_file_summary_lines: 80,
            max_snapshot_files: 10,
            max_graph_nodes: 20,
            max_graph_edges: 25,
            max_evidence_chars: 2_400,
            include_graph: true,
            include_code_evidence: true,
            cached_snapshot_only: false,
        }
    }

    pub fn for_micro(profile: &MicroProfile, max_section_tokens: usize) -> Self {
        Self {
            max_section_tokens,
            max_context_chars: profile.max_context_chars,
            max_instructions_chars: profile.max_instructions_chars,
            max_memory_excerpts: profile.max_memory_excerpts,
            max_memory_queries: profile.max_memory_queries.max(1),
            max_file_summaries: profile.max_file_summaries,
            max_file_summary_chars: profile.max_file_summary_chars,
            max_file_summary_lines: 40,
            max_snapshot_files: profile.max_snapshot_files,
            max_graph_nodes: 0,
            max_graph_edges: 0,
            max_evidence_chars: profile.max_evidence_chars,
            include_graph: profile.include_graph,
            include_code_evidence: profile.include_code_evidence,
            cached_snapshot_only: true,
        }
    }

    pub fn for_kind(kind: &str, max_section_tokens: usize) -> Self {
        let requested =
            max_section_tokens.clamp(MIN_CONTEXT_SECTION_TOKENS, MAX_CONTEXT_SECTION_TOKENS);
        match MicroProfile::for_kind(kind) {
            Some(profile) => {
                let budget = requested
                    .min(profile.max_section_tokens)
                    .max(MIN_CONTEXT_SECTION_TOKENS);
                Self::for_micro(&profile, budget)
            }
            None => Self::standard(requested),
        }
    }
}

/// Lower bound for a section token budget (keeps a clipped context non-empty).
pub const MIN_CONTEXT_SECTION_TOKENS: usize = 128;
/// Upper bound for a section token budget (a caller cannot admit an unbounded
/// context into a sub-agent prompt).
pub const MAX_CONTEXT_SECTION_TOKENS: usize = 8_000;
/// Hard wall-clock bound on one context build. The permit is released when the
/// future is dropped on timeout.
pub const MAX_CONTEXT_BUILD_MS: u64 = 60_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubAgentContextBundle {
    pub sub_agent_id: String,
    pub kind: String,
    pub goal_description: String,
    pub target_files: Vec<String>,
    pub project_instructions: Vec<String>,
    pub repo_snapshot_text: String,
    pub memory_excerpts: Vec<String>,
    pub graph_excerpt: String,
    #[serde(default)]
    pub code_evidence: Vec<String>,
    pub file_summaries: Vec<String>,
    pub provenance: Vec<String>,
    pub built_at_ms: u64,
    /// Token budget for the rendered context sections (repo snapshot,
    /// instructions, memory, graph, code evidence, file summaries). Applied
    /// in `to_prompt_block`; higher-priority sections are kept first.
    #[serde(default)]
    pub max_section_tokens: usize,
    /// Character cap for the rendered prompt block (0 = unlimited for legacy
    /// persisted bundles).
    #[serde(default)]
    pub max_context_chars: usize,
}

impl SubAgentContextBundle {
    pub fn to_prompt_block(&self) -> String {
        let mut parts: Vec<(u8, String)> = Vec::new();

        if !self.repo_snapshot_text.is_empty() {
            parts.push((90, format!("## Repo Snapshot\n{}", self.repo_snapshot_text)));
        }

        if !self.project_instructions.is_empty() {
            parts.push((
                100,
                format!(
                    "## Project Instructions\n{}",
                    self.project_instructions.join("\n\n")
                ),
            ));
        }

        if !self.memory_excerpts.is_empty() {
            parts.push((
                40,
                format!("## Project Memory\n{}", self.memory_excerpts.join("\n")),
            ));
        }

        if !self.graph_excerpt.is_empty() {
            parts.push((
                60,
                format!("## Knowledge Graph (related)\n{}", self.graph_excerpt),
            ));
        }

        if !self.code_evidence.is_empty() {
            parts.push((
                70,
                format!("## Relevant Code\n{}", self.code_evidence.join("\n")),
            ));
        }

        if !self.file_summaries.is_empty() {
            parts.push((
                85,
                format!(
                    "## Target File Context\n{}",
                    self.file_summaries.join("\n\n")
                ),
            ));
        }

        let joined = crate::agent::compaction::fit_parts_to_budget(parts, self.max_section_tokens)
            .into_iter()
            .map(|(_, text)| text)
            .collect::<Vec<_>>()
            .join("\n\n");
        if self.max_context_chars == 0 {
            joined
        } else {
            let count = joined.chars().count();
            if count <= self.max_context_chars {
                joined
            } else {
                let mut clipped: String = joined.chars().take(self.max_context_chars).collect();
                clipped.push_str("\n...[context truncated]");
                clipped
            }
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        let cut = s.floor_char_boundary(max);
        format!("{}...[truncated]", &s[..cut])
    }
}

fn is_text_extension(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "py"
            | "go"
            | "c"
            | "cpp"
            | "h"
            | "hpp"
            | "java"
            | "kt"
            | "swift"
            | "rb"
            | "php"
            | "sh"
            | "bat"
            | "ps1"
            | "toml"
            | "json"
            | "yaml"
            | "yml"
            | "md"
            | "txt"
            | "html"
            | "css"
            | "scss"
            | "vue"
            | "svelte"
            | "sql"
            | "xml"
            | "ini"
            | "cfg"
            | "env"
            | "lock"
            | "mjs"
            | "cjs"
            | "astro"
            | "dart"
    )
}

/// Build a context bundle for a sub-agent from the cached repo snapshot and
/// project memory. No heavy re-reading: everything comes from persisted state.
pub async fn build_sub_agent_context(
    app_handle: &AppHandle,
    dir: &str,
    sub_agent_id: &str,
    kind: &str,
    goal: &str,
    target_files: &[String],
) -> Result<SubAgentContextBundle, String> {
    // Shared with the main harness (`agent/context.rs` calls this with
    // "research"), so only explicit micro markers apply the lighter profile
    // here. Supervised runs go through `build_sub_agent_context_budgeted` and
    // derive the full pure-kind profile.
    build_sub_agent_context_admitted(
        app_handle,
        dir,
        sub_agent_id,
        kind,
        goal,
        target_files,
        crate::agent::compaction::DEFAULT_SECTION_BUDGET_TOKENS,
        MicroProfile::explicit_for_kind(kind),
    )
    .await
}

/// Read a tiny bounded set of project instructions directly when a micro task
/// has no cached repo snapshot yet (avoids a synchronous snapshot rebuild).
fn read_micro_instructions(dir: &str, max_chars: usize) -> Vec<(String, String)> {
    let root = Path::new(dir);
    let mut out = Vec::new();
    let mut used = 0usize;
    for rel in [
        ".agents/AGENTS.md",
        ".agents/DESIGN_SYSTEM.md",
        ".agents/PRODUCT_SPEC.md",
        "AGENTS.md",
    ] {
        if used >= max_chars {
            break;
        }
        let path = root.join(rel);
        if !path.is_file() {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let remaining = max_chars.saturating_sub(used);
        let clipped: String = content.chars().take(remaining).collect();
        used += clipped.chars().count();
        out.push((path.to_string_lossy().to_string(), clipped));
    }
    out
}

/// Minimal bundle for an explicit prompt-only micro task (`micro` / `pure`).
///
/// It deliberately carries no repo snapshot, instructions, memory excerpts,
/// graph, code evidence or file summaries: the task is answered from the prompt
/// alone, with no tools.
pub fn prompt_only_bundle(
    sub_agent_id: &str,
    kind: &str,
    goal: &str,
    target_files: &[String],
    profile: &MicroProfile,
) -> SubAgentContextBundle {
    SubAgentContextBundle {
        sub_agent_id: sub_agent_id.to_string(),
        kind: kind.to_string(),
        goal_description: goal.to_string(),
        target_files: target_files.to_vec(),
        project_instructions: Vec::new(),
        repo_snapshot_text: String::new(),
        memory_excerpts: Vec::new(),
        graph_excerpt: String::new(),
        code_evidence: Vec::new(),
        file_summaries: Vec::new(),
        provenance: vec!["prompt_only".to_string()],
        built_at_ms: chrono::Utc::now().timestamp_millis() as u64,
        max_section_tokens: profile.max_section_tokens,
        max_context_chars: profile.max_context_chars,
    }
}

/// `build_sub_agent_context` with an explicit token budget for the context
/// sections (default 6000, override for tighter bundles).
///
/// The build is admitted through the bounded global context lane and capped by
/// a wall-clock timeout. Marked micro kinds get the lighter [`ContextLimits`];
/// explicit prompt-only `micro`/`pure` tasks return an empty bundle immediately
/// without touching memory, the repo snapshot, the graph or the index.
pub async fn build_sub_agent_context_budgeted(
    app_handle: &AppHandle,
    dir: &str,
    sub_agent_id: &str,
    kind: &str,
    goal: &str,
    target_files: &[String],
    max_section_tokens: usize,
) -> Result<SubAgentContextBundle, String> {
    build_sub_agent_context_admitted(
        app_handle,
        dir,
        sub_agent_id,
        kind,
        goal,
        target_files,
        max_section_tokens,
        MicroProfile::for_kind(kind),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn build_sub_agent_context_admitted(
    app_handle: &AppHandle,
    dir: &str,
    sub_agent_id: &str,
    kind: &str,
    goal: &str,
    target_files: &[String],
    max_section_tokens: usize,
    profile: Option<MicroProfile>,
) -> Result<SubAgentContextBundle, String> {
    if let Some(profile) = profile {
        if profile.prompt_only {
            return Ok(prompt_only_bundle(
                sub_agent_id,
                kind,
                goal,
                target_files,
                &profile,
            ));
        }
    }
    let requested =
        max_section_tokens.clamp(MIN_CONTEXT_SECTION_TOKENS, MAX_CONTEXT_SECTION_TOKENS);
    let effective = match profile {
        Some(profile) => requested
            .min(profile.max_section_tokens)
            .max(MIN_CONTEXT_SECTION_TOKENS),
        None => requested,
    };
    let limits = match profile {
        Some(profile) => ContextLimits::for_micro(&profile, effective),
        None => ContextLimits::standard(effective),
    };

    let _admission = crate::swarm::admission::global()
        .acquire_context()
        .await
        .map_err(|error| format!("{}: {error}", error.code()))?;

    let build = build_sub_agent_context_inner(
        app_handle,
        dir,
        sub_agent_id,
        kind,
        goal,
        target_files,
        limits,
    );
    match tokio::time::timeout(Duration::from_millis(MAX_CONTEXT_BUILD_MS), build).await {
        Ok(result) => result,
        Err(_) => Err(format!(
            "context build timed out after {MAX_CONTEXT_BUILD_MS}ms"
        )),
    }
}

async fn build_sub_agent_context_inner(
    app_handle: &AppHandle,
    dir: &str,
    sub_agent_id: &str,
    kind: &str,
    goal: &str,
    target_files: &[String],
    limits: ContextLimits,
) -> Result<SubAgentContextBundle, String> {
    let mut provenance = vec!["repo_snapshot".to_string()];

    // 1. Cached repo snapshot (built once, persisted in the project DB).
    //    Standard tasks rebuild on a blocking thread - never on the tokio
    //    worker. Micro tasks only use an already-persisted snapshot so a pure
    //    task cannot trigger a heavy startup rebuild.
    let app = app_handle.clone();
    let dir_owned = dir.to_string();
    let snapshot: Option<crate::retrieval::repo_snapshot::RepoSnapshot> =
        if limits.cached_snapshot_only {
            tokio::task::spawn_blocking(move || {
                crate::retrieval::repo_snapshot::get_repo_snapshot(&app, &dir_owned)
            })
            .await
            .map_err(|e| format!("repo snapshot worker failed: {}", e))?
            .unwrap_or(None)
        } else {
            Some(
                tokio::task::spawn_blocking(move || {
                    crate::retrieval::repo_snapshot::get_or_build_repo_snapshot(&app, &dir_owned)
                })
                .await
                .map_err(|e| format!("repo snapshot worker failed: {}", e))??,
            )
        };
    let repo_snapshot_text = snapshot
        .as_ref()
        .map(|snapshot| {
            crate::retrieval::repo_snapshot::render_snapshot(snapshot, limits.max_snapshot_files)
        })
        .unwrap_or_default();
    if repo_snapshot_text.is_empty() {
        provenance.clear();
    }

    // 2. Project instructions (AGENTS.md / DESIGN_SYSTEM.md / PRODUCT_SPEC.md).
    let instruction_docs: Vec<(String, String)> = match snapshot.as_ref() {
        Some(snapshot) => snapshot
            .instructions
            .iter()
            .map(|doc| (doc.path.clone(), doc.content.clone()))
            .collect(),
        None if limits.cached_snapshot_only => {
            read_micro_instructions(dir, limits.max_instructions_chars)
        }
        None => Vec::new(),
    };
    let mut instructions_text: Vec<String> = Vec::new();
    let mut instructions_chars = 0usize;
    for (path, content) in &instruction_docs {
        if instructions_chars > limits.max_instructions_chars {
            break;
        }
        let rendered = format!("### {}\n{}", path, content);
        instructions_chars += rendered.len();
        instructions_text.push(rendered);
    }

    // 3. Memory excerpts: search against the goal and each target file.
    let mut memory_excerpts: Vec<String> = Vec::new();
    let mut queries: Vec<String> = vec![goal.to_string()];
    queries.extend(
        target_files
            .iter()
            .take(limits.max_memory_queries.saturating_sub(1))
            .take(3)
            .map(|f| format!("{} {}", f, goal)),
    );
    for q in queries {
        if memory_excerpts.len() >= limits.max_memory_excerpts {
            break;
        }
        if let Ok(results) = crate::memory::retrieval::search_all_memory(
            app_handle.clone(),
            dir.to_string(),
            q,
            Some(4),
        )
        .await
        {
            for r in &results {
                if memory_excerpts.len() >= limits.max_memory_excerpts {
                    break;
                }
                memory_excerpts.push(format!("[{}] {} — {}", r.result_type, r.title, r.subtitle));
            }
            if !results.is_empty() {
                provenance.push("project_memory".to_string());
            }
        }
    }

    // 4. Graph excerpt: neighborhood around the first target file, if any.
    let mut graph_excerpt = String::new();
    if limits.include_graph {
        let focus = target_files.first().cloned();
        if let Ok(graph) = crate::memory::graph_engine::get_memory_graph(
            app_handle.clone(),
            dir.to_string(),
            focus,
            Some(2),
            Some("summary".into()),
            Some("directory".into()),
        )
        .await
        {
            let mut lines: Vec<String> = Vec::new();
            for n in graph.nodes.iter().take(limits.max_graph_nodes) {
                match &n.file {
                    Some(f) => lines.push(format!("{} ({}, {})", n.label, n.node_type, f)),
                    None => lines.push(format!("{} ({})", n.label, n.node_type)),
                }
            }
            for e in graph.edges.iter().take(limits.max_graph_edges) {
                lines.push(format!("{} -> {} [{}]", e.source, e.target, e.kind));
            }
            if !lines.is_empty() {
                graph_excerpt = lines.join("\n");
                provenance.push("knowledge_graph".to_string());
            }
        }
    }

    // 5. Code evidence from the living index: query-driven seed of symbols,
    //    signatures, dependency map, and FTS hits — so the agent starts with
    //    the actual code relevant to its goal, not just a file list.
    let mut code_evidence: Vec<String> = Vec::new();
    if limits.include_code_evidence {
        if let Ok(conn) = crate::indexer::db::get_db_connection(app_handle, dir) {
            let analysis = crate::retrieval::query_analysis::analyze_query(goal);
            let mut seed_symbols: Vec<String> = Vec::new();
            let mut seed_files: Vec<String> = Vec::new();

            for term in &analysis.symbol_terms {
                if let Ok(syms) = crate::retrieval::evidence_graph_builder::fetch_symbols_by_name(
                    &conn,
                    term,
                    "agent_seed",
                ) {
                    for s in syms.iter().take(4) {
                        if !seed_symbols.contains(&s.name) {
                            seed_symbols.push(s.name.clone());
                        }
                        if !seed_files.contains(&s.file_path) {
                            seed_files.push(s.file_path.clone());
                        }
                    }
                }
            }

            if let Ok(assembled) = crate::retrieval::smart_context::assemble_smart_context(
                &conn,
                goal,
                &analysis.task_type,
                &seed_symbols,
                &seed_files,
                None,
                &[],
                1500,
                limits.max_section_tokens,
            ) {
                let mut lines: Vec<String> = Vec::new();
                let mut budget_chars = 0usize;
                for layer in assembled.layers.iter().filter(|l| l.name != "system") {
                    let rendered = format!("[{}] {}", layer.name, layer.content);
                    budget_chars += rendered.len();
                    if budget_chars > limits.max_evidence_chars {
                        break;
                    }
                    lines.push(rendered);
                }
                if !lines.is_empty() {
                    code_evidence.push(lines.join("\n"));
                    provenance.push("code_evidence".to_string());
                }
            }

            if code_evidence.is_empty() {
                if let Ok(results) = crate::indexer::search::execute_search(&conn, goal) {
                    let mut lines: Vec<String> = Vec::new();
                    for r in results.iter().take(4) {
                        for m in r.matches.iter().take(2) {
                            let line_no = m.line.map(|l| l.to_string()).unwrap_or_default();
                            lines.push(format!("{}:{} {}", r.file_path, line_no, m.text));
                        }
                    }
                    if !lines.is_empty() {
                        code_evidence.push(format!("[fts] {}", lines.join("\n")));
                        provenance.push("code_evidence".to_string());
                    }
                }
            }
        }
    }

    // 6. Target-file summaries: prefer the snapshot summaries; else a light
    //    head read of text files (bounded, small).
    let mut file_summaries: Vec<String> = Vec::new();
    for f in target_files.iter().take(limits.max_file_summaries) {
        if !is_text_extension(f) {
            continue;
        }
        let mut summary: Option<String> = snapshot.as_ref().and_then(|snapshot| {
            snapshot
                .key_files
                .iter()
                .find(|kf| kf.path == *f)
                .and_then(|kf| kf.summary.clone())
        });

        if summary.is_none() {
            let full = Path::new(dir).join(f);
            if full.is_file() {
                if let Ok(content) = std::fs::read_to_string(&full) {
                    let lines: Vec<&str> = content
                        .lines()
                        .take(limits.max_file_summary_lines)
                        .collect();
                    summary = Some(truncate(&lines.join("\n"), limits.max_file_summary_chars));
                }
            }
        }

        if let Some(s) = summary {
            if !s.trim().is_empty() {
                file_summaries.push(format!("### {}\n{}", f, s));
            }
        }
    }

    Ok(SubAgentContextBundle {
        sub_agent_id: sub_agent_id.to_string(),
        kind: kind.to_string(),
        goal_description: goal.to_string(),
        target_files: target_files.to_vec(),
        project_instructions: instructions_text,
        repo_snapshot_text,
        memory_excerpts,
        graph_excerpt,
        code_evidence,
        file_summaries,
        provenance,
        built_at_ms: chrono::Utc::now().timestamp_millis() as u64,
        max_section_tokens: limits.max_section_tokens,
        max_context_chars: limits.max_context_chars,
    })
}

/// Render the tool list for a sub-agent from the schemas it was actually given.
///
/// The four hand-written strings this replaces each named a different subset of
/// the same tools, and none of them matched: a sub-agent was told about
/// `view_file` with `start_line`/`end_line` (which is `read_lines`), never told
/// about `world_status`, and told about no tool at all for the three kinds that
/// are not in the match. Deriving the prose from
/// [`crate::swarm::llm::sub_agent_tool_schemas`] makes the two the same value,
/// so a tool the model can call is a tool the prompt describes and vice versa.
///
/// Arguments are taken from each schema's `required` list plus its property
/// names, which is enough for a call site and is the only place the argument
/// shapes are written down once.
pub fn render_tool_list(schemas: &[serde_json::Value]) -> String {
    let mut out = String::from("## Available Tools\n");
    if schemas.is_empty() {
        out.push_str("(none — answer from your context and set done:true)\n");
        return out;
    }
    for (index, schema) in schemas.iter().enumerate() {
        let name = schema.get("name").and_then(|n| n.as_str()).unwrap_or("?");
        let description = schema
            .get("description")
            .and_then(|d| d.as_str())
            .unwrap_or("")
            .split(". ")
            .next()
            .unwrap_or("");
        let args = render_arguments(schema);
        if args.is_empty() {
            out.push_str(&format!("{}. {description}\n", index + 1));
        } else {
            out.push_str(&format!(
                "{}. {name} - {description}. Args: {args}\n",
                index + 1
            ));
        }
    }
    out
}

/// `{ "path", "start_line"? }` — required arguments bare, optional ones marked.
fn render_arguments(schema: &serde_json::Value) -> String {
    let input = schema
        .get("input_schema")
        .or_else(|| schema.get("parameters"))
        .unwrap_or(&serde_json::Value::Null);
    let Some(properties) = input.get("properties").and_then(|p| p.as_object()) else {
        return String::new();
    };
    let required: Vec<&str> = input
        .get("required")
        .and_then(|r| r.as_array())
        .map(|items| items.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let rendered: Vec<String> = properties
        .keys()
        .map(|name| {
            if required.contains(&name.as_str()) {
                format!("\"{name}\"")
            } else {
                format!("\"{name}\"?")
            }
        })
        .collect();
    format!("{{ {} }}", rendered.join(", "))
}

/// Build the system prompt for a sub-agent of the given kind.
///
/// `schemas` must be the same list handed to the LLM turn
/// ([`crate::swarm::llm::sub_agent_tool_schemas`]); the tool section is
/// rendered from it rather than written out here so the two cannot drift.
pub fn build_sub_agent_system_prompt(
    kind: &str,
    goal: &str,
    target_files: &[String],
    bundle: &SubAgentContextBundle,
    schemas: &[serde_json::Value],
) -> String {
    let tool_list = render_tool_list(schemas);

    if let Some(profile) = MicroProfile::for_kind(kind) {
        if profile.prompt_only {
            return format!(
                "You are Aleph Sub-Agent (prompt-only micro profile) — answer directly from the prompt.\n\
                 ## PROMPT-ONLY MICRO PROFILE\n\
                 - No tools, memory, or repository context are available for this task.\n\
                 - Do NOT call tools, modify files, or write memory.\n\
                 - Answer simple counts/direct questions from the prompt and set done:true with a concise summary.\n\
                 ## Your Task\n{goal}\n\
                 ## Response Format\nWhen done: {{ \"explanation\": \"...\", \"summary\": \"...\", \"findings\": [], \"done\": true }}"
            );
        }
        let context = bundle.to_prompt_block();
        let targets = if target_files.is_empty() {
            "(Discover from context)".to_string()
        } else {
            target_files
                .iter()
                .take(profile.max_target_files)
                .map(|f| format!("- {f}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        return format!(
            "You are Aleph Sub-Agent (micro profile) — lightweight read-only task executor.\n\
             ## MICRO PROFILE (pure, read-only)\n\
             - This is a lightweight pure task: do NOT modify files, run commands, or write memory.\n\
             - Use only the offered read-only tools; answer from evidence, not guesses.\n\
             - Keep the context small and set done:true as soon as the task is answered.\n\
             ## Your Task\n{goal}\n## Target Files\n{targets}\n{context}\n{tool_list}\n\
             ## Response Format\nWhen working: {{ \"explanation\": \"...\", \"tool_call\": {{ \"name\": \"...\", \"arguments\": {{ ... }} }}, \"findings\": [], \"done\": false }}\nWhen done: {{ \"explanation\": \"Completed: ...\", \"summary\": \"...\", \"findings\": [...], \"done\": true }}"
        );
    }

    let rules = if kind == "edit" || kind == "create" {
        "## EXECUTION RULES\n- READ target file BEFORE making any edit\n- Use apply_patch with SEARCH/REPLACE for edits\n- Do NOT rewrite entire files unless creating new ones\n- Call world_board before editing a file you did not create; if a sibling holds it, pick another file or report the conflict instead of overwriting\n- Do NOT ask questions - execute the task\n- Set done:true only when ALL assigned files are complete"
    } else if kind == "pr" {
        "## PR REVIEW RULES\n- You are a read-only reviewer. Do not modify files.\n- Inspect the current working-tree diff (git_diff) and the changed files before judging.\n- Run the relevant checks with run_command when they are available; report the exact command and result.\n- Report findings with file:line, severity, why it matters, and a concrete fix. Do not invent line numbers.\n- End with a short verdict: approve, request changes, or blocked.\n- Set done:true only after the diff and checks have been inspected."
    } else if kind == "bug" {
        "## BUG HUNT RULES\n- Reproduce the bug first. Capture the failing command/output.\n- Find the smallest root cause; do not refactor unrelated code.\n- Add a focused regression test when the repository has a test seam.\n- Make the smallest correct fix, then verify with the exact failing command and the relevant test suite.\n- Report reproduction, root cause, files changed, and verification evidence with file:line.\n- Set done:true only when the reproduction no longer fails or you can explain, with evidence, why it is blocked."
    } else {
        "## EXECUTION RULES\n- Complete your assigned task efficiently\n- Do NOT ask questions — execute\n- Set done:true only when complete"
    };

    let context = bundle.to_prompt_block();
    let targets = if target_files.is_empty() {
        "(Discover from context)".to_string()
    } else {
        target_files
            .iter()
            .map(|f| format!("- {f}"))
            .collect::<Vec<_>>()
            .join("\n")
    };

    format!(
        "You are Aleph Sub-Agent — focused parallel task executor.\n{rules}\n## Your Task\n{goal}\n## Target Files\n{targets}\n{context}\n{tool_list}\n## Response Format\nWhen working: {{ \"explanation\": \"...\", \"tool_call\": {{ \"name\": \"...\", \"arguments\": {{ ... }} }}, \"findings\": [], \"done\": false }}\nWhen done: {{ \"explanation\": \"Completed: ...\", \"summary\": \"...\", \"findings\": [...], \"done\": true }}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swarm::micro::schemas_for_kind;

    fn bundle(max_tokens: usize) -> SubAgentContextBundle {
        SubAgentContextBundle {
            sub_agent_id: "sub-1".to_string(),
            kind: "micro".to_string(),
            goal_description: "audit".to_string(),
            target_files: Vec::new(),
            project_instructions: Vec::new(),
            repo_snapshot_text: "repo".to_string(),
            memory_excerpts: Vec::new(),
            graph_excerpt: String::new(),
            code_evidence: Vec::new(),
            file_summaries: Vec::new(),
            provenance: vec!["repo_snapshot".to_string()],
            built_at_ms: 1,
            max_section_tokens: max_tokens,
            max_context_chars: 0,
        }
    }

    #[test]
    fn marked_micro_context_limits_are_tighter_than_standard_limits() {
        let standard = ContextLimits::for_kind("edit", 6_000);
        let micro = ContextLimits::for_kind("micro-read", 6_000);
        assert_eq!(
            micro.max_section_tokens,
            crate::swarm::micro::MicroProfile::DEFAULT.max_section_tokens
        );
        assert!(micro.max_section_tokens < standard.max_section_tokens);
        assert!(micro.max_memory_excerpts < standard.max_memory_excerpts);
        assert!(micro.max_instructions_chars < standard.max_instructions_chars);
        assert!(!micro.include_graph);
        assert!(!micro.include_code_evidence);
        assert!(micro.cached_snapshot_only);
        assert!(standard.include_graph);
        assert!(standard.include_code_evidence);
    }

    #[test]
    fn ordinary_research_read_and_plan_keep_full_standard_limits() {
        for kind in ["research", "read", "plan"] {
            let limits = ContextLimits::for_kind(kind, 6_000);
            assert_eq!(limits.max_section_tokens, 6_000, "{kind}");
            assert_eq!(limits.max_memory_excerpts, 6, "{kind}");
            assert_eq!(limits.max_instructions_chars, 12 * 1024, "{kind}");
            assert!(limits.include_graph, "{kind}");
            assert!(limits.include_code_evidence, "{kind}");
            assert!(!limits.cached_snapshot_only, "{kind}");
            assert!(crate::swarm::micro::MicroProfile::for_kind(kind).is_none());
        }
    }

    #[test]
    fn context_section_budget_is_clamped() {
        let limits = ContextLimits::for_kind("edit", usize::MAX);
        assert_eq!(limits.max_section_tokens, MAX_CONTEXT_SECTION_TOKENS);
        let limits = ContextLimits::for_kind("edit", 0);
        assert_eq!(limits.max_section_tokens, MIN_CONTEXT_SECTION_TOKENS);
    }

    #[test]
    fn marked_micro_prompt_states_read_only_rules_and_uses_offered_tools_only() {
        let schemas = schemas_for_kind("micro-read");
        let prompt = build_sub_agent_system_prompt(
            "micro-read",
            "summarize the parser",
            &["src/parser.rs".to_string()],
            &bundle(1_600),
            &schemas,
        );
        assert!(prompt.contains("micro profile"));
        assert!(prompt.contains("do NOT modify files"));
        assert!(prompt.contains("view_file"));
        assert!(!prompt.contains("write_to_file"));
        assert!(!prompt.contains("run_command"));
    }

    #[test]
    fn explicit_micro_prompt_is_prompt_only_with_no_tools_or_context() {
        let schemas = schemas_for_kind("micro");
        assert!(schemas.is_empty());
        let profile = crate::swarm::micro::MicroProfile::for_kind("micro").unwrap();
        let empty = prompt_only_bundle("sub-1", "micro", "count the widgets", &[], &profile);
        let prompt =
            build_sub_agent_system_prompt("micro", "count the widgets", &[], &empty, &schemas);
        assert!(prompt.contains("prompt-only micro profile"));
        assert!(prompt.contains("No tools, memory, or repository context"));
        assert!(!prompt.contains("view_file"));
        assert!(!prompt.contains("write_to_file"));
        assert!(!prompt.contains("run_command"));
        assert!(!prompt.contains("## Repo Snapshot"));
    }

    #[test]
    fn prompt_only_bundle_carries_no_context_memory_or_evidence() {
        let profile = crate::swarm::micro::MicroProfile::for_kind("pure").unwrap();
        let bundle = prompt_only_bundle(
            "sub-1",
            "pure",
            "count 3 items",
            &["src/a.rs".to_string()],
            &profile,
        );
        assert!(bundle.repo_snapshot_text.is_empty());
        assert!(bundle.project_instructions.is_empty());
        assert!(bundle.memory_excerpts.is_empty());
        assert!(bundle.graph_excerpt.is_empty());
        assert!(bundle.code_evidence.is_empty());
        assert!(bundle.file_summaries.is_empty());
        assert_eq!(bundle.provenance, vec!["prompt_only".to_string()]);
        assert!(bundle.to_prompt_block().is_empty());
    }

    #[test]
    fn editing_prompt_is_unchanged_by_the_micro_branch() {
        let schemas = vec![serde_json::json!({ "name": "write_to_file" })];
        let prompt = build_sub_agent_system_prompt("edit", "fix it", &[], &bundle(1_600), &schemas);
        assert!(prompt.contains("EXECUTION RULES"));
        assert!(prompt.contains("apply_patch"));
        assert!(!prompt.contains("micro profile"));
    }

    #[test]
    fn prompt_block_honours_the_character_cap() {
        let mut bundle = bundle(1_600);
        bundle.max_context_chars = 20;
        let block = bundle.to_prompt_block();
        assert!(block.contains("context truncated"), "{block}");
        assert!(block.chars().count() <= 20 + "\n...[context truncated]".chars().count());
    }

    #[test]
    fn truncate_is_unicode_safe() {
        let text = "é".repeat(10);
        let clipped = truncate(&text, 5);
        assert!(clipped.ends_with("...[truncated]"));
        assert!(clipped.starts_with("éé"));
    }

    #[test]
    fn micro_instructions_fallback_reads_only_known_files() {
        let dir = std::env::temp_dir().join(format!("haru-micro-ctx-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".agents")).unwrap();
        std::fs::write(dir.join(".agents/AGENTS.md"), "agents rules").unwrap();
        std::fs::write(dir.join("AGENTS.md"), "root rules").unwrap();
        std::fs::write(dir.join("SECRET.md"), "must not be read").unwrap();
        let docs = read_micro_instructions(&dir.to_string_lossy(), 100);
        let names: Vec<&str> = docs.iter().map(|(path, _)| path.as_str()).collect();
        assert!(names.iter().any(|path| path.ends_with("AGENTS.md")));
        assert!(!docs
            .iter()
            .any(|(_, content)| content.contains("must not be read")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
