//! Typed orchestration for HARU.
//!
//! Vanta is the user-facing lead agent. A plan is a small dependency graph of
//! specialist work items; workers report typed results back to the orchestrator,
//! which decides what can run next. This crate owns the roster and the state
//! machine, not the model calls or the UI.

use haru_gateway::ModelTier;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Vanta,
    Pip,
    Byte,
    Mochi,
    Patch,
    Sentry,
    Orbit,
    Rune,
    Echo,
    Tick,
    Flux,
    Dock,
}

impl AgentRole {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentRole::Vanta => "vanta",
            AgentRole::Pip => "pip",
            AgentRole::Byte => "byte",
            AgentRole::Mochi => "mochi",
            AgentRole::Patch => "patch",
            AgentRole::Sentry => "sentry",
            AgentRole::Orbit => "orbit",
            AgentRole::Rune => "rune",
            AgentRole::Echo => "echo",
            AgentRole::Tick => "tick",
            AgentRole::Flux => "flux",
            AgentRole::Dock => "dock",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value.trim().to_ascii_lowercase().as_str() {
            "vanta" => AgentRole::Vanta,
            "pip" => AgentRole::Pip,
            "byte" => AgentRole::Byte,
            "mochi" => AgentRole::Mochi,
            "patch" => AgentRole::Patch,
            "sentry" => AgentRole::Sentry,
            "orbit" => AgentRole::Orbit,
            "rune" => AgentRole::Rune,
            "echo" => AgentRole::Echo,
            "tick" => AgentRole::Tick,
            "flux" => AgentRole::Flux,
            "dock" => AgentRole::Dock,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AgentSpec {
    pub role: AgentRole,
    pub name: &'static str,
    pub title: &'static str,
    pub tier: ModelTier,
    pub write_access: bool,
    pub tools: &'static [&'static str],
    pub mandate: &'static str,
}

/// The initial roster. `Vanta` is the only agent the user talks to directly;
/// every other role is a worker the orchestrator can dispatch.
pub static ROSTER: [AgentSpec; 12] = [
    AgentSpec {
        role: AgentRole::Vanta,
        name: "Vanta",
        title: "Lead agent",
        tier: ModelTier::Smart,
        write_access: false,
        tools: &["vanta", "delegate_task", "world_board", "memory_search"],
        mandate: "Understand the goal, plan the work, assign specialists, verify the result and report once.",
    },
    AgentSpec {
        role: AgentRole::Pip,
        name: "Pip",
        title: "Code explorer",
        tier: ModelTier::Fast,
        write_access: false,
        tools: &["vanta", "rg_search", "view_file", "batch_read", "lsp_references"],
        mandate: "Locate the relevant files, symbols and callers before anyone edits.",
    },
    AgentSpec {
        role: AgentRole::Byte,
        name: "Byte",
        title: "Developer",
        tier: ModelTier::Coding,
        write_access: true,
        tools: &["vanta", "view_file", "apply_patch", "write_to_file", "run_command"],
        mandate: "Implement the assigned change with the smallest correct edit and keep the tree buildable.",
    },
    AgentSpec {
        role: AgentRole::Mochi,
        name: "Mochi",
        title: "UI designer",
        tier: ModelTier::Design,
        write_access: true,
        tools: &["vanta", "view_file", "apply_patch", "browser_screenshot", "run_command"],
        mandate: "Own layout, spacing, typography and interaction quality for UI work.",
    },
    AgentSpec {
        role: AgentRole::Patch,
        name: "Patch",
        title: "Debugger",
        tier: ModelTier::Coding,
        write_access: true,
        tools: &["vanta", "view_file", "run_command", "apply_patch", "check_diagnostics"],
        mandate: "Reproduce the failure, find the root cause, fix it and prove the fix.",
    },
    AgentSpec {
        role: AgentRole::Sentry,
        name: "Sentry",
        title: "Security",
        tier: ModelTier::Security,
        write_access: false,
        tools: &["vanta", "rg_search", "view_file", "run_command"],
        mandate: "Review the change for security, secrets, authorization and unsafe data flow.",
    },
    AgentSpec {
        role: AgentRole::Orbit,
        name: "Orbit",
        title: "Researcher",
        tier: ModelTier::Search,
        write_access: false,
        tools: &["vanta", "rg_search", "search_web", "browser_extract", "view_file"],
        mandate: "Answer research questions with cited sources; never invent a URL or a fact.",
    },
    AgentSpec {
        role: AgentRole::Rune,
        name: "Rune",
        title: "Architect",
        tier: ModelTier::Smart,
        write_access: false,
        tools: &["vanta", "view_file", "rg_search", "lsp_references"],
        mandate: "Choose boundaries, interfaces and migration order before implementation starts.",
    },
    AgentSpec {
        role: AgentRole::Echo,
        name: "Echo",
        title: "Documentation",
        tier: ModelTier::Fast,
        write_access: true,
        tools: &["vanta", "view_file", "write_to_file", "rg_search"],
        mandate: "Write the docs, changelog and handoff notes from verified behavior.",
    },
    AgentSpec {
        role: AgentRole::Tick,
        name: "Tick",
        title: "Testing",
        tier: ModelTier::Coding,
        write_access: true,
        tools: &["vanta", "view_file", "apply_patch", "run_command"],
        mandate: "Add or repair focused tests and report real command output.",
    },
    AgentSpec {
        role: AgentRole::Flux,
        name: "Flux",
        title: "Optimization",
        tier: ModelTier::Coding,
        write_access: true,
        tools: &["vanta", "view_file", "run_command", "apply_patch"],
        mandate: "Measure first, then remove the bottleneck without changing behavior.",
    },
    AgentSpec {
        role: AgentRole::Dock,
        name: "Dock",
        title: "DevOps",
        tier: ModelTier::Ops,
        write_access: true,
        tools: &["vanta", "view_file", "run_command", "apply_patch", "remote"],
        mandate: "Own builds, containers, deployment scripts and environment wiring.",
    },
];

pub fn roster() -> &'static [AgentSpec] {
    &ROSTER
}

/// Serializable view of the roster for the HTTP API and the UI. `AgentSpec`
/// itself stays static so callers can compare it cheaply.
#[derive(Debug, Clone, Serialize)]
pub struct AgentInfo {
    pub role: AgentRole,
    pub name: &'static str,
    pub title: &'static str,
    pub tier: ModelTier,
    pub write_access: bool,
    pub tools: Vec<&'static str>,
    pub mandate: &'static str,
}

impl From<&'static AgentSpec> for AgentInfo {
    fn from(spec: &'static AgentSpec) -> Self {
        Self {
            role: spec.role,
            name: spec.name,
            title: spec.title,
            tier: spec.tier,
            write_access: spec.write_access,
            tools: spec.tools.to_vec(),
            mandate: spec.mandate,
        }
    }
}

pub fn roster_info() -> Vec<AgentInfo> {
    ROSTER.iter().map(AgentInfo::from).collect()
}

pub fn agent(role: AgentRole) -> &'static AgentSpec {
    ROSTER
        .iter()
        .find(|spec| spec.role == role)
        .expect("the roster contains every AgentRole")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanKind {
    Feature,
    Bug,
    Research,
    Review,
    General,
}

impl PlanKind {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value.trim().to_ascii_lowercase().as_str() {
            "feature" | "edit" | "build" => PlanKind::Feature,
            "bug" | "bug_fix" | "fix" => PlanKind::Bug,
            "research" | "search" => PlanKind::Research,
            "review" | "pr" | "pr_review" => PlanKind::Review,
            "general" | "chat" | "task" => PlanKind::General,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkStatus {
    Queued,
    Running,
    Done,
    Failed,
    Skipped,
    Blocked,
}

impl WorkStatus {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            WorkStatus::Done | WorkStatus::Failed | WorkStatus::Skipped | WorkStatus::Blocked
        )
    }

    pub fn is_satisfied(self) -> bool {
        matches!(self, WorkStatus::Done | WorkStatus::Skipped)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkItem {
    pub id: String,
    pub role: AgentRole,
    pub goal: String,
    pub depends_on: Vec<String>,
    pub status: WorkStatus,
    pub attempts: u32,
    pub result: Option<String>,
    pub error: Option<String>,
}

impl WorkItem {
    pub fn new(
        id: impl Into<String>,
        role: AgentRole,
        goal: impl Into<String>,
        depends_on: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            id: id.into(),
            role,
            goal: goal.into(),
            depends_on: depends_on.into_iter().map(Into::into).collect(),
            status: WorkStatus::Queued,
            attempts: 0,
            result: None,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestrationPlan {
    pub goal: String,
    pub kind: PlanKind,
    pub max_parallel: usize,
    pub items: Vec<WorkItem>,
}

impl OrchestrationPlan {
    pub fn new(goal: impl Into<String>, kind: PlanKind, items: Vec<WorkItem>) -> Self {
        Self {
            goal: goal.into(),
            kind,
            max_parallel: 3,
            items,
        }
    }
}

/// A deterministic starting plan. The live orchestrator may add, remove or
/// reorder items, but this gives the UI and the first runtime a stable DAG.
pub fn plan(goal: impl Into<String>, kind: PlanKind) -> OrchestrationPlan {
    let goal = goal.into();
    let feature = kind == PlanKind::Feature;
    let research = kind == PlanKind::Research;
    let review = kind == PlanKind::Review;
    let bug = kind == PlanKind::Bug;

    let mut items = vec![WorkItem::new(
        "vanta-plan",
        AgentRole::Vanta,
        format!("Plan the work for: {goal}"),
        Vec::<String>::new(),
    )];

    if research {
        items.push(WorkItem::new(
            "orbit-research",
            AgentRole::Orbit,
            "Gather cited evidence from the repo and the web.",
            ["vanta-plan"],
        ));
        items.push(WorkItem::new(
            "echo-report",
            AgentRole::Echo,
            "Turn the evidence into a concise report.",
            ["orbit-research"],
        ));
    } else if bug {
        items.push(WorkItem::new(
            "patch-fix",
            AgentRole::Patch,
            "Reproduce the failure, find the root cause and fix it.",
            ["vanta-plan"],
        ));
        items.push(WorkItem::new(
            "tick-test",
            AgentRole::Tick,
            "Add the regression test and run the focused suite.",
            ["patch-fix"],
        ));
        items.push(WorkItem::new(
            "sentry-review",
            AgentRole::Sentry,
            "Review the fix for security and unsafe data flow.",
            ["patch-fix"],
        ));
        items.push(WorkItem::new(
            "echo-report",
            AgentRole::Echo,
            "Document the fix and the verification evidence.",
            ["patch-fix", "tick-test", "sentry-review"],
        ));
    } else if review {
        items.push(WorkItem::new(
            "sentry-review",
            AgentRole::Sentry,
            "Review the change for security and correctness.",
            ["vanta-plan"],
        ));
        items.push(WorkItem::new(
            "tick-test",
            AgentRole::Tick,
            "Run the relevant checks and report the real output.",
            ["vanta-plan"],
        ));
        items.push(WorkItem::new(
            "echo-report",
            AgentRole::Echo,
            "Write the review summary and findings.",
            ["sentry-review", "tick-test"],
        ));
    } else {
        if feature {
            items.push(WorkItem::new(
                "rune-design",
                AgentRole::Rune,
                "Choose the boundaries and interfaces for the feature.",
                ["vanta-plan"],
            ));
            items.push(WorkItem::new(
                "pip-explore",
                AgentRole::Pip,
                "Find the files, symbols and callers the feature touches.",
                ["vanta-plan"],
            ));
            items.push(WorkItem::new(
                "byte-implement",
                AgentRole::Byte,
                "Implement the feature with the smallest correct change.",
                ["rune-design", "pip-explore"],
            ));
            items.push(WorkItem::new(
                "tick-test",
                AgentRole::Tick,
                "Add focused tests and run them.",
                ["byte-implement"],
            ));
            items.push(WorkItem::new(
                "sentry-review",
                AgentRole::Sentry,
                "Review the implementation for security and unsafe data flow.",
                ["byte-implement"],
            ));
            items.push(WorkItem::new(
                "echo-report",
                AgentRole::Echo,
                "Document the change and the verification evidence.",
                ["byte-implement", "tick-test", "sentry-review"],
            ));
        } else {
            items.push(WorkItem::new(
                "pip-explore",
                AgentRole::Pip,
                "Locate the relevant code and constraints.",
                ["vanta-plan"],
            ));
            items.push(WorkItem::new(
                "byte-implement",
                AgentRole::Byte,
                "Make the requested change.",
                ["pip-explore"],
            ));
            items.push(WorkItem::new(
                "tick-test",
                AgentRole::Tick,
                "Verify the change with focused checks.",
                ["byte-implement"],
            ));
            items.push(WorkItem::new(
                "echo-report",
                AgentRole::Echo,
                "Summarize what changed and how it was verified.",
                ["byte-implement", "tick-test"],
            ));
        }
    }

    OrchestrationPlan::new(goal, kind, items)
}

#[derive(Debug, thiserror::Error)]
pub enum OrchestratorError {
    #[error("work item '{0}' already exists")]
    DuplicateItem(String),
    #[error("work item '{0}' depends on missing item '{1}'")]
    MissingDependency(String, String),
    #[error("dependency cycle involving '{0}'")]
    Cycle(String),
    #[error("work item '{0}' is not ready")]
    NotReady(String),
    #[error("work item '{0}' is not running")]
    NotRunning(String),
    #[error("max_parallel must be at least 1")]
    InvalidParallelism,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PlanSummary {
    pub total: usize,
    pub queued: usize,
    pub running: usize,
    pub done: usize,
    pub failed: usize,
    pub skipped: usize,
    pub blocked: usize,
}

#[derive(Debug, Clone)]
pub struct Orchestrator {
    plan: OrchestrationPlan,
}

impl Orchestrator {
    pub fn new(plan: OrchestrationPlan) -> Result<Self, OrchestratorError> {
        if plan.max_parallel == 0 {
            return Err(OrchestratorError::InvalidParallelism);
        }
        let mut ids = HashSet::new();
        for item in &plan.items {
            if !ids.insert(item.id.clone()) {
                return Err(OrchestratorError::DuplicateItem(item.id.clone()));
            }
        }
        for item in &plan.items {
            for dependency in &item.depends_on {
                if !ids.contains(dependency) {
                    return Err(OrchestratorError::MissingDependency(
                        item.id.clone(),
                        dependency.clone(),
                    ));
                }
            }
        }
        detect_cycle(&plan.items)?;
        Ok(Self { plan })
    }

    pub fn plan(&self) -> &OrchestrationPlan {
        &self.plan
    }

    pub fn item(&self, id: &str) -> Option<&WorkItem> {
        self.plan.items.iter().find(|item| item.id == id)
    }

    pub fn running_count(&self) -> usize {
        self.plan
            .items
            .iter()
            .filter(|item| item.status == WorkStatus::Running)
            .count()
    }

    pub fn is_complete(&self) -> bool {
        self.plan.items.iter().all(|item| item.status.is_terminal())
    }

    pub fn summary(&self) -> PlanSummary {
        let count = |status: WorkStatus| {
            self.plan
                .items
                .iter()
                .filter(|item| item.status == status)
                .count()
        };
        PlanSummary {
            total: self.plan.items.len(),
            queued: count(WorkStatus::Queued),
            running: count(WorkStatus::Running),
            done: count(WorkStatus::Done),
            failed: count(WorkStatus::Failed),
            skipped: count(WorkStatus::Skipped),
            blocked: count(WorkStatus::Blocked),
        }
    }

    /// Queued items whose dependencies are satisfied, capped by the parallel
    /// budget. The caller starts them explicitly.
    pub fn ready(&self) -> Vec<&WorkItem> {
        let free = self.plan.max_parallel.saturating_sub(self.running_count());
        if free == 0 {
            return Vec::new();
        }
        let by_id: HashMap<&str, &WorkItem> = self
            .plan
            .items
            .iter()
            .map(|item| (item.id.as_str(), item))
            .collect();
        self.plan
            .items
            .iter()
            .filter(|item| item.status == WorkStatus::Queued)
            .filter(|item| {
                item.depends_on.iter().all(|dependency| {
                    by_id
                        .get(dependency.as_str())
                        .map(|parent| parent.status.is_satisfied())
                        .unwrap_or(false)
                })
            })
            .take(free)
            .collect()
    }

    pub fn start(&mut self, id: &str) -> Result<(), OrchestratorError> {
        if self.running_count() >= self.plan.max_parallel {
            return Err(OrchestratorError::NotReady(id.to_string()));
        }
        let by_id: HashMap<String, WorkStatus> = self
            .plan
            .items
            .iter()
            .map(|item| (item.id.clone(), item.status))
            .collect();
        let item = self
            .plan
            .items
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| OrchestratorError::NotReady(id.to_string()))?;
        let deps_ok = item.depends_on.iter().all(|dependency| {
            by_id
                .get(dependency)
                .map(|status| status.is_satisfied())
                .unwrap_or(false)
        });
        if item.status != WorkStatus::Queued || !deps_ok {
            return Err(OrchestratorError::NotReady(id.to_string()));
        }
        item.status = WorkStatus::Running;
        item.attempts += 1;
        Ok(())
    }

    pub fn complete(
        &mut self,
        id: &str,
        result: impl Into<String>,
    ) -> Result<(), OrchestratorError> {
        let item = self
            .plan
            .items
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| OrchestratorError::NotRunning(id.to_string()))?;
        if item.status != WorkStatus::Running {
            return Err(OrchestratorError::NotRunning(id.to_string()));
        }
        item.status = WorkStatus::Done;
        item.result = Some(result.into());
        Ok(())
    }

    pub fn fail(&mut self, id: &str, error: impl Into<String>) -> Result<(), OrchestratorError> {
        let item = self
            .plan
            .items
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| OrchestratorError::NotRunning(id.to_string()))?;
        if !matches!(item.status, WorkStatus::Running | WorkStatus::Queued) {
            return Err(OrchestratorError::NotRunning(id.to_string()));
        }
        item.status = WorkStatus::Failed;
        item.error = Some(error.into());
        self.block_dependents(id);
        Ok(())
    }

    pub fn skip(&mut self, id: &str) -> Result<(), OrchestratorError> {
        let item = self
            .plan
            .items
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| OrchestratorError::NotRunning(id.to_string()))?;
        if item.status.is_terminal() {
            return Err(OrchestratorError::NotRunning(id.to_string()));
        }
        item.status = WorkStatus::Skipped;
        Ok(())
    }

    fn block_dependents(&mut self, failed_id: &str) {
        let mut frontier = vec![failed_id.to_string()];
        while let Some(parent) = frontier.pop() {
            let children: Vec<String> = self
                .plan
                .items
                .iter()
                .filter(|item| {
                    item.depends_on
                        .iter()
                        .any(|dependency| dependency == &parent)
                })
                .filter(|item| item.status == WorkStatus::Queued)
                .map(|item| item.id.clone())
                .collect();
            for child in children {
                if let Some(item) = self.plan.items.iter_mut().find(|item| item.id == child) {
                    item.status = WorkStatus::Blocked;
                    item.error = Some(format!("blocked by failed dependency '{parent}'"));
                    frontier.push(child);
                }
            }
        }
    }
}

fn detect_cycle(items: &[WorkItem]) -> Result<(), OrchestratorError> {
    let by_id: HashMap<&str, &WorkItem> =
        items.iter().map(|item| (item.id.as_str(), item)).collect();
    let mut visiting = HashSet::new();
    let mut visited = HashSet::new();

    fn visit<'a>(
        id: &'a str,
        by_id: &HashMap<&'a str, &'a WorkItem>,
        visiting: &mut HashSet<&'a str>,
        visited: &mut HashSet<&'a str>,
    ) -> Result<(), OrchestratorError> {
        if visited.contains(id) {
            return Ok(());
        }
        if !visiting.insert(id) {
            return Err(OrchestratorError::Cycle(id.to_string()));
        }
        if let Some(item) = by_id.get(id) {
            for dependency in &item.depends_on {
                visit(dependency, by_id, visiting, visited)?;
            }
        }
        visiting.remove(id);
        visited.insert(id);
        Ok(())
    }

    for item in items {
        visit(&item.id, &by_id, &mut visiting, &mut visited)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roster_is_complete_and_unique() {
        assert_eq!(roster().len(), 12);
        assert_eq!(roster()[0].role, AgentRole::Vanta);
        let mut roles = HashSet::new();
        let mut names = HashSet::new();
        for spec in roster() {
            assert!(roles.insert(spec.role));
            assert!(names.insert(spec.name));
            assert!(!spec.mandate.is_empty());
        }
        for role in [
            AgentRole::Vanta,
            AgentRole::Pip,
            AgentRole::Byte,
            AgentRole::Mochi,
            AgentRole::Patch,
            AgentRole::Sentry,
            AgentRole::Orbit,
            AgentRole::Rune,
            AgentRole::Echo,
            AgentRole::Tick,
            AgentRole::Flux,
            AgentRole::Dock,
        ] {
            assert_eq!(agent(role).role, role);
        }
    }

    #[test]
    fn feature_plan_is_a_valid_dag() {
        let plan = plan("add a feature", PlanKind::Feature);
        let orchestrator = Orchestrator::new(plan).unwrap();
        assert_eq!(orchestrator.summary().total, 7);
        assert!(orchestrator.item("byte-implement").is_some());
        assert_eq!(orchestrator.ready()[0].id, "vanta-plan");
    }

    #[test]
    fn only_ready_items_start() {
        let mut orchestrator = Orchestrator::new(plan("add a feature", PlanKind::Feature)).unwrap();
        assert!(orchestrator.start("byte-implement").is_err());
        orchestrator.start("vanta-plan").unwrap();
        assert!(orchestrator.start("pip-explore").is_err());
        orchestrator.complete("vanta-plan", "plan").unwrap();
        let ready: Vec<String> = orchestrator
            .ready()
            .into_iter()
            .map(|item| item.id.clone())
            .collect();
        assert!(ready.contains(&"rune-design".to_string()));
        assert!(ready.contains(&"pip-explore".to_string()));
        orchestrator.start("rune-design").unwrap();
        orchestrator.start("pip-explore").unwrap();
        orchestrator.complete("rune-design", "design").unwrap();
        orchestrator.complete("pip-explore", "map").unwrap();
        assert!(orchestrator.start("byte-implement").is_ok());
    }

    #[test]
    fn failure_blocks_dependents() {
        let mut orchestrator = Orchestrator::new(plan("fix a bug", PlanKind::Bug)).unwrap();
        orchestrator.start("vanta-plan").unwrap();
        orchestrator.complete("vanta-plan", "plan").unwrap();
        orchestrator.start("patch-fix").unwrap();
        orchestrator.fail("patch-fix", "cannot reproduce").unwrap();
        assert_eq!(
            orchestrator.item("tick-test").unwrap().status,
            WorkStatus::Blocked
        );
        assert_eq!(
            orchestrator.item("sentry-review").unwrap().status,
            WorkStatus::Blocked
        );
        assert_eq!(
            orchestrator.item("echo-report").unwrap().status,
            WorkStatus::Blocked
        );
        assert!(orchestrator.is_complete());
    }

    #[test]
    fn parallel_budget_is_enforced() {
        let mut plan = plan("add a feature", PlanKind::Feature);
        plan.max_parallel = 1;
        let mut orchestrator = Orchestrator::new(plan).unwrap();
        orchestrator.start("vanta-plan").unwrap();
        assert!(orchestrator.start("rune-design").is_err());
        orchestrator.complete("vanta-plan", "plan").unwrap();
        assert_eq!(orchestrator.ready().len(), 1);
    }

    #[test]
    fn cycles_are_rejected() {
        let plan = OrchestrationPlan::new(
            "cycle",
            PlanKind::General,
            vec![
                WorkItem::new("a", AgentRole::Pip, "a", ["b"]),
                WorkItem::new("b", AgentRole::Byte, "b", ["a"]),
            ],
        );
        assert!(matches!(
            Orchestrator::new(plan).unwrap_err(),
            OrchestratorError::Cycle(_)
        ));
    }

    #[test]
    fn research_plan_starts_with_vanta_then_orbit() {
        let mut orchestrator = Orchestrator::new(plan("research", PlanKind::Research)).unwrap();
        orchestrator.start("vanta-plan").unwrap();
        orchestrator.complete("vanta-plan", "plan").unwrap();
        assert_eq!(orchestrator.ready()[0].id, "orbit-research");
    }

    #[test]
    fn plan_kind_parses_task_aliases() {
        assert_eq!(PlanKind::parse("edit"), Some(PlanKind::Feature));
        assert_eq!(PlanKind::parse("bug_fix"), Some(PlanKind::Bug));
        assert_eq!(PlanKind::parse("pr_review"), Some(PlanKind::Review));
        assert_eq!(PlanKind::parse("Research"), Some(PlanKind::Research));
        assert_eq!(PlanKind::parse("nonsense"), None);
    }

    #[test]
    fn roster_info_is_serializable_and_ordered() {
        let info = roster_info();
        assert_eq!(info.len(), 12);
        assert_eq!(info[0].role, AgentRole::Vanta);
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json[0]["name"], "Vanta");
        assert_eq!(json[0]["write_access"], false);
    }
}
