//! Tool-batch scheduling: typed state and actions for one model turn's calls.
//!
//! The kernel decides *ordering and overlap*; it never executes a tool. The run
//! loop asks for the next action, performs the call through `swarm::tools`, and
//! reports back. That keeps the existing executor and its semantics intact
//! while the decision lives in one place:
//!
//! - independent pure reads share a turn (bounded by the run loop's pool),
//! - a write or an opaque effect is a barrier: it runs alone, in call order,
//! - writes that touch the same resource key (or the same declared write
//!   scope) are recorded as conflicting and therefore serialized,
//! - an approval suspends the batch until the answer arrives,
//! - cancellation is two-phase: a cooperative signal first (the tool gets
//!   [`COOPERATIVE_STOP_MS`] to observe it and return its real result), then a
//!   hard drop that settles every remaining call as not-run.

use super::profile::{PermissionSubset, WriteScope};

/// Tools that only read the workspace and may share a turn with other reads.
///
/// This is deliberately a short allowlist, not a "not a write" test: an unknown
/// or newly added tool stays sequential until someone decides it is safe. It is
/// the single classification used by the scheduler and by the read timeout.
const PARALLEL_READ_TOOLS: &[&str] = &[
    "view_file",
    "view_file_range",
    "read_lines",
    "batch_read",
    "list_dir",
    "grep_search",
    "rg_search",
    "find_files",
    "git_status",
    "git_diff",
    "memory_search",
];

/// Whether a tool call is a pure, workspace-scoped read.
pub fn is_parallel_read(name: &str) -> bool {
    PARALLEL_READ_TOOLS.contains(&name)
}

/// Streaming has no settled predecessors. Only the independent leading
/// prefix may start before the batch is available.
pub fn can_prestart_read(name: &str, arguments: &serde_json::Value) -> bool {
    is_parallel_read(name) && read_dependencies(0, arguments) == Some(Vec::new())
}

/// Ordering hints refer to zero-based earlier call positions, never provider
/// IDs. Unknown formats and forward references require an isolated read.
fn read_dependencies(index: usize, args: &serde_json::Value) -> Option<Vec<usize>> {
    let mut deps = Vec::new();
    for key in ["depends_on", "dependsOn"] {
        if let Some(value) = args.get(key) {
            for item in value.as_array()? {
                let earlier = usize::try_from(item.as_u64()?).ok()?;
                if earlier >= index {
                    return None;
                }
                deps.push(earlier);
            }
        }
    }
    deps.sort_unstable();
    deps.dedup();
    Some(deps)
}

/// Tools whose normal effect is a workspace file mutation.
pub fn is_write_tool(name: &str) -> bool {
    matches!(
        name,
        "write_to_file" | "edit_file" | "apply_patch" | "edit_lines" | "apply_multi_patch"
    )
}

/// Whether a call can change state at all. Reads are the only calls known to be
/// side-effect free; the explicit mutators are named so a read-only permission
/// subset is not a blanket refusal of every unlisted helper.
pub fn is_mutating_tool(name: &str) -> bool {
    is_write_tool(name) || matches!(name, "run_command" | "code_mode")
}

/// The file-like arguments a call declares. Used for write-scope checks and
/// resource keys; a tool that declares nothing is treated as unknown scope.
pub fn declared_paths(arguments: &serde_json::Value) -> Vec<String> {
    const SINGLE: &[&str] = &["path", "file", "file_path", "target", "target_file"];
    const MANY: &[&str] = &["paths", "files", "target_files"];
    let mut paths = Vec::new();
    for field in SINGLE {
        if let Some(path) = arguments.get(field).and_then(|value| value.as_str()) {
            if !path.trim().is_empty() {
                paths.push(path.to_string());
            }
        }
    }
    for field in MANY {
        if let Some(items) = arguments.get(field).and_then(|value| value.as_array()) {
            for item in items {
                if let Some(path) = item.as_str() {
                    if !path.trim().is_empty() {
                        paths.push(path.to_string());
                    }
                }
            }
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

/// How a call relates to the rest of its batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolClass {
    /// Pure read: safe beside other reads.
    Read,
    /// Workspace mutation: a barrier with declared resources.
    Write,
    /// Opaque ordered effect (command, browser, delegation, approval...).
    Barrier,
}

/// One call, classified once, before scheduling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallSpec {
    pub index: usize,
    pub name: String,
    pub class: ToolClass,
    /// Raw paths the call declared, kept for scope checks.
    pub paths: Vec<String>,
    /// Canonical conflict keys (the router's resource shape).
    pub resources: Vec<String>,
    /// None means dependencies could not be established; serialize.
    pub read_after: Option<Vec<usize>>,
}

impl ToolCallSpec {
    pub fn classify(index: usize, name: &str, arguments: &serde_json::Value) -> Self {
        let class = if is_parallel_read(name) {
            ToolClass::Read
        } else if is_write_tool(name) {
            ToolClass::Write
        } else {
            ToolClass::Barrier
        };
        let paths = if class != ToolClass::Barrier {
            declared_paths(arguments)
        } else {
            Vec::new()
        };
        let mut resources: Vec<String> = paths
            .iter()
            .map(|path| crate::router::normalize_resource(path))
            .filter(|key| !key.is_empty())
            .collect();
        resources.sort();
        resources.dedup();
        Self {
            index,
            name: name.to_string(),
            class,
            paths,
            resources,
            read_after: (class == ToolClass::Read)
                .then(|| read_dependencies(index, arguments))
                .flatten(),
        }
    }
}

/// Whether two calls may overlap. `Parallel` calls are handed to the run
/// loop's bounded read pool; `Serial` calls are barriers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolMode {
    Parallel,
    Serial,
}

/// The kernel's answer for one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolStep {
    pub index: usize,
    pub mode: ToolMode,
    /// Drain pending reads before this step, even if preflight skips it.
    pub drain_before: bool,
    /// Earlier explicit dependencies or conflicting workspace accesses.
    pub conflicts_with: Vec<usize>,
}

/// Phase-1 cooperative window after a cancellation signal: how long an
/// in-flight tool gets to observe the signal and finish on its own before
/// phase 2 drops it. Five seconds matches the Alephcode contract the run loop
/// adopted; the poll cadence that observes the signal (100ms in the run loop)
/// is separate from this window.
pub const COOPERATIVE_STOP_MS: u64 = 5_000;

/// The two-phase cancellation decision for one in-flight call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelAction {
    /// Phase 1: the cooperative signal is latched; keep waiting for the tool
    /// to observe it and return.
    Wait,
    /// Phase 2: the cooperative window is spent; drop the call and settle it
    /// as not-run with a paired result.
    Drop,
}

/// Decide phase 1 versus phase 2 from how long the cooperative signal has
/// been latched. The boundary is inclusive: exactly [`COOPERATIVE_STOP_MS`]
/// elapsed is a drop, everything before it is a wait.
pub fn decide_cancel(phase_elapsed: std::time::Duration) -> CancelAction {
    if phase_elapsed >= std::time::Duration::from_millis(COOPERATIVE_STOP_MS) {
        CancelAction::Drop
    } else {
        CancelAction::Wait
    }
}

/// Why a call will not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettleReason {
    Cancelled,
    Denied,
}

/// One scheduling action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolBatchAction {
    /// Execute this call now.
    Run(ToolStep),
    /// The batch is suspended on an approval answer for this call.
    AwaitApproval { index: usize },
    /// Record these calls as not-run and continue.
    SettleNotRun {
        indices: Vec<usize>,
        reason: SettleReason,
    },
    /// Every call has been handed out or settled.
    Done,
}

/// Per-call lifecycle inside a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolSlotState {
    Pending,
    AwaitingApproval,
    Scheduled,
    Finished,
    Denied,
    Cancelled,
}

/// The one observation a finished batch produces.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolBatchObservation {
    pub calls: usize,
    pub ran: usize,
    pub not_run: usize,
    pub cancelled: usize,
    pub denied: usize,
    /// `(earlier, later)` dependencies and conflicting workspace accesses.
    pub conflicts: Vec<(usize, usize)>,
}

/// The live scheduling state of one tool batch.
#[derive(Debug)]
pub struct ToolBatch {
    specs: Vec<ToolCallSpec>,
    slots: Vec<ToolSlotState>,
    cursor: usize,
    read_group_start: usize,
    awaiting: Option<usize>,
    conflicts: Vec<(usize, usize)>,
    permissions: PermissionSubset,
    scope: WriteScope,
    cancelled: bool,
}

impl ToolBatch {
    pub fn new(specs: Vec<ToolCallSpec>, permissions: PermissionSubset, scope: WriteScope) -> Self {
        let slots = vec![ToolSlotState::Pending; specs.len()];
        Self {
            specs,
            slots,
            cursor: 0,
            read_group_start: 0,
            awaiting: None,
            conflicts: Vec::new(),
            permissions,
            scope,
            cancelled: false,
        }
    }

    pub fn calls(&self) -> usize {
        self.specs.len()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    pub fn awaiting_approval(&self) -> Option<usize> {
        self.awaiting
    }

    pub fn slot(&self, index: usize) -> Option<ToolSlotState> {
        self.slots.get(index).copied()
    }

    /// The next decision. Each call is handed out exactly once: `Run` for a
    /// call, or a `SettleNotRun` for calls the profile refuses.
    pub fn next_action(&mut self) -> ToolBatchAction {
        if self.cancelled {
            let remaining = self.settle_remaining(ToolSlotState::Cancelled);
            if !remaining.is_empty() {
                return ToolBatchAction::SettleNotRun {
                    indices: remaining,
                    reason: SettleReason::Cancelled,
                };
            }
            return ToolBatchAction::Done;
        }
        if let Some(index) = self.awaiting {
            if self.slots.get(index) == Some(&ToolSlotState::AwaitingApproval) {
                return ToolBatchAction::AwaitApproval { index };
            }
            self.awaiting = None;
        }
        if self.cursor < self.specs.len() {
            let index = self.cursor;
            self.cursor += 1;
            let spec = &self.specs[index];
            if !self.permitted(spec) {
                self.slots[index] = ToolSlotState::Denied;
                return ToolBatchAction::SettleNotRun {
                    indices: vec![index],
                    reason: SettleReason::Denied,
                };
            }
            let conflicts_with = self.dependencies(index);
            self.conflicts
                .extend(conflicts_with.iter().map(|earlier| (*earlier, index)));
            self.slots[index] = ToolSlotState::Scheduled;
            let mode = if spec.class == ToolClass::Read && spec.read_after.is_some() {
                ToolMode::Parallel
            } else {
                ToolMode::Serial
            };
            // Siblings depending on the same completed group can share the
            // next pool. A serial step closes the group on both sides.
            let drain_before = mode == ToolMode::Serial
                || conflicts_with.iter().any(|&i| i >= self.read_group_start);
            if drain_before {
                self.read_group_start = index + usize::from(mode == ToolMode::Serial);
            }
            return ToolBatchAction::Run(ToolStep {
                index,
                mode,
                drain_before,
                conflicts_with,
            });
        }
        ToolBatchAction::Done
    }

    /// The run loop reached the approval gate for a scheduled call.
    pub fn request_approval(&mut self, index: usize) {
        if self.slots.get(index) == Some(&ToolSlotState::Scheduled) {
            self.slots[index] = ToolSlotState::AwaitingApproval;
            self.awaiting = Some(index);
        }
    }

    /// The approval answer arrived. A denial settles the call permanently.
    pub fn resolve_approval(&mut self, index: usize, approved: bool) {
        if self.awaiting == Some(index) {
            self.awaiting = None;
        }
        if self.slots.get(index) == Some(&ToolSlotState::AwaitingApproval) {
            self.slots[index] = if approved {
                ToolSlotState::Scheduled
            } else {
                ToolSlotState::Denied
            };
        }
    }

    /// A call finished (ran or produced its own not-run result).
    pub fn finish_call(&mut self, index: usize) {
        if matches!(
            self.slots.get(index),
            Some(ToolSlotState::Scheduled | ToolSlotState::AwaitingApproval)
        ) {
            self.slots[index] = ToolSlotState::Finished;
        }
    }

    /// Stop scheduling. Returns the calls that were not settled yet; they are
    /// now recorded as cancelled and must get a paired not-run result.
    pub fn cancel(&mut self) -> Vec<usize> {
        self.cancelled = true;
        self.settle_remaining(ToolSlotState::Cancelled)
    }

    /// The batch's one result observation. `ran` is what the run loop actually
    /// executed; everything else is derived from the recorded slots.
    pub fn observation(&self, ran: usize) -> ToolBatchObservation {
        let calls = self.specs.len();
        let ran = ran.min(calls);
        let denied = self
            .slots
            .iter()
            .filter(|slot| **slot == ToolSlotState::Denied)
            .count();
        let cancelled = self
            .slots
            .iter()
            .filter(|slot| **slot == ToolSlotState::Cancelled)
            .count();
        ToolBatchObservation {
            calls,
            ran,
            not_run: calls - ran,
            cancelled,
            denied,
            conflicts: self.conflicts.clone(),
        }
    }

    fn settle_remaining(&mut self, next: ToolSlotState) -> Vec<usize> {
        let mut remaining = Vec::new();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if !matches!(
                *slot,
                ToolSlotState::Finished | ToolSlotState::Denied | ToolSlotState::Cancelled
            ) {
                *slot = next;
                remaining.push(index);
            }
        }
        remaining
    }

    fn permitted(&self, spec: &ToolCallSpec) -> bool {
        if !self
            .permissions
            .permits(&spec.name, is_mutating_tool(&spec.name))
        {
            return false;
        }
        if spec.class == ToolClass::Write {
            return spec.paths.iter().all(|path| self.scope.permits(path));
        }
        true
    }

    /// Earlier accesses this call cannot overlap with. The declared write scope
    /// is itself a shared resource: two writes inside one child scope conflict
    /// even when they name different files.
    fn dependencies(&self, index: usize) -> Vec<usize> {
        let spec = &self.specs[index];
        if spec.class == ToolClass::Barrier {
            return Vec::new();
        }
        self.specs[..index]
            .iter()
            .filter(|earlier| {
                if spec
                    .read_after
                    .as_ref()
                    .is_some_and(|deps| deps.binary_search(&earlier.index).is_ok())
                {
                    return true;
                }
                if earlier.class == ToolClass::Barrier
                    || (earlier.class == ToolClass::Read && spec.class == ToolClass::Read)
                {
                    return false;
                }
                resources_conflict(&spec.resources, &earlier.resources)
                    || (earlier.class == ToolClass::Write
                        && spec.class == ToolClass::Write
                        && !self.scope.is_unrestricted()
                        && spec
                            .paths
                            .iter()
                            .chain(earlier.paths.iter())
                            .all(|path| self.scope.permits(path)))
            })
            .map(|earlier| earlier.index)
            .collect()
    }
}

/// Conservative conflict test: an undeclared resource set conflicts with every
/// other write, and otherwise any overlapping canonical key does.
fn resources_conflict(a: &[String], b: &[String]) -> bool {
    if a.is_empty() || b.is_empty() {
        return true;
    }
    a.iter().any(|left| {
        b.iter()
            .any(|right| crate::router::resources_overlap(left, right))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(index: usize, name: &str) -> ToolCallSpec {
        ToolCallSpec::classify(index, name, &serde_json::json!({ "path": "src/main.rs" }))
    }

    fn write(index: usize, path: &str) -> ToolCallSpec {
        ToolCallSpec::classify(
            index,
            "write_to_file",
            &serde_json::json!({ "path": path, "content": "x" }),
        )
    }

    fn batch(specs: Vec<ToolCallSpec>) -> ToolBatch {
        ToolBatch::new(specs, PermissionSubset::all(), WriteScope::unrestricted())
    }

    fn run_index(action: ToolBatchAction) -> usize {
        match action {
            ToolBatchAction::Run(step) => step.index,
            other => panic!("expected Run, got {other:?}"),
        }
    }

    #[test]
    fn classification_matches_the_existing_read_allowlist() {
        for name in PARALLEL_READ_TOOLS {
            assert!(is_parallel_read(name), "{name}");
        }
        assert!(!is_parallel_read("write_to_file"));
        assert!(!is_parallel_read("run_command"));
        assert!(is_write_tool("apply_patch"));
        assert!(!is_write_tool("view_file"));
        assert!(is_mutating_tool("run_command"));
        assert!(!is_mutating_tool("grep_search"));
    }

    #[test]
    fn independent_reads_share_a_parallel_group() {
        let mut batch = batch(vec![read(0, "view_file"), read(1, "grep_search")]);
        let first = batch.next_action();
        let second = batch.next_action();
        for action in [first, second] {
            match action {
                ToolBatchAction::Run(step) => {
                    assert_eq!(step.mode, ToolMode::Parallel);
                    assert!(step.conflicts_with.is_empty());
                }
                other => panic!("expected Run, got {other:?}"),
            }
        }
        assert_eq!(batch.next_action(), ToolBatchAction::Done);
    }

    #[test]
    fn dependent_reads_drain_once_per_group_and_keep_siblings_parallel() {
        let after = |i, deps: Vec<usize>| {
            ToolCallSpec::classify(i, "view_file", &serde_json::json!({"depends_on": deps}))
        };
        let mut b = batch(vec![
            read(0, "view_file"),
            after(1, vec![0]),
            after(2, vec![0]),
            after(3, vec![2, 1, 2]),
        ]);
        for (i, drain) in [false, true, false, true].into_iter().enumerate() {
            let ToolBatchAction::Run(step) = b.next_action() else {
                panic!("expected read {i}");
            };
            assert_eq!(step.index, i);
            assert_eq!(step.mode, ToolMode::Parallel);
            assert_eq!(step.drain_before, drain);
        }
        assert_eq!(b.observation(4).conflicts, [(0, 1), (0, 2), (1, 3), (2, 3)]);
    }

    #[test]
    fn unresolved_dependencies_are_isolated_and_never_prestarted() {
        use serde_json::json;
        assert!(can_prestart_read("view_file", &json!({})));
        assert!(!can_prestart_read("run_command", &json!({})));
        for args in [
            json!({"depends_on":[0]}),
            json!({"dependsOn":[1]}),
            json!({"depends_on":["id"]}),
            json!({"depends_on":null}),
        ] {
            assert!(!can_prestart_read("view_file", &args));
            let mut b = batch(vec![ToolCallSpec::classify(0, "view_file", &args)]);
            let ToolBatchAction::Run(step) = b.next_action() else {
                panic!("expected isolated read");
            };
            assert_eq!(step.mode, ToolMode::Serial);
            assert!(step.drain_before);
        }
    }

    #[test]
    fn reads_track_overlapping_writes_in_both_directions() {
        let mut b = batch(vec![
            read(0, "view_file"),
            write(1, "SRC/./main.rs"),
            read(2, "view_file"),
            write(3, "src/other.rs"),
        ]);
        for (i, deps) in [vec![], vec![0], vec![1], vec![]].into_iter().enumerate() {
            let ToolBatchAction::Run(step) = b.next_action() else {
                panic!("expected step {i}");
            };
            assert_eq!(step.conflicts_with, deps);
            assert_eq!(step.drain_before, i == 1 || i == 3);
        }
    }

    #[test]
    fn conflicting_writes_serialize_and_name_each_other() {
        let mut batch = batch(vec![write(0, "src/lib.rs"), write(1, "src/lib.rs")]);
        match batch.next_action() {
            ToolBatchAction::Run(step) => {
                assert_eq!(step.index, 0);
                assert_eq!(step.mode, ToolMode::Serial);
                assert!(step.conflicts_with.is_empty());
            }
            other => panic!("expected Run, got {other:?}"),
        }
        match batch.next_action() {
            ToolBatchAction::Run(step) => {
                assert_eq!(step.index, 1);
                assert_eq!(step.mode, ToolMode::Serial);
                assert_eq!(step.conflicts_with, vec![0]);
            }
            other => panic!("expected Run, got {other:?}"),
        }
        assert_eq!(batch.observation(2).conflicts, vec![(0, 1)]);
    }

    #[test]
    fn a_write_conflicts_with_a_prior_write_to_a_parent_path() {
        let mut batch = batch(vec![write(0, "src/auth"), write(1, "src/auth/token.rs")]);
        run_index(batch.next_action());
        match batch.next_action() {
            ToolBatchAction::Run(step) => assert_eq!(step.conflicts_with, vec![0]),
            other => panic!("expected Run, got {other:?}"),
        }
    }

    #[test]
    fn a_declared_write_scope_makes_distinct_files_conflict() {
        let scope = WriteScope::under(std::env::temp_dir().join("haru-batch-scope"));
        let mut batch = ToolBatch::new(
            vec![write(0, "a.rs"), write(1, "b.rs")],
            PermissionSubset::all(),
            scope,
        );
        run_index(batch.next_action());
        match batch.next_action() {
            ToolBatchAction::Run(step) => assert_eq!(step.conflicts_with, vec![0]),
            other => panic!("expected Run, got {other:?}"),
        }
    }

    #[test]
    fn every_call_is_handed_out_exactly_once() {
        let mut batch = batch(vec![
            read(0, "view_file"),
            write(1, "src/lib.rs"),
            read(2, "grep_search"),
            write(3, "src/lib.rs"),
            read(4, "list_dir"),
        ]);
        let mut seen = Vec::new();
        loop {
            match batch.next_action() {
                ToolBatchAction::Run(step) => seen.push(step.index),
                ToolBatchAction::Done => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        seen.sort();
        assert_eq!(seen, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn approval_suspends_the_batch_and_resumes_it() {
        let mut batch = batch(vec![read(0, "view_file"), read(1, "grep_search")]);
        assert_eq!(run_index(batch.next_action()), 0);

        batch.request_approval(0);
        assert_eq!(
            batch.next_action(),
            ToolBatchAction::AwaitApproval { index: 0 }
        );

        batch.resolve_approval(0, true);
        assert_eq!(run_index(batch.next_action()), 1);
        assert_eq!(batch.next_action(), ToolBatchAction::Done);
    }

    #[test]
    fn a_denied_approval_settles_the_call_and_continues() {
        let mut batch = batch(vec![read(0, "view_file"), read(1, "grep_search")]);
        run_index(batch.next_action());
        batch.request_approval(0);
        batch.resolve_approval(0, false);
        assert_eq!(run_index(batch.next_action()), 1);
        let observation = batch.observation(1);
        assert_eq!(observation.denied, 1);
    }

    #[test]
    fn cancellation_settles_remaining_calls_as_not_run() {
        let mut batch = batch(vec![read(0, "view_file"), read(1, "grep_search")]);
        assert_eq!(run_index(batch.next_action()), 0);
        batch.finish_call(0);

        let cancelled = batch.cancel();
        assert_eq!(cancelled, vec![1]);
        assert_eq!(batch.next_action(), ToolBatchAction::Done);

        let observation = batch.observation(1);
        assert_eq!(observation.calls, 2);
        assert_eq!(observation.ran, 1);
        assert_eq!(observation.cancelled, 1);
        assert_eq!(observation.not_run, 1);
    }

    #[test]
    fn a_profiled_child_denies_tools_outside_its_subset() {
        let mut batch = ToolBatch::new(
            vec![ToolCallSpec::classify(
                0,
                "run_command",
                &serde_json::json!({}),
            )],
            PermissionSubset::only(["view_file"]),
            WriteScope::unrestricted(),
        );
        assert_eq!(
            batch.next_action(),
            ToolBatchAction::SettleNotRun {
                indices: vec![0],
                reason: SettleReason::Denied,
            }
        );
        assert_eq!(batch.next_action(), ToolBatchAction::Done);
        assert_eq!(batch.observation(0).denied, 1);
    }

    #[test]
    fn a_profiled_child_refuses_writes_outside_its_scope() {
        let scope = WriteScope::under(std::env::temp_dir().join("haru-child-checkout"));
        let mut batch = ToolBatch::new(
            vec![write(0, "../../outside.rs")],
            PermissionSubset::all(),
            scope,
        );
        assert_eq!(
            batch.next_action(),
            ToolBatchAction::SettleNotRun {
                indices: vec![0],
                reason: SettleReason::Denied,
            }
        );
    }

    #[test]
    fn a_read_only_child_refuses_mutating_calls() {
        let mut batch = ToolBatch::new(
            vec![
                ToolCallSpec::classify(0, "view_file", &serde_json::json!({})),
                ToolCallSpec::classify(1, "run_command", &serde_json::json!({})),
            ],
            PermissionSubset::read_only(),
            WriteScope::unrestricted(),
        );
        assert_eq!(run_index(batch.next_action()), 0);
        assert!(matches!(
            batch.next_action(),
            ToolBatchAction::SettleNotRun { .. }
        ));
    }

    #[test]
    fn cooperative_cancel_waits_then_drops_at_the_window_boundary() {
        use std::time::Duration;
        assert_eq!(COOPERATIVE_STOP_MS, 5_000);
        assert_eq!(decide_cancel(Duration::ZERO), CancelAction::Wait);
        assert_eq!(
            decide_cancel(Duration::from_millis(COOPERATIVE_STOP_MS - 1)),
            CancelAction::Wait
        );
        assert_eq!(
            decide_cancel(Duration::from_millis(COOPERATIVE_STOP_MS)),
            CancelAction::Drop
        );
        assert_eq!(decide_cancel(Duration::from_secs(60)), CancelAction::Drop);
    }

    #[test]
    fn declared_paths_reads_every_supported_shape() {
        let paths = declared_paths(&serde_json::json!({
            "path": "a.rs",
            "files": ["b.rs", "c.rs"],
            "target_files": ["d.rs"],
            "unrelated": "e.rs",
        }));
        assert_eq!(paths, vec!["a.rs", "b.rs", "c.rs", "d.rs"]);
    }
}
