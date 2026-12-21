//! Execution ledger: deterministic, durable accounting for one run.
//!
//! One criterion is one task. The ledger is seeded from the authorized
//! requirement revision and never invents tasks. Tool observations become
//! bounded, citeable call evidence; a mutation invalidates evidence it could no
//! longer trust (tests, commands, overlapping reads) while unrelated file and
//! artifact evidence survives. Acceptance is a gate, not a checkbox: every
//! criterion line in the answer must cite current successful calls of a kind
//! that can prove that criterion, and a failed verification blocks it.
//!
//! Pure data: no clock, no I/O, no execution loop. Raw tool arguments and
//! outputs are never stored - only derived kinds, normalized resource keys and
//! bounded identifiers. [`ExecutionLedger::to_json`] is the durable form and
//! [`ExecutionLedger::from_json`] re-validates it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use serde::{Deserialize, Serialize};

use super::signals::VerificationVerdict;
use super::tools::{declared_paths, is_parallel_read, is_write_tool};
use crate::router::{normalize_resource, resources_overlap};
use crate::swarm::tools::ToolOutcome;

/// Version of the durable snapshot shape.
pub const SNAPSHOT_VERSION: u32 = 2;
/// Criteria (tasks) one ledger can hold.
pub const MAX_TASKS: usize = 16;
/// Successful call evidence one ledger keeps; the oldest is evicted.
pub const MAX_CALLS: usize = 64;
/// Failure records kept; the oldest is evicted.
pub const MAX_FAILURES: usize = 16;
/// Citations stored per task.
pub const MAX_CITES_PER_TASK: usize = 4;
/// Normalized resource keys kept per call.
pub const MAX_PATHS: usize = 8;
/// Serialized snapshot cap, in bytes.
pub const MAX_SNAPSHOT_BYTES: usize = 256 * 1024;
/// Answer cap for [`ExecutionLedger::accept_criteria`], in bytes.
pub const MAX_ANSWER_BYTES: usize = 64 * 1024;
/// One criterion's cap, in characters.
pub const MAX_TASK_CHARS: usize = 200;
/// Owner label cap, in characters.
pub const MAX_OWNER_CHARS: usize = 80;
/// One call id's cap, in characters.
pub const MAX_CALL_ID_CHARS: usize = 64;
/// One tool name's cap, in characters.
pub const MAX_TOOL_CHARS: usize = 48;
/// Failed verifications that authorize a repair before the budget is spent.
pub const MAX_REPAIR_CYCLES: u32 = 3;
/// Cap on [`ExecutionLedger::guidance`], in bytes.
pub const MAX_GUIDANCE_BYTES: usize = 1_024;
/// Criteria listed in guidance before the list is elided.
const GUIDANCE_CRITERIA: usize = 6;
/// Calls listed in guidance before the list is elided.
const GUIDANCE_CALLS: usize = 4;
/// One criterion title's display width inside guidance, in characters.
const GUIDANCE_TITLE_CHARS: usize = 80;

/// A stable task id (`t1`, `t2`, ...). One task per criterion; ids follow the
/// authorized criterion order and are never reused.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TaskId(String);

impl TaskId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TaskId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a criterion asks for. Test criteria need real test evidence; a
/// functional criterion needs a behavior observation and is never proven by a
/// compile alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CriterionKind {
    Functional,
    Test,
}

impl CriterionKind {
    pub fn classify(text: &str) -> Self {
        let test = text
            .to_ascii_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .any(|word| {
                word.starts_with("test")
                    || matches!(word, "pytest" | "spec" | "suite" | "coverage" | "verified")
            });
        if test {
            CriterionKind::Test
        } else {
            CriterionKind::Functional
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CriterionKind::Functional => "functional",
            CriterionKind::Test => "test",
        }
    }
}

/// How one successful call was classified from its tool name and arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallKind {
    Read,
    Write,
    Test,
    Compile,
    Command,
    Artifact,
    Other,
}

impl CallKind {
    pub fn label(self) -> &'static str {
        match self {
            CallKind::Read => "read",
            CallKind::Write => "write",
            CallKind::Test => "test",
            CallKind::Compile => "compile",
            CallKind::Command => "command",
            CallKind::Artifact => "artifact",
            CallKind::Other => "other",
        }
    }

    /// Whether a call of this kind can prove a criterion of `criterion` kind.
    /// Compile output proves nothing functional; a test criterion needs a test.
    pub fn proves(self, criterion: CriterionKind) -> bool {
        match criterion {
            CriterionKind::Test => self == CallKind::Test,
            CriterionKind::Functional => matches!(
                self,
                CallKind::Read | CallKind::Test | CallKind::Command | CallKind::Artifact
            ),
        }
    }
}

/// One successful call, kept as bounded evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallRecord {
    pub call_id: String,
    pub tool: String,
    pub kind: CallKind,
    /// Normalized resource keys the call declared. Never the raw arguments.
    pub paths: Vec<String>,
    /// The call changed the workspace; it can never prove a criterion.
    pub mutated: bool,
    /// Insertion order, used for deterministic eviction at the cap.
    sequence: u64,
}

/// One unsuccessful call, kept as bounded history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureRecord {
    pub call_id: String,
    pub tool: String,
    pub kind: CallKind,
    pub outcome: ToolOutcome,
}

/// One criterion and its accepted proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: TaskId,
    pub title: String,
    pub kind: CriterionKind,
    /// Call ids that proved this task at the last acceptance. Non-empty is the
    /// accepted state; there is no second flag to disagree with it.
    pub cited: BTreeSet<String>,
}

impl TaskRecord {
    pub fn is_accepted(&self) -> bool {
        !self.cited.is_empty()
    }

    pub fn status(&self) -> &'static str {
        if self.is_accepted() {
            "accepted"
        } else {
            "open"
        }
    }
}

// A serde-able mirror of the kernel verdict; `VerificationVerdict` itself has
// no serde derive and stays the API type.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum VerificationMark {
    #[default]
    NotRun,
    Passed,
    Skipped,
    Unavailable,
    Failed,
}

impl From<VerificationVerdict> for VerificationMark {
    fn from(verdict: VerificationVerdict) -> Self {
        match verdict {
            VerificationVerdict::NotRun => VerificationMark::NotRun,
            VerificationVerdict::Passed => VerificationMark::Passed,
            VerificationVerdict::Skipped => VerificationMark::Skipped,
            VerificationVerdict::Unavailable => VerificationMark::Unavailable,
            VerificationVerdict::Failed => VerificationMark::Failed,
        }
    }
}

impl From<VerificationMark> for VerificationVerdict {
    fn from(mark: VerificationMark) -> Self {
        match mark {
            VerificationMark::NotRun => VerificationVerdict::NotRun,
            VerificationMark::Passed => VerificationVerdict::Passed,
            VerificationMark::Skipped => VerificationVerdict::Skipped,
            VerificationMark::Unavailable => VerificationVerdict::Unavailable,
            VerificationMark::Failed => VerificationVerdict::Failed,
        }
    }
}

/// The verification gate: last verdict plus the bounded repair budget.
/// Exhaustion is sticky for this ledger; a new requirement revision starts a
/// new one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationRecord {
    last: VerificationMark,
    /// Failed checks that authorized a repair.
    pub repairs: u32,
    /// The repair budget was spent.
    pub exhausted: bool,
}

impl VerificationRecord {
    pub fn verdict(&self) -> VerificationVerdict {
        self.last.into()
    }
}

/// Revision counters. `requirement` is the authorized DB revision; the others
/// only move when the fact they name changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revisions {
    pub requirement: i64,
    pub strategy: u64,
    pub environment: u64,
    pub evidence: u64,
}

/// The deterministic execution ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionLedger {
    revisions: Revisions,
    owner: String,
    tasks: BTreeMap<TaskId, TaskRecord>,
    calls: BTreeMap<String, CallRecord>,
    failures: VecDeque<FailureRecord>,
    verification: VerificationRecord,
    next_sequence: u64,
}

impl ExecutionLedger {
    /// Seed a ledger from the authorized requirement revision and its exact
    /// criteria. Empty criteria produce no tasks; blank or duplicate criteria
    /// are refused rather than silently altered.
    pub fn for_requirements(
        revision: i64,
        criteria: &[String],
        owner: &str,
    ) -> Result<Self, String> {
        if revision < 0 {
            return Err("requirement revision must be non-negative".to_string());
        }
        if criteria.len() > MAX_TASKS {
            return Err(format!(
                "at most {MAX_TASKS} criteria are supported, got {}",
                criteria.len()
            ));
        }
        let mut titles: BTreeSet<String> = BTreeSet::new();
        let mut tasks = BTreeMap::new();
        for (index, criterion) in criteria.iter().enumerate() {
            let title = bound_line(criterion, MAX_TASK_CHARS);
            if title.is_empty() {
                return Err(format!("criterion {} is empty", index + 1));
            }
            let normalized = normalize_line(&title);
            if normalized.is_empty() {
                return Err(format!("criterion {} has no usable words", index + 1));
            }
            if !titles.insert(normalized) {
                return Err(format!("criterion {} duplicates an earlier one", index + 1));
            }
            let id = TaskId(format!("t{}", index + 1));
            tasks.insert(
                id.clone(),
                TaskRecord {
                    id,
                    kind: CriterionKind::classify(&title),
                    title,
                    cited: BTreeSet::new(),
                },
            );
        }
        Ok(Self {
            revisions: Revisions {
                requirement: revision,
                ..Revisions::default()
            },
            owner: bound_line(owner, MAX_OWNER_CHARS),
            tasks,
            calls: BTreeMap::new(),
            failures: VecDeque::new(),
            verification: VerificationRecord::default(),
            next_sequence: 0,
        })
    }

    /// Whether `revision` is still the authorized requirement revision.
    pub fn matches_revision(&self, revision: i64) -> bool {
        self.revisions.requirement == revision
    }

    pub fn revision(&self) -> i64 {
        self.revisions.requirement
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn revisions(&self) -> Revisions {
        self.revisions
    }

    pub fn tasks(&self) -> impl Iterator<Item = &TaskRecord> {
        self.tasks.values()
    }

    /// Whether the ledger carries no criteria (an ordinary goal-free run).
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    pub fn task(&self, id: &TaskId) -> Option<&TaskRecord> {
        self.tasks.get(id)
    }

    pub fn calls(&self) -> impl Iterator<Item = &CallRecord> {
        self.calls.values()
    }

    pub fn call(&self, call_id: &str) -> Option<&CallRecord> {
        self.calls.get(call_id)
    }

    pub fn failures(&self) -> impl Iterator<Item = &FailureRecord> {
        self.failures.iter()
    }

    pub fn verification(&self) -> VerificationRecord {
        self.verification
    }

    /// Record one tool observation.
    ///
    /// A successful call becomes citeable evidence. A mutated call (successful
    /// or not) first invalidates evidence that can no longer be trusted: tests,
    /// commands, writes and pathless calls always, and file/artifact reads that
    /// overlap the mutated resources. Unrelated file and artifact reads survive.
    /// A mutation with no declared paths is opaque, so nothing is kept. Raw
    /// arguments and outputs are never stored.
    pub fn observe_tool(
        &mut self,
        tool: &str,
        args: &serde_json::Value,
        call_id: &str,
        outcome: ToolOutcome,
        mutated: bool,
    ) {
        let call_id = bound_token(call_id, MAX_CALL_ID_CHARS);
        if call_id.is_empty() {
            return;
        }
        let tool = bound_line(tool, MAX_TOOL_CHARS);
        let kind = classify_call(&tool, args);
        let paths = evidence_paths(args);
        if mutated {
            self.invalidate_for_mutation(&paths);
        }
        match outcome {
            ToolOutcome::Succeeded => {
                let sequence = self.next_sequence;
                self.next_sequence = self.next_sequence.saturating_add(1);
                self.calls.insert(
                    call_id.clone(),
                    CallRecord {
                        call_id,
                        tool,
                        kind,
                        paths,
                        mutated,
                        sequence,
                    },
                );
                self.revisions.evidence = self.revisions.evidence.saturating_add(1);
                self.cap_calls();
            }
            ToolOutcome::Partial | ToolOutcome::Failed => {
                self.failures.push_back(FailureRecord {
                    call_id,
                    tool,
                    kind,
                    outcome,
                });
                while self.failures.len() > MAX_FAILURES {
                    self.failures.pop_front();
                }
            }
        }
    }

    /// Record one verification pass. A failure authorizes a bounded repair
    /// (and asks for a strategy replan); the budget is spent after
    /// [`MAX_REPAIR_CYCLES`] failures and stays exhausted for this ledger.
    pub fn observe_verification(&mut self, verdict: VerificationVerdict) {
        let mark = VerificationMark::from(verdict);
        self.verification.last = mark;
        match mark {
            VerificationMark::Failed => {
                self.revisions.strategy = self.revisions.strategy.saturating_add(1);
                if self.verification.repairs >= MAX_REPAIR_CYCLES {
                    self.verification.exhausted = true;
                } else {
                    self.verification.repairs += 1;
                }
            }
            VerificationMark::Passed if !self.verification.exhausted => {
                self.verification.repairs = 0;
            }
            _ => {}
        }
    }

    /// Preflight citations before running validators. A previous failure must
    /// not prevent the next validation cycle from checking a repair.
    pub fn check_candidate(&self, answer: &str) -> Result<(), String> {
        let mut candidate = self.clone();
        candidate.verification.last = VerificationMark::NotRun;
        candidate.accept_criteria(answer)
    }

    /// Accept the answer only when every criterion is restated with current,
    /// successful, kind-appropriate call citations, and verification did not
    /// fail. Checkboxes, compile-only calls and forged or stale ids are refused.
    /// Nothing is marked accepted when any criterion fails.
    pub fn accept_criteria(&mut self, answer: &str) -> Result<(), String> {
        if answer.len() > MAX_ANSWER_BYTES {
            return Err(format!("answer exceeds {MAX_ANSWER_BYTES} bytes"));
        }
        if self.verification.exhausted {
            return Err("verification repair budget is exhausted; stop and report".to_string());
        }
        if self.verification.last == VerificationMark::Failed {
            return Err("the last verification failed; fix it and verify again".to_string());
        }

        let mut accepted: Vec<(TaskId, BTreeSet<String>)> = Vec::new();
        for task in self.tasks.values() {
            let line = answer
                .lines()
                .find(|line| line_matches(line, &task.title))
                .ok_or_else(|| {
                    format!(
                        "criterion {} `{}` is not addressed; restate it with evidence",
                        task.id, task.title
                    )
                })?;
            let cited = extract_citations(line);
            if cited.is_empty() {
                return Err(format!(
                    "criterion {} cites no [call:<id>] evidence; a checkbox is not proof",
                    task.id
                ));
            }
            for call_id in &cited {
                let call = self.calls.get(call_id).ok_or_else(|| {
                    format!(
                        "criterion {} cites [call:{}], which is not current successful evidence",
                        task.id, call_id
                    )
                })?;
                if call.mutated {
                    return Err(format!(
                        "criterion {} cites [call:{}], but that call mutated the workspace",
                        task.id, call_id
                    ));
                }
            }
            let proven = cited
                .iter()
                .filter_map(|call_id| self.calls.get(call_id))
                .any(|call| call.kind.proves(task.kind));
            if !proven {
                return Err(match task.kind {
                    CriterionKind::Test => format!(
                        "criterion {} requires real test evidence: cite a test command, not a read or compile",
                        task.id
                    ),
                    CriterionKind::Functional => format!(
                        "criterion {} is not proven by compile success; cite a test, command or read that shows the behavior",
                        task.id
                    ),
                });
            }
            accepted.push((
                task.id.clone(),
                cited.into_iter().take(MAX_CITES_PER_TASK).collect(),
            ));
        }

        for (id, cited) in accepted {
            if let Some(task) = self.tasks.get_mut(&id) {
                task.cited = cited;
            }
        }
        Ok(())
    }

    /// A compact (<= [`MAX_GUIDANCE_BYTES`]) block for the model: the citation
    /// format, the criteria with their ids and kinds, the actual citeable call
    /// ids, and any verification state that must change the plan.
    pub fn guidance(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "## Execution ledger r{} (owner {})\n",
            self.revisions.requirement, self.owner
        ));
        out.push_str("Cite proof on every criterion line: `- [x] <criterion> [call:<id>]`\n");
        let accepted = self
            .tasks
            .values()
            .filter(|task| task.is_accepted())
            .count();
        let open = self.tasks.len() - accepted;
        if self.tasks.is_empty() {
            out.push_str("No criteria.\n");
        } else {
            out.push_str(&format!("Criteria ({open} open, {accepted} accepted):\n"));
            let mut shown = 0;
            for task in self.tasks.values().filter(|task| !task.is_accepted()) {
                if shown == GUIDANCE_CRITERIA {
                    out.push_str("- …\n");
                    break;
                }
                out.push_str(&format!(
                    "- {} {} ({})\n",
                    task.id,
                    bound_line(&task.title, GUIDANCE_TITLE_CHARS),
                    task.kind.label()
                ));
                shown += 1;
            }
        }
        out.push_str("Citeable calls:\n");
        let citeable: Vec<&CallRecord> = self
            .calls
            .values()
            .filter(|call| !call.mutated && call.kind != CallKind::Write)
            .collect();
        if citeable.is_empty() {
            out.push_str("- none yet; run a command or read a file first\n");
        } else {
            for call in citeable.iter().take(GUIDANCE_CALLS) {
                out.push_str(&format!(
                    "- [call:{}] {} {}\n",
                    call.call_id,
                    call.kind.label(),
                    call.tool
                ));
            }
            if citeable.len() > GUIDANCE_CALLS {
                out.push_str("- …\n");
            }
        }
        if self
            .calls
            .values()
            .any(|call| call.kind == CallKind::Compile)
        {
            out.push_str("A compile-only call does not prove a functional criterion.\n");
        }
        if self.verification.exhausted {
            out.push_str("Verification repair budget exhausted - stop and report.\n");
        } else {
            match self.verification.last {
                VerificationMark::Failed => out.push_str(&format!(
                    "Verification failed; replan and fix (repair {}/{}).\n",
                    self.verification.repairs, MAX_REPAIR_CYCLES
                )),
                VerificationMark::Passed => out.push_str("Verification passed.\n"),
                _ => {}
            }
        }
        truncate_bytes(&out, MAX_GUIDANCE_BYTES, "\n… (guidance truncated)")
    }

    /// Payload-free view for the project event stream: revisions and per-task
    /// id, title, status, provable evidence count and kind-relevant failure
    /// count. The parent persists the full snapshot; only this is emitted.
    pub fn projection(&self) -> serde_json::Value {
        let tasks: Vec<serde_json::Value> = self
            .tasks
            .values()
            .map(|task| {
                let evidence_count = self
                    .calls
                    .values()
                    .filter(|call| !call.mutated && call.kind.proves(task.kind))
                    .count();
                let failure_count = self
                    .failures
                    .iter()
                    .filter(|failure| failure.kind.proves(task.kind))
                    .count();
                serde_json::json!({
                    "id": task.id.as_str(),
                    "title": task.title.as_str(),
                    "status": task.status(),
                    "evidence_count": evidence_count,
                    "failure_count": failure_count,
                })
            })
            .collect();
        serde_json::json!({
            "requirement_revision": self.revisions.requirement,
            "strategy_revision": self.revisions.strategy,
            "environment_revision": self.revisions.environment,
            "evidence_revision": self.revisions.evidence,
            "tasks": tasks,
        })
    }

    /// The durable snapshot envelope.
    pub fn snapshot(&self) -> LedgerSnapshot {
        LedgerSnapshot {
            version: SNAPSHOT_VERSION,
            ledger: self.clone(),
        }
    }

    /// Restore a snapshot after checking its version, caps and invariants.
    pub fn restore(snapshot: LedgerSnapshot) -> Result<Self, String> {
        if snapshot.version != SNAPSHOT_VERSION {
            return Err(format!(
                "snapshot version {}, expected {SNAPSHOT_VERSION}",
                snapshot.version
            ));
        }
        snapshot.ledger.validate()?;
        Ok(snapshot.ledger)
    }

    pub fn to_json(&self) -> Result<String, String> {
        let json = serde_json::to_string(&self.snapshot())
            .map_err(|error| format!("serialize ledger snapshot: {error}"))?;
        if json.len() > MAX_SNAPSHOT_BYTES {
            return Err(format!(
                "snapshot is {} bytes, cap is {MAX_SNAPSHOT_BYTES}",
                json.len()
            ));
        }
        Ok(json)
    }

    pub fn from_json(json: &str) -> Result<Self, String> {
        if json.len() > MAX_SNAPSHOT_BYTES {
            return Err(format!(
                "snapshot is {} bytes, cap is {MAX_SNAPSHOT_BYTES}",
                json.len()
            ));
        }
        let snapshot: LedgerSnapshot = serde_json::from_str(json)
            .map_err(|error| format!("parse ledger snapshot: {error}"))?;
        Self::restore(snapshot)
    }

    fn invalidate_for_mutation(&mut self, mutated_paths: &[String]) {
        self.revisions.environment = self.revisions.environment.saturating_add(1);
        let before = self.calls.len();
        self.calls.retain(|_, call| {
            let path_scoped = matches!(call.kind, CallKind::Read | CallKind::Artifact);
            if !path_scoped || call.paths.is_empty() || mutated_paths.is_empty() {
                return false;
            }
            call.paths.iter().all(|path| {
                mutated_paths
                    .iter()
                    .all(|mutated| !resources_overlap(path, mutated))
            })
        });
        if self.calls.len() != before {
            self.revisions.evidence = self.revisions.evidence.saturating_add(1);
        }
        if self.verification.last == VerificationMark::Passed {
            self.verification.last = VerificationMark::NotRun;
        }
        self.prune_citations();
    }

    fn prune_citations(&mut self) {
        let calls = &self.calls;
        for task in self.tasks.values_mut() {
            if task
                .cited
                .iter()
                .any(|call_id| !calls.contains_key(call_id))
            {
                task.cited.clear();
            }
        }
    }

    fn cap_calls(&mut self) {
        while self.calls.len() > MAX_CALLS {
            let Some(oldest) = self
                .calls
                .iter()
                .min_by_key(|(_, call)| call.sequence)
                .map(|(call_id, _)| call_id.clone())
            else {
                break;
            };
            self.calls.remove(&oldest);
        }
        self.prune_citations();
    }

    fn validate(&self) -> Result<(), String> {
        if self.revisions.requirement < 0 {
            return Err("requirement revision is negative".to_string());
        }
        if self.owner.chars().count() > MAX_OWNER_CHARS {
            return Err("owner label is oversized".to_string());
        }
        if self.tasks.len() > MAX_TASKS {
            return Err(format!(
                "snapshot keeps {} tasks, cap is {MAX_TASKS}",
                self.tasks.len()
            ));
        }
        for (index, (id, task)) in self.tasks.iter().enumerate() {
            let expected = format!("t{}", index + 1);
            if id.as_str() != expected.as_str() {
                return Err(format!("task id {id} is not canonical ({expected})"));
            }
            if task.id != *id {
                return Err(format!("task {id} carries a different id {}", task.id));
            }
            if task.title.is_empty() || task.title.chars().count() > MAX_TASK_CHARS {
                return Err(format!("task {id} title is empty or oversized"));
            }
            if task.cited.len() > MAX_CITES_PER_TASK {
                return Err(format!(
                    "task {id} cites more than {MAX_CITES_PER_TASK} calls"
                ));
            }
            for call_id in &task.cited {
                if !self.calls.contains_key(call_id) {
                    return Err(format!("task {id} cites missing call {call_id}"));
                }
            }
        }
        if self.calls.len() > MAX_CALLS {
            return Err(format!(
                "snapshot keeps {} calls, cap is {MAX_CALLS}",
                self.calls.len()
            ));
        }
        let mut sequences = BTreeSet::new();
        for (call_id, call) in &self.calls {
            if call_id != &call.call_id || call_id.is_empty() {
                return Err(format!("call {call_id} carries a different id"));
            }
            if call_id.chars().count() > MAX_CALL_ID_CHARS {
                return Err(format!("call {call_id} id is oversized"));
            }
            if call.tool.chars().count() > MAX_TOOL_CHARS {
                return Err(format!("call {call_id} tool name is oversized"));
            }
            if call.paths.len() > MAX_PATHS {
                return Err(format!("call {call_id} keeps too many paths"));
            }
            if !sequences.insert(call.sequence) {
                return Err(format!("call {call_id} reuses an observation sequence"));
            }
        }
        if let Some(max) = self.calls.values().map(|call| call.sequence).max() {
            if self.next_sequence <= max {
                return Err("next observation sequence is behind stored evidence".to_string());
            }
        }
        if self.failures.len() > MAX_FAILURES {
            return Err(format!(
                "snapshot keeps {} failures, cap is {MAX_FAILURES}",
                self.failures.len()
            ));
        }
        for failure in &self.failures {
            if failure.call_id.is_empty()
                || failure.call_id.chars().count() > MAX_CALL_ID_CHARS
                || failure.tool.chars().count() > MAX_TOOL_CHARS
            {
                return Err("failure record is empty or oversized".to_string());
            }
        }
        if self.verification.repairs > MAX_REPAIR_CYCLES {
            return Err("verification repair count exceeds its cap".to_string());
        }
        Ok(())
    }
}

/// The serde-durable snapshot envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerSnapshot {
    pub version: u32,
    pub ledger: ExecutionLedger,
}

/// Collapse one field to a single bounded line.
fn bound_line(text: &str, max_chars: usize) -> String {
    let single: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = single.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let kept: String = collapsed
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect();
    format!("{kept}…")
}

/// One citeable identifier: no whitespace or citation delimiters.
fn bound_token(text: &str, max_chars: usize) -> String {
    text.trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        .take(max_chars)
        .collect()
}

fn truncate_bytes(text: &str, max_bytes: usize, marker: &str) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let marker = if marker.len() < max_bytes { marker } else { "" };
    let mut end = (max_bytes - marker.len()).min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{marker}", &text[..end])
}

/// Classify one call from its tool name and arguments without retaining them.
fn classify_call(tool: &str, args: &serde_json::Value) -> CallKind {
    let name = tool.to_ascii_lowercase();
    if matches!(name.as_str(), "run_command" | "shell" | "bash" | "terminal") {
        return args
            .get("command")
            .and_then(|value| value.as_str())
            .map(classify_command)
            .unwrap_or(CallKind::Command);
    }
    if is_write_tool(&name) {
        return CallKind::Write;
    }
    if is_parallel_read(&name) {
        return CallKind::Read;
    }
    if name.contains("artifact") {
        return CallKind::Artifact;
    }
    if name.contains("browser") || name == "code_mode" {
        return CallKind::Command;
    }
    CallKind::Other
}

/// A command is test evidence only when it really runs a test runner. Echo,
/// grep and other read-only utilities never become tests just because their
/// arguments mention one.
fn classify_command(command: &str) -> CallKind {
    let collapsed = command
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    if collapsed.is_empty() {
        return CallKind::Command;
    }
    let first = collapsed.split(' ').next().unwrap_or("");
    if matches!(
        first,
        "echo"
            | "printf"
            | "grep"
            | "rg"
            | "cat"
            | "head"
            | "tail"
            | "find"
            | "sed"
            | "awk"
            | "ls"
            | "git"
    ) {
        return CallKind::Command;
    }
    let padded = format!(" {collapsed} ");
    const TESTS: [&str; 22] = [
        " cargo test ",
        " cargo nextest ",
        " npm test ",
        " npm run test ",
        " pnpm test ",
        " yarn test ",
        " bun test ",
        " deno test ",
        " pytest ",
        " python -m pytest ",
        " go test ",
        " dotnet test ",
        " mvn test ",
        " gradle test ",
        " vitest ",
        " jest ",
        " playwright test ",
        " ctest ",
        " phpunit ",
        " rspec ",
        " swift test ",
        " mix test ",
    ];
    if TESTS.iter().any(|needle| padded.contains(needle)) {
        return CallKind::Test;
    }
    const COMPILES: [&str; 18] = [
        " cargo check ",
        " cargo build ",
        " cargo clippy ",
        " tsc ",
        " npm run build ",
        " pnpm build ",
        " yarn build ",
        " vite build ",
        " go build ",
        " go vet ",
        " dotnet build ",
        " mvn compile ",
        " mvn package ",
        " gradle build ",
        " gcc ",
        " clang ",
        " rustc ",
        " swift build ",
    ];
    if COMPILES.iter().any(|needle| padded.contains(needle)) {
        return CallKind::Compile;
    }
    CallKind::Command
}

/// Normalized resource keys declared by the arguments. Raw values are dropped.
fn evidence_paths(args: &serde_json::Value) -> Vec<String> {
    let mut paths: Vec<String> = declared_paths(args)
        .iter()
        .filter_map(|path| {
            let normalized = normalize_resource(path);
            (!normalized.is_empty()).then_some(normalized)
        })
        .collect();
    paths.sort();
    paths.dedup();
    paths.truncate(MAX_PATHS);
    paths
}

/// Lowercase, punctuation-free form used to associate answer lines with
/// criteria.
fn normalize_line(text: &str) -> String {
    let lowered = text.to_ascii_lowercase();
    let mut cleaned = String::with_capacity(lowered.len());
    for c in lowered.chars() {
        if c.is_alphanumeric() || matches!(c, '/' | '_' | '-' | '.') {
            cleaned.push(c);
        } else {
            cleaned.push(' ');
        }
    }
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn line_matches(line: &str, title: &str) -> bool {
    let wanted = normalize_line(title);
    if wanted.is_empty() {
        return false;
    }
    normalize_line(&strip_citations(line)).contains(&wanted)
}

fn strip_citations(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(start) = lower.find("[call:") else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        match after.find(']') {
            Some(end) => rest = &after[end + 1..],
            None => break,
        }
    }
    out
}

fn extract_citations(line: &str) -> Vec<String> {
    let lower = line.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut cursor = 0;
    while let Some(start) = lower[cursor..].find("[call:") {
        let start = cursor + start + "[call:".len();
        let Some(end) = lower[start..].find(']') else {
            break;
        };
        let call_id = line[start..start + end].trim();
        if !call_id.is_empty() && !out.iter().any(|seen| seen == call_id) {
            out.push(call_id.to_string());
        }
        cursor = start + end + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swarm::tools::ToolOutcome;
    use serde_json::json;

    fn requirements(criteria: &[&str]) -> ExecutionLedger {
        let criteria: Vec<String> = criteria
            .iter()
            .map(|criterion| criterion.to_string())
            .collect();
        ExecutionLedger::for_requirements(7, &criteria, "main").unwrap()
    }

    fn task_id(sequence: usize) -> TaskId {
        TaskId(format!("t{sequence}"))
    }

    fn tool(
        ledger: &mut ExecutionLedger,
        name: &str,
        args: serde_json::Value,
        call_id: &str,
        outcome: ToolOutcome,
        mutated: bool,
    ) {
        ledger.observe_tool(name, &args, call_id, outcome, mutated);
    }

    fn proven_ledger() -> ExecutionLedger {
        let mut ledger = requirements(&["Fix the parser", "Tests cover the parser"]);
        tool(
            &mut ledger,
            "view_file",
            json!({ "path": "src/parser.rs" }),
            "read-1",
            ToolOutcome::Succeeded,
            false,
        );
        tool(
            &mut ledger,
            "run_command",
            json!({ "command": "cargo test parser" }),
            "test-1",
            ToolOutcome::Succeeded,
            false,
        );
        ledger
    }

    const PROVEN_ANSWER: &str =
        "- [x] Fix the parser [call:read-1]\n- [x] Tests cover the parser [call:test-1]";

    #[test]
    fn requirements_seed_exactly_and_never_invent_tasks() {
        let ledger = requirements(&["Add retries", "Tests cover retries"]);
        assert_eq!(ledger.tasks().count(), 2);
        assert_eq!(ledger.revision(), 7);
        assert!(ledger.matches_revision(7));
        assert!(!ledger.matches_revision(8));
        assert_eq!(ledger.owner(), "main");
        assert_eq!(
            ledger.task(&task_id(1)).unwrap().kind,
            CriterionKind::Functional
        );
        assert_eq!(ledger.task(&task_id(2)).unwrap().kind, CriterionKind::Test);

        let empty = requirements(&[]);
        assert_eq!(empty.tasks().count(), 0);

        assert!(ExecutionLedger::for_requirements(-1, &[], "main").is_err());
        assert!(ExecutionLedger::for_requirements(1, &[" ".to_string()], "main").is_err());
        assert!(ExecutionLedger::for_requirements(
            1,
            &["same".to_string(), "same".to_string()],
            "main"
        )
        .is_err());
        let too_many: Vec<String> = (0..MAX_TASKS + 1)
            .map(|i| format!("criterion {i}"))
            .collect();
        assert!(ExecutionLedger::for_requirements(1, &too_many, "main").is_err());
    }

    #[test]
    fn only_real_test_runners_are_test_evidence() {
        assert_eq!(classify_command("cargo test --lib"), CallKind::Test);
        assert_eq!(classify_command("cd crate && cargo test"), CallKind::Test);
        assert_eq!(classify_command("npm test"), CallKind::Test);
        assert_eq!(classify_command("pytest -q"), CallKind::Test);
        assert_eq!(classify_command("echo cargo test"), CallKind::Command);
        assert_eq!(
            classify_command("grep cargo test src/lib.rs"),
            CallKind::Command
        );
        assert_eq!(classify_command("cargo check"), CallKind::Compile);
        assert_eq!(classify_command("git status"), CallKind::Command);
    }

    #[test]
    fn a_mutation_drops_untrusted_evidence_and_keeps_unrelated_reads() {
        let mut ledger = requirements(&["Fix parser", "Tests cover parser"]);
        tool(
            &mut ledger,
            "view_file",
            json!({ "path": "src/a.rs" }),
            "read-a",
            ToolOutcome::Succeeded,
            false,
        );
        tool(
            &mut ledger,
            "view_file",
            json!({ "path": "src/b.rs" }),
            "read-b",
            ToolOutcome::Succeeded,
            false,
        );
        tool(
            &mut ledger,
            "run_command",
            json!({ "command": "cargo test" }),
            "test-1",
            ToolOutcome::Succeeded,
            false,
        );
        assert_eq!(ledger.calls().count(), 3);

        tool(
            &mut ledger,
            "edit_file",
            json!({ "path": "src/b.rs" }),
            "write-b",
            ToolOutcome::Succeeded,
            true,
        );
        assert!(ledger.call("read-a").is_some(), "unrelated read survives");
        assert!(ledger.call("read-b").is_none(), "overlapping read is stale");
        assert!(
            ledger.call("test-1").is_none(),
            "a test after a write is stale"
        );
        assert!(ledger.call("write-b").is_some());
        assert_eq!(ledger.revisions().environment, 1);

        // An opaque mutation declares no paths, so nothing is safely unrelated.
        tool(
            &mut ledger,
            "run_command",
            json!({ "command": "git checkout -- ." }),
            "opaque-write",
            ToolOutcome::Succeeded,
            true,
        );
        assert_eq!(ledger.calls().count(), 1);
        assert!(ledger.call("opaque-write").is_some());
    }

    #[test]
    fn a_failed_call_is_history_not_evidence() {
        let mut ledger = requirements(&["Fix parser"]);
        tool(
            &mut ledger,
            "run_command",
            json!({ "command": "cargo test" }),
            "test-1",
            ToolOutcome::Failed,
            false,
        );
        assert!(ledger.call("test-1").is_none());
        assert_eq!(ledger.failures().count(), 1);
        assert_eq!(ledger.failures().next().unwrap().kind, CallKind::Test);
    }

    #[test]
    fn citation_preflight_allows_revalidation_but_cannot_accept_failed_work() {
        let mut ledger = proven_ledger();
        ledger.observe_verification(VerificationVerdict::Failed);
        assert!(ledger.check_candidate("unsupported").is_err());
        ledger.check_candidate(PROVEN_ANSWER).unwrap();
        assert!(ledger.accept_criteria(PROVEN_ANSWER).is_err());
        assert!(ledger.tasks().all(|task| !task.is_accepted()));
        ledger.observe_verification(VerificationVerdict::Passed);
        ledger.accept_criteria(PROVEN_ANSWER).unwrap();
    }

    #[test]
    fn verification_repairs_are_bounded_and_exhaustion_is_sticky() {
        let mut ledger = requirements(&["Fix parser"]);
        for _ in 0..MAX_REPAIR_CYCLES {
            ledger.observe_verification(VerificationVerdict::Failed);
        }
        assert_eq!(ledger.verification().repairs, MAX_REPAIR_CYCLES);
        assert!(!ledger.verification().exhausted);
        ledger.observe_verification(VerificationVerdict::Failed);
        assert!(ledger.verification().exhausted);
        ledger.observe_verification(VerificationVerdict::Passed);
        assert!(ledger.verification().exhausted, "exhaustion is sticky");
        assert_eq!(ledger.revisions().strategy, MAX_REPAIR_CYCLES as u64 + 1);
    }

    #[test]
    fn acceptance_requires_a_citation_on_every_criterion_line() {
        let mut ledger = proven_ledger();
        ledger.accept_criteria(PROVEN_ANSWER).unwrap();
        assert!(ledger.tasks().all(|task| task.is_accepted()));

        let mut checkbox_only = proven_ledger();
        let error = checkbox_only
            .accept_criteria("- [x] Fix the parser\n- [x] Tests cover the parser [call:test-1]")
            .unwrap_err();
        assert!(error.contains("cites no"), "{error}");

        let mut missing_line = proven_ledger();
        assert!(missing_line
            .accept_criteria("- [x] Fix the parser [call:read-1]")
            .unwrap_err()
            .contains("not addressed"));
    }

    #[test]
    fn forged_and_stale_citations_are_rejected() {
        let mut ledger = proven_ledger();
        let forged = "- [x] Fix the parser [call:nope]\n- [x] Tests cover the parser [call:test-1]";
        assert!(ledger
            .accept_criteria(forged)
            .unwrap_err()
            .contains("not current"));

        ledger.accept_criteria(PROVEN_ANSWER).unwrap();
        tool(
            &mut ledger,
            "edit_file",
            json!({ "path": "src/parser.rs" }),
            "write-1",
            ToolOutcome::Succeeded,
            true,
        );
        assert!(!ledger.task(&task_id(1)).unwrap().is_accepted());
        assert!(ledger
            .accept_criteria(PROVEN_ANSWER)
            .unwrap_err()
            .contains("not current"));
    }

    #[test]
    fn test_criteria_need_tests_and_functional_ones_reject_compile_only() {
        let mut ledger = requirements(&["Fix the parser", "Tests cover the parser"]);
        tool(
            &mut ledger,
            "view_file",
            json!({ "path": "src/parser.rs" }),
            "read-1",
            ToolOutcome::Succeeded,
            false,
        );
        tool(
            &mut ledger,
            "run_command",
            json!({ "command": "cargo check" }),
            "check-1",
            ToolOutcome::Succeeded,
            false,
        );
        tool(
            &mut ledger,
            "run_command",
            json!({ "command": "cargo test" }),
            "test-1",
            ToolOutcome::Succeeded,
            false,
        );

        let test_as_read =
            "- [x] Fix the parser [call:read-1]\n- [x] Tests cover the parser [call:read-1]";
        assert!(ledger
            .accept_criteria(test_as_read)
            .unwrap_err()
            .contains("requires real test"));
        assert!(
            ledger.tasks().all(|task| !task.is_accepted()),
            "a refusal accepts nothing"
        );

        let compile_only =
            "- [x] Fix the parser [call:check-1]\n- [x] Tests cover the parser [call:test-1]";
        assert!(ledger
            .accept_criteria(compile_only)
            .unwrap_err()
            .contains("compile success"));

        let good = "- [x] Fix the parser [call:test-1]\n- [x] Tests cover the parser [call:test-1]";
        ledger.accept_criteria(good).unwrap();
    }

    #[test]
    fn a_failed_verification_blocks_acceptance_until_it_passes() {
        let mut ledger = proven_ledger();
        ledger.observe_verification(VerificationVerdict::Failed);
        assert!(ledger
            .accept_criteria(PROVEN_ANSWER)
            .unwrap_err()
            .contains("verification failed"));
        ledger.observe_verification(VerificationVerdict::Passed);
        ledger.accept_criteria(PROVEN_ANSWER).unwrap();
    }

    #[test]
    fn a_mutation_after_a_passed_verification_makes_it_stale() {
        let mut ledger = proven_ledger();
        ledger.observe_verification(VerificationVerdict::Passed);
        tool(
            &mut ledger,
            "edit_file",
            json!({ "path": "src/parser.rs" }),
            "write-1",
            ToolOutcome::Succeeded,
            true,
        );
        assert_eq!(ledger.verification().verdict(), VerificationVerdict::NotRun);
    }

    #[test]
    fn guidance_names_criteria_calls_and_the_citation_format() {
        let ledger = proven_ledger();
        let guidance = ledger.guidance();
        assert!(guidance.len() <= MAX_GUIDANCE_BYTES);
        assert!(guidance.contains("[call:read-1]"));
        assert!(guidance.contains("[call:test-1]"));
        assert!(guidance.contains("t1"));
        assert!(guidance.contains("[call:<id>]"));
    }

    #[test]
    fn guidance_stays_under_one_kilobyte() {
        let criteria: Vec<String> = (0..MAX_TASKS)
            .map(|index| format!("{index} {}", "criterion ".repeat(20)))
            .collect();
        let mut ledger =
            ExecutionLedger::for_requirements(1, &criteria, &"owner".repeat(40)).unwrap();
        for index in 0..MAX_CALLS {
            tool(
                &mut ledger,
                "view_file",
                json!({ "path": format!("src/file{index}.rs") }),
                &format!("call-{index}"),
                ToolOutcome::Succeeded,
                false,
            );
        }
        let guidance = ledger.guidance();
        assert!(guidance.len() <= MAX_GUIDANCE_BYTES);
        assert!(guidance.is_char_boundary(guidance.len()));
    }

    #[test]
    fn call_evidence_is_capped_by_insertion_order() {
        let mut ledger = requirements(&["Fix parser"]);
        for index in 0..MAX_CALLS + 5 {
            tool(
                &mut ledger,
                "view_file",
                json!({ "path": format!("src/{index}.rs") }),
                &format!("c{index}"),
                ToolOutcome::Succeeded,
                false,
            );
        }
        assert_eq!(ledger.calls().count(), MAX_CALLS);
        assert!(ledger.call("c0").is_none());
        assert!(ledger.call("c4").is_none());
        assert!(ledger.call(&format!("c{}", MAX_CALLS + 4)).is_some());
    }

    #[test]
    fn snapshots_round_trip_and_reject_corruption() {
        let mut ledger = proven_ledger();
        ledger.accept_criteria(PROVEN_ANSWER).unwrap();
        let json = ledger.to_json().unwrap();
        let restored = ExecutionLedger::from_json(&json).unwrap();
        assert_eq!(restored, ledger);
        assert_eq!(restored.to_json().unwrap(), json);

        assert!(
            ExecutionLedger::from_json(&"x".repeat(MAX_SNAPSHOT_BYTES + 1))
                .unwrap_err()
                .contains("cap")
        );

        let mut version = ledger.snapshot();
        version.version += 1;
        assert!(ExecutionLedger::restore(version)
            .unwrap_err()
            .contains("version"));

        let mut missing = ledger.snapshot();
        missing.ledger.calls.remove("read-1");
        assert!(ExecutionLedger::restore(missing)
            .unwrap_err()
            .contains("missing call"));

        let criteria: Vec<String> = (0..MAX_TASKS).map(|i| format!("criterion {i}")).collect();
        let full = ExecutionLedger::for_requirements(1, &criteria, "main").unwrap();
        let mut oversized = full.snapshot();
        let id = TaskId(format!("t{}", MAX_TASKS + 1));
        oversized.ledger.tasks.insert(
            id.clone(),
            TaskRecord {
                id,
                title: "extra".to_string(),
                kind: CriterionKind::Functional,
                cited: BTreeSet::new(),
            },
        );
        assert!(ExecutionLedger::restore(oversized)
            .unwrap_err()
            .contains("cap"));
    }

    #[test]
    fn the_projection_reports_counts_without_raw_payloads() {
        let ledger = proven_ledger();
        let projection = ledger.projection();
        assert_eq!(projection["requirement_revision"].as_i64(), Some(7));
        let tasks = projection["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0]["id"], "t1");
        assert_eq!(tasks[0]["status"], "open");
        assert_eq!(tasks[0]["evidence_count"].as_u64(), Some(2));
        assert_eq!(tasks[1]["evidence_count"].as_u64(), Some(1));

        let payload = projection.to_string();
        assert!(!payload.contains("src/parser.rs"));
        assert!(!payload.contains("cargo test"));
    }
}
