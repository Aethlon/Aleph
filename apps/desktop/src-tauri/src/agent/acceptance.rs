//! Acceptance contracts and completion gates.
//!
//! The model's own claim that a task is done is not evidence. This module
//! derives a small, deterministic contract from the request, classifies the
//! task along several axes, and evaluates the contract against independent
//! observations the loop already has (post-turn verification, the changed-file
//! list, static scaling suspects). Only an explicit workspace restriction or
//! an explicitly requested test suite can veto completion; everything the loop
//! cannot establish is reported as unknown instead of guessed.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequirementKind {
    Functional,
    Tests,
    Performance,
    Compatibility,
    Security,
    Workspace,
    EdgeCase,
}

impl RequirementKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Functional => "functional",
            Self::Tests => "tests",
            Self::Performance => "performance",
            Self::Compatibility => "compatibility",
            Self::Security => "security",
            Self::Workspace => "workspace",
            Self::EdgeCase => "edge_case",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequirementStatus {
    #[default]
    Pending,
    Verified,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Requirement {
    pub id: String,
    pub kind: RequirementKind,
    pub text: String,
    /// A critical failure blocks completion. Unknown is never critical.
    pub critical: bool,
    pub status: RequirementStatus,
    pub evidence: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbidden: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcceptanceContract {
    pub requirements: Vec<Requirement>,
}

impl AcceptanceContract {
    /// Compact, user-visible summary: kind and status only, never prompt text.
    pub fn summary(&self) -> Vec<serde_json::Value> {
        self.requirements
            .iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.id,
                    "kind": r.kind.as_str(),
                    "critical": r.critical,
                    "status": r.status,
                })
            })
            .collect()
    }

    pub fn blocking(&self) -> Vec<&Requirement> {
        self.requirements
            .iter()
            .filter(|r| r.critical && r.status == RequirementStatus::Failed)
            .collect()
    }
}

/// Split on sentence boundaries without breaking `service.py`: a period only
/// ends a clause when whitespace or the end of the text follows it.
fn clauses(goal: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = goal.chars().peekable();
    while let Some(c) = chars.next() {
        let boundary = match c {
            '\n' | ';' => true,
            '.' => chars.peek().map_or(true, |next| next.is_whitespace()),
            _ => false,
        };
        if boundary {
            out.push(std::mem::take(&mut current).trim().to_string());
        } else {
            current.push(c);
        }
    }
    out.push(current.trim().to_string());
    out.retain(|clause| !clause.is_empty());
    out
}

const ALLOW_CUES: &[&str] = &[
    "only change",
    "only modify",
    "only edit",
    "only touch",
    "only update",
    "restrict changes to",
    "restricted to",
];
const DENY_CUES: &[&str] = &[
    "do not change",
    "don't change",
    "do not modify",
    "don't modify",
    "do not edit",
    "don't edit",
    "do not touch",
    "don't touch",
    "never modify",
    "never change",
    "without changing",
    "without modifying",
];

/// A token that names a source file or a directory, never a wildcard.
fn path_token(token: &str) -> Option<String> {
    let trimmed = token.trim_matches(|c: char| {
        matches!(
            c,
            ',' | ';' | ':' | '(' | ')' | '"' | '\'' | '`' | '[' | ']'
        )
    });
    if trimmed.is_empty() || trimmed.len() > 200 {
        return None;
    }
    let is_dir = trimmed.ends_with('/');
    let core = trimmed.trim_end_matches('/');
    if core.is_empty()
        || core.starts_with('/')
        || core.contains("..")
        || !core
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
    {
        return None;
    }
    let lower = core.to_ascii_lowercase();
    let has_extension = [
        "py", "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "go", "java", "kt", "kts", "toml",
        "json", "md", "css", "html", "sql", "sh", "ps1",
    ]
    .iter()
    .any(|ext| lower.ends_with(&format!(".{ext}")));
    if !is_dir && !has_extension {
        return None;
    }
    Some(if is_dir {
        format!("{core}/")
    } else {
        core.to_string()
    })
}

fn paths_in(clause: &str) -> Vec<String> {
    let mut out: Vec<String> = clause.split_whitespace().filter_map(path_token).collect();
    out.sort();
    out.dedup();
    out
}

fn workspace_requirement(goal: &str) -> Option<Requirement> {
    let mut allowed = Vec::new();
    let mut forbidden = Vec::new();
    for clause in clauses(goal) {
        let lower = clause.to_lowercase();
        if ALLOW_CUES.iter().any(|cue| lower.contains(cue)) {
            allowed.extend(paths_in(&clause));
        } else if DENY_CUES.iter().any(|cue| lower.contains(cue)) {
            forbidden.extend(paths_in(&clause));
        }
    }
    allowed.sort();
    allowed.dedup();
    forbidden.sort();
    forbidden.dedup();
    if allowed.is_empty() && forbidden.is_empty() {
        return None;
    }
    let text = if allowed.is_empty() {
        "Do not touch the named paths".to_string()
    } else {
        format!("Only touch {}", allowed.join(", "))
    };
    Some(Requirement {
        id: String::new(),
        kind: RequirementKind::Workspace,
        text,
        critical: true,
        status: RequirementStatus::Pending,
        evidence: String::new(),
        allowed,
        forbidden,
    })
}

fn wants_tests(g: &str) -> bool {
    [
        "add tests",
        "add a test",
        "write tests",
        "regression test",
        "unit test",
        "unittest",
        "pytest",
        "test coverage",
        "test_*.py",
    ]
    .iter()
    .any(|cue| g.contains(cue))
}

/// Deterministic contract extraction: cue matching only, no model call.
pub fn extract(goal: &str) -> AcceptanceContract {
    let g = goal.to_lowercase();
    let has = |cues: &[&str]| cues.iter().any(|cue| g.contains(cue));
    let mut requirements: Vec<Requirement> = Vec::new();
    let mut push = |kind: RequirementKind, text: &str, critical: bool| {
        requirements.push(Requirement {
            id: String::new(),
            kind,
            text: text.to_string(),
            critical,
            status: RequirementStatus::Pending,
            evidence: String::new(),
            allowed: Vec::new(),
            forbidden: Vec::new(),
        });
    };
    push(
        RequirementKind::Functional,
        "Complete the requested change",
        true,
    );
    if wants_tests(&g) {
        push(
            RequirementKind::Tests,
            "Add or update regression tests",
            true,
        );
    }
    if has(&[
        "performance",
        "complexity",
        "o(n",
        "efficient",
        "efficiency",
        "scale",
        "scalab",
        "large input",
        "quadratic",
        "fast enough",
    ]) {
        push(
            RequirementKind::Performance,
            "Keep algorithmic cost proportionate to input size",
            false,
        );
    }
    if has(&[
        "preserve",
        "backward",
        "public api",
        "compatib",
        "same api",
        "without breaking",
    ]) {
        push(
            RequirementKind::Compatibility,
            "Preserve the existing public API and behavior",
            true,
        );
    }
    if has(&[
        "security",
        "auth",
        "permission",
        "secret",
        "inject",
        "crypto",
        "sanitize",
    ]) {
        push(
            RequirementKind::Security,
            "Do not weaken a security boundary",
            true,
        );
    }
    if has(&[
        "concurrent",
        "race",
        "restart",
        "corrupt",
        "boundary",
        "edge case",
        "overflow",
        "deadlock",
        "idempot",
        "crash",
        "partial",
    ]) {
        push(
            RequirementKind::EdgeCase,
            "Cover the named boundary, restart and concurrency cases",
            false,
        );
    }
    if let Some(workspace) = workspace_requirement(goal) {
        requirements.push(workspace);
    }
    for (index, requirement) in requirements.iter_mut().enumerate() {
        requirement.id = format!("REQ-{}", index + 1);
    }
    AcceptanceContract { requirements }
}

/// Project-relative form of a changed path, for comparing against a
/// restriction written relative to the project root.
pub fn relative_path(root: &str, path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let root = root.replace('\\', "/");
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return normalized;
    }
    normalized
        .strip_prefix(&format!("{root}/"))
        .unwrap_or(&normalized)
        .to_string()
}

/// Whether a path is a test file by conventional naming, never by content.
pub fn is_test_file(path: &str) -> bool {
    let p = path.replace('\\', "/");
    let name = p.rsplit('/').next().unwrap_or(&p);
    name.starts_with("test_")
        || name.ends_with("_test.py")
        || name.contains(".test.")
        || name.contains(".spec.")
        || p.split('/')
            .any(|part| part == "tests" || part == "__tests__")
}

/// Harness-owned logs and journals are not the agent's changes.
pub fn is_harness_artifact(path: &str) -> bool {
    let p = path.replace('\\', "/");
    p.starts_with(".haru/") || p.contains("/.haru/")
}

fn same_path(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn under_path(path: &str, prefix: &str) -> bool {
    if cfg!(windows) {
        path.to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
    } else {
        path.starts_with(prefix)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Evidence<'a> {
    /// Paths the run changed, in report order.
    pub changed: &'a [String],
    /// `None` means verification was skipped or unavailable.
    pub verification: Option<bool>,
    /// Static scaling suspects found in the changed sources.
    pub complexity_suspects: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GateDecision {
    pub proceed: bool,
    pub blocking: Vec<String>,
    pub warnings: Vec<String>,
    pub summary: String,
}

/// Evaluate the contract against this run's evidence, updating each
/// requirement's status. Only critical failures block; unknowns warn.
pub fn gate(contract: &mut AcceptanceContract, evidence: &Evidence<'_>) -> GateDecision {
    let tests_required = contract
        .requirements
        .iter()
        .any(|r| r.kind == RequirementKind::Tests);
    let tests_changed = evidence.changed.iter().any(|path| is_test_file(path));
    for requirement in &mut contract.requirements {
        match requirement.kind {
            RequirementKind::Workspace => {
                let mut violations = Vec::new();
                for path in evidence.changed {
                    let p = path.replace('\\', "/");
                    if is_harness_artifact(&p) {
                        continue;
                    }
                    if requirement
                        .forbidden
                        .iter()
                        .any(|f| same_path(&p, f) || (f.ends_with('/') && under_path(&p, f)))
                    {
                        violations.push(format!("{p} is forbidden"));
                        continue;
                    }
                    if requirement.allowed.is_empty() {
                        continue;
                    }
                    let allowed = requirement
                        .allowed
                        .iter()
                        .any(|a| same_path(&p, a) || (a.ends_with('/') && under_path(&p, a)))
                        || (tests_required && is_test_file(&p));
                    if !allowed {
                        violations.push(format!("{p} is outside the allowed paths"));
                    }
                }
                if violations.is_empty() {
                    requirement.status = RequirementStatus::Verified;
                    requirement.evidence = "changed paths respect the restriction".to_string();
                } else {
                    requirement.status = RequirementStatus::Failed;
                    requirement.evidence = violations.join("; ");
                }
            }
            RequirementKind::Tests => {
                if tests_changed {
                    requirement.status = RequirementStatus::Verified;
                    requirement.evidence = "a test file changed".to_string();
                } else {
                    requirement.status = RequirementStatus::Failed;
                    requirement.evidence = "no test file changed".to_string();
                }
            }
            RequirementKind::Functional => match evidence.verification {
                Some(true) => {
                    requirement.status = RequirementStatus::Verified;
                    requirement.evidence = "post-turn verification passed".to_string();
                }
                Some(false) => {
                    requirement.status = RequirementStatus::Failed;
                    requirement.evidence = "post-turn verification failed".to_string();
                }
                None => {
                    requirement.status = RequirementStatus::Unknown;
                    requirement.evidence =
                        "no applicable validator ran for this change".to_string();
                }
            },
            RequirementKind::Performance => {
                requirement.status = RequirementStatus::Unknown;
                requirement.evidence = if evidence.complexity_suspects > 0 {
                    format!(
                        "{} static scaling suspect(s); no scaling measurement",
                        evidence.complexity_suspects
                    )
                } else {
                    "no scaling measurement was taken".to_string()
                };
            }
            _ => {
                requirement.status = RequirementStatus::Unknown;
                requirement.evidence = "not independently checkable from this run".to_string();
            }
        }
    }
    let mut blocking = Vec::new();
    let mut warnings = Vec::new();
    for requirement in &contract.requirements {
        match requirement.status {
            RequirementStatus::Failed if requirement.critical => blocking.push(format!(
                "{}: {}",
                requirement.kind.as_str(),
                requirement.evidence
            )),
            RequirementStatus::Unknown => warnings.push(format!(
                "{}: {}",
                requirement.kind.as_str(),
                requirement.evidence
            )),
            _ => {}
        }
    }
    let verified = contract
        .requirements
        .iter()
        .filter(|r| r.status == RequirementStatus::Verified)
        .count();
    GateDecision {
        proceed: blocking.is_empty(),
        summary: format!(
            "{verified}/{} requirement(s) verified, {} unknown, {} blocking",
            contract.requirements.len(),
            contract
                .requirements
                .iter()
                .filter(|r| r.status == RequirementStatus::Unknown)
                .count(),
            blocking.len()
        ),
        blocking,
        warnings,
    }
}

/// Multi-dimensional task profile. One label cannot describe a production
/// incident, so intent, domain, size, languages, required work and risks are
/// kept separately.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskProfile {
    pub intent: String,
    pub domain: String,
    pub complexity: String,
    pub languages: Vec<String>,
    pub requires: Vec<String>,
    pub risks: Vec<String>,
    pub confidence: f64,
}

fn complexity_rank(level: &str) -> u8 {
    match level {
        "critical" => 3,
        "high" => 2,
        "medium" => 1,
        _ => 0,
    }
}

fn escalate(profile: &mut TaskProfile, level: &str) {
    if complexity_rank(level) > complexity_rank(&profile.complexity) {
        profile.complexity = level.to_string();
    }
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|item| item == value) {
        list.push(value.to_string());
    }
}

fn language_for(path: &str) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();
    let table = [
        (".py", "python"),
        (".rs", "rust"),
        (".tsx", "typescript"),
        (".ts", "typescript"),
        (".jsx", "javascript"),
        (".mjs", "javascript"),
        (".js", "javascript"),
        (".go", "go"),
        (".java", "java"),
        (".kt", "kotlin"),
    ];
    table
        .iter()
        .find(|(extension, _)| lower.ends_with(extension))
        .map(|(_, language)| *language)
}

/// Deterministic hybrid classification from the request alone. Repository
/// observations refine it later through [`observe`].
pub fn classify(goal: &str) -> TaskProfile {
    let g = goal.to_lowercase();
    let has = |cues: &[&str]| cues.iter().any(|cue| g.contains(cue));

    let intent = if has(&[
        "fix",
        "repair",
        "bug",
        "broken",
        "failing",
        "incident",
        "regression",
        "resolve",
    ]) {
        "repair"
    } else if has(&["review", "audit"]) {
        "review"
    } else if has(&["research", "compare", "investigate", "look up"]) {
        "research"
    } else if has(&[
        "explain",
        "what is",
        "why",
        "how does",
        "describe",
        "summarize",
    ]) {
        "answer"
    } else if has(&["build", "implement", "add ", "create"]) {
        "build"
    } else {
        "execute"
    };

    let domain = if has(&[
        "concurr",
        "race condition",
        "deadlock",
        "thread",
        "lock",
        "atomic",
        "parallel",
    ]) {
        "concurrency"
    } else if has(&[
        "sql",
        "sqlite",
        "postgres",
        "database",
        "transaction",
        "query",
    ]) {
        "database"
    } else if has(&[
        "parse", "parser", "protocol", "binary", "codec", "stream", "frame", "checksum",
    ]) {
        "parsing"
    } else if has(&[
        "auth",
        "security",
        "secret",
        "permission",
        "inject",
        "crypto",
        "sanitize",
    ]) {
        "security"
    } else if has(&["react", "css", "ui", "component", "tailwind", "frontend"]) {
        "frontend"
    } else if has(&[
        "ledger", "billing", "account", "balance", "invoice", "payment",
    ]) {
        "data"
    } else {
        "general"
    };

    let mut score = 0i32;
    if goal.len() > 400 {
        score += 1;
    }
    if has(&[
        "multi-file",
        "multiple files",
        "refactor",
        "migration",
        "protocol",
        "concurrency",
        "race",
        "security",
        "complex",
        "large",
    ]) {
        score += 2;
    }
    if has(&[
        "critical",
        "production incident",
        "data loss",
        "corrupt",
        "deadlock",
        "race condition",
    ]) {
        score += 2;
    }
    let complexity = match score {
        0 | 1 => "low",
        2 | 3 => "medium",
        4 | 5 => "high",
        _ => "critical",
    };

    let mut requires = Vec::new();
    if intent == "repair" {
        push_unique(&mut requires, "investigate_root_cause");
    }
    if wants_tests(&g) {
        push_unique(&mut requires, "regression_tests");
    }
    if domain == "concurrency" {
        push_unique(&mut requires, "concurrency_test");
    }
    if has(&["preserve", "public api", "backward", "compatib"]) {
        push_unique(&mut requires, "preserve_api");
    }
    if has(&["performance", "complexity", "scale", "efficient"]) {
        push_unique(&mut requires, "scaling_test");
    }
    if !workspace_requirement(goal)
        .map(|r| r.allowed)
        .unwrap_or_default()
        .is_empty()
    {
        push_unique(&mut requires, "workspace_restriction");
    }

    let mut risks = Vec::new();
    match domain {
        "concurrency" => {
            push_unique(&mut risks, "race_condition");
            push_unique(&mut risks, "nondeterminism");
        }
        "database" => {
            push_unique(&mut risks, "data_corruption");
            push_unique(&mut risks, "transaction_atomicity");
        }
        "parsing" => {
            push_unique(&mut risks, "boundary_condition");
            push_unique(&mut risks, "malformed_input");
        }
        "security" => {
            push_unique(&mut risks, "privilege_escalation");
            push_unique(&mut risks, "secret_leakage");
        }
        "data" => {
            push_unique(&mut risks, "history_consistency");
            push_unique(&mut risks, "double_counting");
        }
        "frontend" => push_unique(&mut risks, "layout_regression"),
        _ => {}
    }
    if has(&["restart", "resume", "crash"]) {
        push_unique(&mut risks, "restart_safety");
    }
    if has(&[
        "large input",
        "performance",
        "complexity",
        "scale",
        "quadratic",
    ]) {
        push_unique(&mut risks, "algorithmic_complexity");
    }

    let mut languages = Vec::new();
    for (cues, language) in [
        (&["python", "pytest", "unittest"][..], "python"),
        (&["rust", "cargo"][..], "rust"),
        (&["typescript", "react", "tsx"][..], "typescript"),
        (&["javascript", "node"][..], "javascript"),
        (&["golang", " go "][..], "go"),
        (&["sql", "sqlite", "postgres"][..], "sql"),
    ] {
        if has(cues) {
            push_unique(&mut languages, language);
        }
    }
    languages.sort();

    let mut confidence: f64 = 0.55;
    if domain != "general" {
        confidence += 0.15;
    }
    if matches!(intent, "repair" | "build") {
        confidence += 0.1;
    }
    if !requires.is_empty() {
        confidence += 0.05;
    }
    TaskProfile {
        intent: intent.to_string(),
        domain: domain.to_string(),
        complexity: complexity.to_string(),
        languages,
        requires,
        risks,
        confidence: (confidence.min(0.95) * 100.0).round() / 100.0,
    }
}

/// What the run has learned after classification.
#[derive(Debug, Clone, Copy)]
pub enum Observation<'a> {
    ChangedFiles(&'a [(String, String)]),
    FailureCategories(&'a [String]),
    ToolNames(&'a [String]),
}

/// Evidence-driven reclassification. It only refines: intent stays stable for
/// the run, and complexity never decreases from late evidence.
pub fn observe(profile: &mut TaskProfile, observation: Observation<'_>) {
    match observation {
        Observation::ChangedFiles(files) => {
            for (path, _) in files {
                if let Some(language) = language_for(path) {
                    push_unique(&mut profile.languages, language);
                }
                if is_test_file(path) {
                    push_unique(&mut profile.requires, "regression_tests");
                }
            }
            profile.languages.sort();
            if files.len() >= 6 {
                escalate(profile, "high");
            }
        }
        Observation::FailureCategories(categories) => {
            for category in categories {
                match category.as_str() {
                    "concurrency" => {
                        push_unique(&mut profile.risks, "race_condition");
                        escalate(profile, "high");
                    }
                    "boundary_condition" => {
                        push_unique(&mut profile.risks, "boundary_condition");
                    }
                    "state_management" => {
                        push_unique(&mut profile.risks, "state_corruption");
                        escalate(profile, "high");
                    }
                    "requirement_omission" => {
                        push_unique(&mut profile.risks, "missed_requirement");
                        escalate(profile, "high");
                    }
                    _ => {}
                }
            }
        }
        Observation::ToolNames(names) => {
            if names.iter().any(|name| name.contains("delegate")) {
                push_unique(&mut profile.requires, "orchestration");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn extraction_finds_named_requirements_and_ids_are_unique() {
        let contract = extract(
            "Repair the parser. Preserve the public API. Handle corrupted and restarted streams. Add regression tests.",
        );
        let kinds: Vec<RequirementKind> = contract.requirements.iter().map(|r| r.kind).collect();
        assert!(kinds.contains(&RequirementKind::Functional));
        assert!(kinds.contains(&RequirementKind::Compatibility));
        assert!(kinds.contains(&RequirementKind::EdgeCase));
        assert!(kinds.contains(&RequirementKind::Tests));
        let ids: std::collections::HashSet<&str> = contract
            .requirements
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(ids.len(), contract.requirements.len());
    }

    #[test]
    fn only_modify_names_paths_without_breaking_file_names() {
        let contract = extract("Only modify service.py and add root-level test_*.py files.");
        let workspace = contract
            .requirements
            .iter()
            .find(|r| r.kind == RequirementKind::Workspace)
            .expect("workspace requirement");
        assert_eq!(workspace.allowed, vec!["service.py".to_string()]);
        assert!(workspace.forbidden.is_empty());
        assert!(workspace.critical);
    }

    #[test]
    fn forbidden_paths_are_separate_from_allowed_ones() {
        let contract = extract("Do not change README.md or smoke.py.");
        let workspace = contract
            .requirements
            .iter()
            .find(|r| r.kind == RequirementKind::Workspace)
            .unwrap();
        assert!(workspace.allowed.is_empty());
        assert_eq!(
            workspace.forbidden,
            vec!["README.md".to_string(), "smoke.py".to_string()]
        );
    }

    #[test]
    fn a_workspace_violation_blocks_but_harness_logs_and_tests_do_not() {
        let mut contract = extract("Only modify service.py and add regression tests.");
        let paths = changed(&["service.py", "test_service.py", ".haru/command-logs/a.log"]);
        let decision = gate(
            &mut contract,
            &Evidence {
                changed: &paths,
                verification: Some(true),
                complexity_suspects: 0,
            },
        );
        assert!(decision.proceed, "{decision:?}");

        let paths = changed(&["service.py", "other.py"]);
        let decision = gate(
            &mut contract,
            &Evidence {
                changed: &paths,
                verification: Some(true),
                complexity_suspects: 0,
            },
        );
        assert!(!decision.proceed);
        assert!(decision.blocking.iter().any(|b| b.contains("other.py")));
    }

    #[test]
    fn missing_tests_block_only_when_tests_were_requested() {
        let paths = changed(&["service.py"]);
        let mut requested = extract("Fix it and add regression tests.");
        assert!(
            !gate(
                &mut requested,
                &Evidence {
                    changed: &paths,
                    verification: Some(true),
                    complexity_suspects: 0
                }
            )
            .proceed
        );
        let mut plain = extract("Fix it.");
        assert!(
            gate(
                &mut plain,
                &Evidence {
                    changed: &paths,
                    verification: Some(true),
                    complexity_suspects: 0
                }
            )
            .proceed
        );
    }

    #[test]
    fn skipped_verification_is_unknown_not_verified() {
        let mut contract = extract("Fix the bug.");
        let paths = changed(&["a.rs"]);
        let decision = gate(
            &mut contract,
            &Evidence {
                changed: &paths,
                verification: None,
                complexity_suspects: 0,
            },
        );
        assert_eq!(contract.requirements[0].status, RequirementStatus::Unknown);
        assert!(!decision.warnings.is_empty());
    }

    #[test]
    fn scaling_suspects_are_reported_without_vetoing() {
        let mut contract = extract("Make it efficient.");
        let paths = changed(&["a.py"]);
        let decision = gate(
            &mut contract,
            &Evidence {
                changed: &paths,
                verification: Some(true),
                complexity_suspects: 3,
            },
        );
        assert!(decision.proceed);
        assert!(decision.warnings.iter().any(|w| w.contains("3 static")));
    }

    #[test]
    fn a_repair_with_concurrency_is_profiled_as_risky() {
        let profile = classify(
            "Fix the race condition in the worker pool. Add tests. Preserve the public API.",
        );
        assert_eq!(profile.intent, "repair");
        assert_eq!(profile.domain, "concurrency");
        assert_eq!(profile.complexity, "high");
        assert!(profile.requires.iter().any(|r| r == "concurrency_test"));
        assert!(profile.risks.iter().any(|r| r == "race_condition"));
        assert!(profile.confidence >= 0.8);
    }

    #[test]
    fn changed_files_add_languages_and_never_lower_complexity() {
        let mut profile = classify("Fix the parser.");
        let before = profile.complexity.clone();
        let files = vec![
            ("reader.py".to_string(), "M".to_string()),
            ("codec.ts".to_string(), "M".to_string()),
            ("test_reader.py".to_string(), "A".to_string()),
        ];
        observe(&mut profile, Observation::ChangedFiles(&files));
        assert!(profile.languages.contains(&"python".to_string()));
        assert!(profile.languages.contains(&"typescript".to_string()));
        assert!(profile.requires.iter().any(|r| r == "regression_tests"));
        assert!(complexity_rank(&profile.complexity) >= complexity_rank(&before));
    }

    #[test]
    fn failure_categories_escalate_but_do_not_downgrade() {
        let mut profile = classify("Fix the boundary bug.");
        let critical = vec!["concurrency".to_string()];
        observe(&mut profile, Observation::FailureCategories(&critical));
        assert_eq!(profile.complexity, "high");
        observe(&mut profile, Observation::FailureCategories(&[]));
        assert_eq!(profile.complexity, "high");
    }

    #[test]
    fn a_passing_mention_of_testing_is_not_a_request_for_tests() {
        let contract = extract("Explain how the test harness works.");
        assert!(!contract
            .requirements
            .iter()
            .any(|r| r.kind == RequirementKind::Tests));
        let asked = extract("Fix it and add regression tests.");
        assert!(asked
            .requirements
            .iter()
            .any(|r| r.kind == RequirementKind::Tests));
    }

    #[test]
    fn absolute_changed_paths_are_compared_relative_to_the_project() {
        assert_eq!(
            relative_path("C:/work/proj", "C:\\work\\proj\\src\\a.rs"),
            "src/a.rs"
        );
        assert_eq!(
            relative_path("C:/work/proj", "C:/elsewhere/a.rs"),
            "C:/elsewhere/a.rs"
        );
    }

    #[test]
    fn wildcards_and_parent_paths_are_not_paths() {
        assert!(path_token("test_*.py").is_none());
        assert!(path_token("../secret.py").is_none());
        assert!(path_token("C:/x.py").is_none());
        assert_eq!(path_token("src/ok.rs").as_deref(), Some("src/ok.rs"));
        assert_eq!(path_token("src/").as_deref(), Some("src/"));
    }
}
