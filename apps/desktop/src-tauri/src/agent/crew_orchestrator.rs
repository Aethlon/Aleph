//! Nova orchestrator: deterministic room planning, task status reconciliation
//! and delegation helpers for Room-centric Crew orchestration.
//!
//! Everything in this module is pure or SQLite-free (apart from prompt helpers
//! that only read the structs handed to them) so the planner and dispatch rules
//! are deterministic and easy to test without a live harness or network.

use crate::agent::crew_rooms::{CrewRoom, CrewRoomTask};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const BOT_NOVA: &str = "nova";
pub const BOT_PRISM: &str = "prism";
pub const BOT_AKARI: &str = "akari";
pub const BOT_KITSU: &str = "kitsu";
pub const BOT_EMBER: &str = "ember";

/// One planned room task. `depends_on_titles` refers to other planned tasks
/// by their `title` (resolved to ids when the task rows are inserted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedTask {
    pub title: String,
    pub prompt: String,
    pub assigned_bot_id: String,
    pub depends_on_titles: Vec<String>,
    pub priority: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedMember {
    pub bot_id: String,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomPlan {
    pub summary: String,
    pub tasks: Vec<PlannedTask>,
    pub members: Vec<PlannedMember>,
}

/// Terminal reconciliation outcome for a running room task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskReconcileOutcome {
    pub status: String,
    pub result: Option<String>,
    pub error: Option<String>,
}

const RESEARCH_KEYWORDS: &[&str] = &[
    "research",
    "investigate",
    "investigation",
    "analysis",
    "analyze",
    "analyse",
    "architecture",
    "architect",
    "architectural",
    "spike",
    "explore",
    "audit",
    "benchmark",
    "evaluate",
    "evaluation",
    "study",
    "survey",
    "plan",
    "design-doc",
];

const UI_KEYWORDS: &[&str] = &[
    "ui",
    "ux",
    "frontend",
    "front-end",
    "front",
    "design",
    "redesign",
    "prototype",
    "component",
    "components",
    "screen",
    "screens",
    "page",
    "pages",
    "style",
    "styles",
    "styling",
    "layout",
    "interface",
    "dashboard",
    "css",
    "tailwind",
    "react",
    "visual",
    "mockup",
    "wireframe",
    "responsive",
];

const DOCS_KEYWORDS: &[&str] = &[
    "docs",
    "doc",
    "documentation",
    "document",
    "readme",
    "memory",
    "notes",
    "note",
    "guide",
    "changelog",
    "manual",
    "wiki",
    "writeup",
    "documenting",
    "comments",
];

fn tokenize(text: &str) -> HashSet<String> {
    text.to_lowercase()
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect()
}

fn has_any_token(tokens: &HashSet<String>, keywords: &[&str]) -> bool {
    keywords.iter().any(|keyword| tokens.contains(*keyword))
}

fn normalized_kind(kind: &str) -> String {
    let value = kind.trim().to_ascii_lowercase();
    if value.is_empty() {
        "general".to_string()
    } else {
        value
    }
}

fn display_objective(objective: &str) -> &str {
    let trimmed = objective.trim();
    if trimmed.is_empty() {
        "(no objective provided)"
    } else {
        trimmed
    }
}

fn task(
    title: &str,
    prompt: String,
    bot_id: &str,
    depends_on_titles: &[&str],
    priority: i64,
) -> PlannedTask {
    PlannedTask {
        title: title.to_string(),
        prompt,
        assigned_bot_id: bot_id.to_string(),
        depends_on_titles: depends_on_titles.iter().map(|s| s.to_string()).collect(),
        priority,
    }
}

/// Deterministically split an objective into 3-5 concrete Crew tasks and a
/// minimal set of members. Nova always leads. Keyword routing:
///
/// - research/architecture -> prism
/// - memory/docs -> akari
/// - UI/frontend/design/prototype -> kitsu
/// - implementation and tests/verification -> ember
/// - final review -> nova (depends on tests)
///
/// At most two optional specialist steps are added so the plan never exceeds
/// five tasks; optional steps are preferred in the order research, UI, docs.
pub fn plan_room(objective: &str, kind: &str) -> RoomPlan {
    let objective_text = display_objective(objective);
    let kind_norm = normalized_kind(kind);
    let lower = objective.to_lowercase();
    let tokens = tokenize(&lower);

    let wants_research = kind_norm == "research" || has_any_token(&tokens, RESEARCH_KEYWORDS);
    let wants_ui = has_any_token(&tokens, UI_KEYWORDS)
        || lower.contains("front-end")
        || lower.contains("front end")
        || lower.contains("user interface");
    let wants_docs = has_any_token(&tokens, DOCS_KEYWORDS);

    // Optional specialist steps are capped at two so total tasks stay <= 5.
    let mut optional_budget = 2usize;
    let include_research = wants_research && optional_budget > 0;
    if include_research {
        optional_budget -= 1;
    }
    let include_ui = wants_ui && optional_budget > 0;
    if include_ui {
        optional_budget -= 1;
    }
    let include_docs = wants_docs && optional_budget > 0;

    let mut tasks: Vec<PlannedTask> = Vec::new();

    let research_title = "Research and scope";
    if include_research {
        tasks.push(task(
            research_title,
            format!(
                "Objective: {objective_text}\n\nResearch the codebase and constraints for this objective. Inspect the relevant files, identify risks and dependencies, and produce a concise architecture/implementation outline that the rest of the room can follow."
            ),
            BOT_PRISM,
            &[],
            90,
        ));
    }

    let ui_title = "Design and prototype UI";
    let mut ui_deps: Vec<&str> = Vec::new();
    if include_research {
        ui_deps.push(research_title);
    }
    if include_ui {
        tasks.push(task(
            ui_title,
            format!(
                "Objective: {objective_text}\n\nDesign the user-facing surface for this objective: layout, component structure, states, copy and interaction details. Produce a concrete prototype or implementation-ready UI specification consistent with the existing design system."
            ),
            BOT_KITSU,
            &ui_deps,
            80,
        ));
    }

    let implementation_title = "Implement changes";
    let mut impl_deps: Vec<&str> = Vec::new();
    if include_research {
        impl_deps.push(research_title);
    }
    if include_ui {
        impl_deps.push(ui_title);
    }
    tasks.push(task(
        implementation_title,
        format!(
            "Objective: {objective_text}\n\nImplement the concrete changes required by this objective in the room workspace. Keep the change focused, preserve existing conventions, and avoid touching unrelated files. Report the files changed and why."
        ),
        BOT_EMBER,
        &impl_deps,
        70,
    ));

    let docs_title = "Update documentation and memory";
    if include_docs {
        tasks.push(task(
            docs_title,
            format!(
                "Objective: {objective_text}\n\nDocument the outcome of this objective: update README/docs or memory notes, record decisions, usage and caveats, and keep the written guidance accurate to the implementation."
            ),
            BOT_AKARI,
            &[implementation_title],
            60,
        ));
    }

    let tests_title = "Test and verify";
    tasks.push(task(
        tests_title,
        format!(
            "Objective: {objective_text}\n\nTest and verify the implementation for this objective. Run the relevant checks/builds/tests, add focused tests where coverage is missing, and report the exact commands and results as evidence."
        ),
        BOT_EMBER,
        &[implementation_title],
        50,
    ));

    let review_title = "Final review";
    tasks.push(task(
        review_title,
        format!(
            "Objective: {objective_text}\n\nReview the completed work for this objective against the original request and the verification evidence. Check for regressions, missing requirements and unresolved risks, then summarize the final result and any follow-ups."
        ),
        BOT_NOVA,
        &[tests_title],
        40,
    ));

    // Always lead with Nova, then specialists in task order (deduplicated).
    let mut members: Vec<PlannedMember> = vec![PlannedMember {
        bot_id: BOT_NOVA.to_string(),
        role: "lead".to_string(),
    }];
    let role_for = |bot_id: &str| match bot_id {
        BOT_PRISM => "research",
        BOT_AKARI => "docs",
        BOT_KITSU => "ui",
        BOT_EMBER => "implementation",
        BOT_NOVA => "lead",
        _ => "member",
    };
    for planned in &tasks {
        if !members.iter().any(|m| m.bot_id == planned.assigned_bot_id) {
            members.push(PlannedMember {
                bot_id: planned.assigned_bot_id.clone(),
                role: role_for(&planned.assigned_bot_id).to_string(),
            });
        }
    }

    let summary = format!(
        "Planned {} task(s) for {} objective with {} crew member(s): {}.",
        tasks.len(),
        kind_norm,
        members.len(),
        tasks
            .iter()
            .map(|t| t.title.as_str())
            .collect::<Vec<_>>()
            .join(" -> ")
    );

    RoomPlan {
        summary,
        tasks,
        members,
    }
}

/// Map a harness/Crew task status onto a terminal room-task status.
/// Non-terminal or unknown statuses return `None`.
pub fn map_room_task_status(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "completed" | "complete" | "succeeded" | "success" => Some("completed"),
        "failed" | "error" | "interrupted" | "timeout" | "timed_out" => Some("failed"),
        "cancelled" | "canceled" | "aborted" | "stopped" => Some("cancelled"),
        _ => None,
    }
}

/// Room progress percentage (0-100), floored integer division.
pub fn compute_room_progress(tasks_total: i64, tasks_done: i64) -> i64 {
    if tasks_total <= 0 {
        return 0;
    }
    let done = tasks_done.clamp(0, tasks_total);
    ((done * 100) / tasks_total).clamp(0, 100)
}

/// Allowed room-task status transitions. Terminal states have no outgoing
/// transition other than staying in the same state.
pub fn task_transition_allowed(from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    matches!(
        (from, to),
        ("queued", "ready")
            | ("queued", "running")
            | ("queued", "blocked")
            | ("queued", "cancelled")
            | ("ready", "queued")
            | ("ready", "running")
            | ("ready", "blocked")
            | ("ready", "completed")
            | ("ready", "failed")
            | ("ready", "cancelled")
            | ("blocked", "queued")
            | ("blocked", "ready")
            | ("blocked", "running")
            | ("blocked", "cancelled")
            | ("running", "completed")
            | ("running", "failed")
            | ("running", "cancelled")
    )
}

/// Validate that `depends_on` for `task_id` references existing tasks in
/// `tasks`, never itself, and cannot introduce a cycle.
pub fn validate_task_dependencies(
    tasks: &[CrewRoomTask],
    task_id: &str,
    depends_on: &[String],
) -> Result<(), String> {
    let by_id: HashMap<&str, &CrewRoomTask> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut graph: HashMap<&str, Vec<&str>> = tasks
        .iter()
        .map(|t| {
            (
                t.id.as_str(),
                t.depends_on.iter().map(String::as_str).collect::<Vec<_>>(),
            )
        })
        .collect();
    let new_deps: Vec<&str> = depends_on.iter().map(String::as_str).collect();
    for dep in &new_deps {
        if *dep == task_id {
            return Err(format!("Task '{task_id}' cannot depend on itself."));
        }
        if !by_id.contains_key(*dep) {
            return Err(format!("Dependency '{dep}' does not exist in this room."));
        }
    }
    graph.insert(task_id, new_deps);

    // DFS cycle detection over the whole graph.
    let mut visiting: HashSet<&str> = HashSet::new();
    let mut visited: HashSet<&str> = HashSet::new();
    for node in graph.keys().copied() {
        if has_cycle(node, &graph, &mut visiting, &mut visited) {
            return Err("Task dependencies contain a cycle.".to_string());
        }
    }
    Ok(())
}

fn has_cycle<'a>(
    node: &'a str,
    graph: &HashMap<&'a str, Vec<&'a str>>,
    visiting: &mut HashSet<&'a str>,
    visited: &mut HashSet<&'a str>,
) -> bool {
    if visited.contains(node) {
        return false;
    }
    if !visiting.insert(node) {
        return true;
    }
    if let Some(deps) = graph.get(node) {
        for dep in deps {
            if has_cycle(dep, graph, visiting, visited) {
                return true;
            }
        }
    }
    visiting.remove(node);
    visited.insert(node);
    false
}

/// True when every task's dependencies exist and the graph is acyclic.
pub fn dependency_graph_is_acyclic(tasks: &[CrewRoomTask]) -> bool {
    let mut graph: HashMap<&str, Vec<&str>> = HashMap::new();
    for task in tasks {
        graph.insert(
            task.id.as_str(),
            task.depends_on.iter().map(String::as_str).collect(),
        );
    }
    let mut visiting: HashSet<&str> = HashSet::new();
    let mut visited: HashSet<&str> = HashSet::new();
    for task in tasks {
        if has_cycle(task.id.as_str(), &graph, &mut visiting, &mut visited) {
            return false;
        }
    }
    true
}

/// Pure dispatch selection: choose up to `max_concurrent - running` ready
/// tasks. A task is dispatchable when its status is queued/ready/blocked and
/// every dependency is completed. Ordering is priority desc, created asc, id
/// asc.
pub fn select_tasks_to_dispatch(tasks: &[CrewRoomTask], max_concurrent: usize) -> Vec<String> {
    let running = tasks.iter().filter(|t| t.status == "running").count();
    let slots = max_concurrent.saturating_sub(running);
    if slots == 0 {
        return Vec::new();
    }
    let status_by_id: HashMap<&str, &str> = tasks
        .iter()
        .map(|t| (t.id.as_str(), t.status.as_str()))
        .collect();
    let mut candidates: Vec<&CrewRoomTask> = tasks
        .iter()
        .filter(|task| {
            if !matches!(task.status.as_str(), "queued" | "ready" | "blocked") {
                return false;
            }
            task.depends_on.iter().all(|dep| {
                status_by_id
                    .get(dep.as_str())
                    .is_some_and(|status| *status == "completed")
            })
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    // A member owns a single conversation. Concurrent tasks on the same
    // member would interleave their histories, even when slots are available.
    let mut busy: HashSet<&str> = tasks
        .iter()
        .filter(|task| task.status == "running")
        .filter_map(|task| task.assigned_bot_id.as_deref())
        .collect();
    candidates
        .into_iter()
        .filter(|task| {
            task.assigned_bot_id
                .as_deref()
                .is_none_or(|id| busy.insert(id))
        })
        .take(slots)
        .map(|task| task.id.clone())
        .collect()
}

/// Reconcile one running room task from a Crew task row and/or live session
/// snapshot. Returns `None` while the run is still non-terminal.
pub fn reconcile_running_task(
    task: &CrewRoomTask,
    crew_task_status: Option<&str>,
    crew_task_error: Option<&str>,
    live_status: Option<&str>,
    live_error: Option<&str>,
    live_result: Option<&str>,
) -> Option<TaskReconcileOutcome> {
    if task.status != "running" {
        return None;
    }
    let session_id = task.session_id.as_deref().map(str::trim).unwrap_or("");
    if session_id.is_empty() {
        return None;
    }
    let mapped = crew_task_status
        .and_then(map_room_task_status)
        .or_else(|| live_status.and_then(map_room_task_status))?;
    let result = live_result
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let explicit_error = crew_task_error
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| live_error.map(str::trim).filter(|value| !value.is_empty()))
        .map(str::to_string);
    let error = match mapped {
        "failed" => Some(
            explicit_error
                .clone()
                .unwrap_or_else(|| "Room task run failed.".to_string()),
        ),
        "cancelled" => explicit_error.or_else(|| Some("Room task run was cancelled.".to_string())),
        _ => None,
    };
    Some(TaskReconcileOutcome {
        status: mapped.to_string(),
        result,
        error,
    })
}

/// Build the prompt sent to a bot for a room task. Includes room name,
/// objective, task title/description, dependencies and recent room context,
/// plus an instruction to report evidence.
pub fn build_task_prompt(
    room: &CrewRoom,
    task: &CrewRoomTask,
    tasks: &[CrewRoomTask],
    context: &[String],
) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("You are working inside an Aleph Code Crew room.".to_string());
    lines.push(String::new());
    lines.push(format!("Room: {} ({})", room.name, room.id));
    lines.push(format!("Objective: {}", room.objective));
    lines.push(format!("Room kind: {}", room.kind));
    let workspace = room
        .worktree_dir
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(room.workspace_dir.as_str());
    lines.push(format!("Workspace: {workspace}"));
    if !room.member_bot_ids.is_empty() {
        let roster = room
            .member_bot_ids
            .iter()
            .map(|id| format!("@{id}"))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("Room members: {roster}"));
    }
    lines.push(String::new());
    lines.push(format!("Task: {} ({})", task.title, task.id));
    lines.push(format!("Task status: {}", task.status));
    if let Some(bot_id) = task.assigned_bot_id.as_deref() {
        lines.push(format!("Assigned crew member: {bot_id}"));
    }
    lines.push(String::new());
    lines.push("Task description:".to_string());
    lines.push(task.prompt.clone());
    lines.push(String::new());
    lines.push("Dependencies:".to_string());
    if task.depends_on.is_empty() {
        lines.push("- none".to_string());
    } else {
        for dep_id in &task.depends_on {
            match tasks.iter().find(|candidate| candidate.id == *dep_id) {
                Some(dep) => {
                    lines.push(format!("- {} [{}]: {}", dep.title, dep.status, dep.id));
                    if let Some(result) = dep.result.as_deref().filter(|v| !v.trim().is_empty()) {
                        lines.push(format!("  result: {}", truncate_chars(result, 1500)));
                    }
                    if let Some(evidence) = dep.evidence.as_deref().filter(|v| !v.trim().is_empty())
                    {
                        lines.push(format!("  evidence: {}", truncate_chars(evidence, 1500)));
                    }
                }
                None => lines.push(format!("- {dep_id}")),
            }
        }
    }
    lines.push(String::new());
    lines.push("Room context:".to_string());
    if context.is_empty() {
        lines.push("- none".to_string());
    } else {
        for item in context {
            lines.push(format!("- {}", truncate_chars(item, 1000)));
        }
    }
    lines.push(String::new());
    lines.push("Instructions:".to_string());
    lines.push(
        "Complete this task directly within the room workspace. Do not delegate this task back to a parent or another bot."
            .to_string(),
    );
    lines.push(
        "Produce the actual work product: concrete findings, decisions, code or file references, numbers, commands and evidence. Do not return only a restatement of the task, a plan of what you would do, or a summary of what you understand."
            .to_string(),
    );
    lines.push(
        "Other members work in this same room. If you need a teammate to act, mention them as @<name> in a crew_room_post message in this room and state exactly what you need; keep collaboration in the room instead of direct messages."
            .to_string(),
    );
    lines.push(
        "When finished, report a concise result summary including what you did, files touched, and concrete evidence (commands run and their output, tests/builds, or diagnostics)."
            .to_string(),
    );
    lines.join("\n")
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut out: String = value.chars().take(max_chars).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_task(
        id: &str,
        status: &str,
        priority: i64,
        created: i64,
        deps: &[&str],
    ) -> CrewRoomTask {
        CrewRoomTask {
            id: id.to_string(),
            room_id: "room-1".to_string(),
            parent_id: None,
            title: format!("Task {id}"),
            prompt: "Do the thing".to_string(),
            status: status.to_string(),
            assigned_bot_id: Some(format!("bot-{id}")),
            depends_on: deps.iter().map(|s| s.to_string()).collect(),
            priority,
            session_id: None,
            thread_id: None,
            result: None,
            evidence: None,
            error: None,
            created_at_ms: created,
            updated_at_ms: created,
            started_at_ms: None,
            ended_at_ms: None,
        }
    }

    fn sample_room() -> CrewRoom {
        CrewRoom {
            is_direct: false,
            id: "room-1".to_string(),
            name: "Release room".to_string(),
            objective: "Ship the release".to_string(),
            kind: "feature".to_string(),
            status: "running".to_string(),
            workspace_dir: "/tmp/project".to_string(),
            worktree_dir: None,
            branch: None,
            lead_bot_id: Some("nova".to_string()),
            progress: 0,
            latest_update: None,
            created_at_ms: 1,
            updated_at_ms: 1,
            ended_at_ms: None,
            members_count: 0,
            active_agents: 0,
            tasks_total: 0,
            tasks_done: 0,
            blockers_count: 0,
            provider: None,
            model: None,
            member_bot_ids: vec![],
            ephemeral_members: false,
        }
    }

    #[test]
    fn planner_is_deterministic_and_minimal_for_plain_objective() {
        let a = plan_room("Fix the login redirect bug", "repair");
        let b = plan_room("Fix the login redirect bug", "repair");
        assert_eq!(a, b);
        assert!(a.tasks.len() >= 3 && a.tasks.len() <= 5);
        assert_eq!(a.members[0].bot_id, BOT_NOVA);
        assert_eq!(a.members[0].role, "lead");
        assert!(a.members.iter().any(|m| m.bot_id == BOT_EMBER));
        assert!(!a.members.iter().any(|m| m.bot_id == BOT_PRISM));
        assert!(!a.members.iter().any(|m| m.bot_id == BOT_AKARI));
        assert!(!a.members.iter().any(|m| m.bot_id == BOT_KITSU));
        assert!(a.members.len() <= 3, "plain objective should stay minimal");
        for task in &a.tasks {
            assert!(task.prompt.contains("Fix the login redirect bug"));
            assert!(a.members.iter().any(|m| m.bot_id == task.assigned_bot_id));
        }
        let review = a.tasks.last().unwrap();
        assert_eq!(review.assigned_bot_id, BOT_NOVA);
        let tests_title = a
            .tasks
            .iter()
            .find(|t| t.assigned_bot_id == BOT_EMBER && t.title.contains("Test"))
            .unwrap()
            .title
            .clone();
        assert!(review.depends_on_titles.contains(&tests_title));
    }

    #[test]
    fn planner_routes_keywords_to_specialists() {
        let research = plan_room("Research the architecture for a cache layer", "feature");
        assert!(research
            .members
            .iter()
            .any(|m| m.bot_id == BOT_PRISM && m.role == "research"));
        assert!(research
            .tasks
            .iter()
            .any(|t| t.assigned_bot_id == BOT_PRISM));
        assert!(research.tasks.len() <= 5);

        let docs = plan_room(
            "Write documentation and memory notes for the API",
            "general",
        );
        assert!(docs
            .members
            .iter()
            .any(|m| m.bot_id == BOT_AKARI && m.role == "docs"));

        let ui = plan_room(
            "Build a frontend dashboard UI with responsive design",
            "feature",
        );
        assert!(ui
            .members
            .iter()
            .any(|m| m.bot_id == BOT_KITSU && m.role == "ui"));
        assert!(ui.tasks.len() <= 5);

        let research_kind = plan_room("Compare storage engines", "research");
        assert!(research_kind.members.iter().any(|m| m.bot_id == BOT_PRISM));
    }

    #[test]
    fn planner_caps_steps_and_forms_acyclic_dag_for_all_keywords() {
        let plan = plan_room(
            "Research architecture, design a UI dashboard prototype, and write docs memory notes",
            "feature",
        );
        assert!(plan.tasks.len() >= 3 && plan.tasks.len() <= 5);
        assert!(plan.members.len() <= 5);
        assert_eq!(plan.members[0].bot_id, BOT_NOVA);
        // Every dependency title exists in the plan and precedes the task.
        let mut seen: HashSet<&str> = HashSet::new();
        for task in &plan.tasks {
            for dep in &task.depends_on_titles {
                assert!(seen.contains(dep.as_str()), "dep {dep} should precede task");
            }
            assert!(!task.prompt.is_empty());
            assert!(task.prompt.contains("Research architecture"));
            seen.insert(task.title.as_str());
        }
        // Convert to CrewRoomTask and confirm the graph validator agrees.
        let tasks: Vec<CrewRoomTask> = plan
            .tasks
            .iter()
            .enumerate()
            .map(|(idx, t)| {
                let mut row = sample_task(
                    &format!("t{}", idx + 1),
                    "queued",
                    t.priority,
                    idx as i64,
                    &[],
                );
                row.title = t.title.clone();
                row.assigned_bot_id = Some(t.assigned_bot_id.clone());
                row
            })
            .collect();
        let title_to_id: HashMap<&str, &str> = plan
            .tasks
            .iter()
            .zip(tasks.iter())
            .map(|(pt, row)| (pt.title.as_str(), row.id.as_str()))
            .collect();
        let mut resolved = tasks.clone();
        for (idx, pt) in plan.tasks.iter().enumerate() {
            resolved[idx].depends_on = pt
                .depends_on_titles
                .iter()
                .map(|title| title_to_id[title.as_str()].to_string())
                .collect();
        }
        assert!(dependency_graph_is_acyclic(&resolved));
    }

    #[test]
    fn dependency_validation_rejects_missing_self_and_cycles() {
        let tasks = vec![
            sample_task("a", "completed", 0, 1, &[]),
            sample_task("b", "queued", 0, 2, &["a"]),
            sample_task("c", "queued", 0, 3, &["b"]),
        ];
        assert!(validate_task_dependencies(&tasks, "c", &["b".to_string()]).is_ok());
        assert!(validate_task_dependencies(&tasks, "a", &["a".to_string()]).is_err());
        assert!(validate_task_dependencies(&tasks, "a", &["missing".to_string()]).is_err());
        assert!(validate_task_dependencies(&tasks, "a", &["c".to_string()]).is_err());
    }

    #[test]
    fn progress_and_status_mapping_helpers() {
        assert_eq!(compute_room_progress(0, 0), 0);
        assert_eq!(compute_room_progress(3, 1), 33);
        assert_eq!(compute_room_progress(3, 2), 66);
        assert_eq!(compute_room_progress(4, 4), 100);
        assert_eq!(map_room_task_status("completed"), Some("completed"));
        assert_eq!(map_room_task_status("error"), Some("failed"));
        assert_eq!(map_room_task_status("aborted"), Some("cancelled"));
        assert_eq!(map_room_task_status("running"), None);
        assert!(task_transition_allowed("ready", "running"));
        assert!(!task_transition_allowed("completed", "running"));
        assert!(!task_transition_allowed("cancelled", "ready"));
    }

    #[test]
    fn a_member_cannot_own_two_simultaneous_dispatches() {
        let mut tasks = vec![
            sample_task("a", "ready", 2, 1, &[]),
            sample_task("b", "ready", 1, 2, &[]),
            sample_task("c", "ready", 0, 3, &[]),
        ];
        tasks[1].assigned_bot_id = tasks[0].assigned_bot_id.clone();
        assert_eq!(select_tasks_to_dispatch(&tasks, 3), ["a", "c"]);
        tasks[0].status = "running".into();
        assert_eq!(select_tasks_to_dispatch(&tasks, 3), ["c"]);
        tasks[0].status = "completed".into();
        assert_eq!(select_tasks_to_dispatch(&tasks, 3), ["b", "c"]);
    }

    #[test]
    fn dispatch_selection_orders_by_priority_and_respects_deps_and_slots() {
        let tasks = vec![
            sample_task("root-low", "ready", 1, 1, &[]),
            sample_task("root-high", "ready", 10, 2, &[]),
            sample_task("dep-wait", "queued", 99, 3, &["root-high"]),
            sample_task("dep-ready", "blocked", 50, 4, &["root-low"]),
            sample_task("running", "running", 100, 0, &[]),
        ];
        // root-low is completed? no, so dep-ready is not dispatchable.
        let selected = select_tasks_to_dispatch(&tasks, 2);
        assert_eq!(selected, vec!["root-high".to_string()]);

        let mut tasks2 = tasks.clone();
        tasks2[0].status = "completed".to_string();
        let selected2 = select_tasks_to_dispatch(&tasks2, 2);
        // one running leaves one slot; dep-ready (priority 50) beats root-high (10).
        assert_eq!(selected2, vec!["dep-ready".to_string()]);

        let selected3 = select_tasks_to_dispatch(&tasks2, 3);
        assert_eq!(
            selected3,
            vec!["dep-ready".to_string(), "root-high".to_string()]
        );

        // Already at max concurrency -> no selection.
        assert!(select_tasks_to_dispatch(&tasks, 1).is_empty());
    }

    #[test]
    fn reconcile_helper_handles_terminal_and_non_terminal_runs() {
        let mut task = sample_task("t1", "running", 0, 1, &[]);
        task.session_id = Some("session-1".to_string());
        assert!(
            reconcile_running_task(&task, Some("running"), None, Some("running"), None, None)
                .is_none()
        );
        let outcome = reconcile_running_task(
            &task,
            Some("completed"),
            None,
            Some("completed"),
            None,
            Some("All done"),
        )
        .unwrap();
        assert_eq!(outcome.status, "completed");
        assert_eq!(outcome.result.as_deref(), Some("All done"));
        assert!(outcome.error.is_none());

        let failed = reconcile_running_task(
            &task,
            Some("failed"),
            Some("provider error"),
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.error.as_deref(), Some("provider error"));

        let mut no_session = task.clone();
        no_session.session_id = None;
        assert!(
            reconcile_running_task(&no_session, Some("completed"), None, None, None, None)
                .is_none()
        );
    }

    #[test]
    fn task_prompt_includes_room_objective_deps_and_context() {
        let room = sample_room();
        let dep = sample_task("dep", "completed", 0, 1, &[]);
        let mut task = sample_task("t2", "ready", 0, 2, &["dep"]);
        task.title = "Implement changes".to_string();
        task.prompt = "Write the code".to_string();
        let mut dep = dep;
        dep.title = "Research".to_string();
        dep.result = Some("Use SQLite".to_string());
        let prompt = build_task_prompt(
            &room,
            &task,
            &[dep, task.clone()],
            &["User: please ship it".to_string()],
        );
        assert!(prompt.contains("Release room"));
        assert!(prompt.contains("Ship the release"));
        assert!(prompt.contains("Implement changes"));
        assert!(prompt.contains("Write the code"));
        assert!(prompt.contains("Use SQLite"));
        assert!(prompt.contains("please ship it"));
        assert!(prompt.contains("evidence"));
    }
}
