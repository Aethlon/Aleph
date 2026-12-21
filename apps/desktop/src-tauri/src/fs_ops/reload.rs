//! The diff guard for a reload.
//!
//! Zed's `Buffer::reload_impl` (`crates/language/src/buffer.rs:1672-1752`)
//! does three things in a fixed order, and the order is the whole point:
//!
//!   1. load the bytes off disk;
//!   2. re-check the fresh bytes are still not binary (`buffer.rs:1699`) - the
//!      file may have been replaced since it was opened;
//!   3. compute a diff, then apply it **only if** `version == diff.base_version`
//!      (`buffer.rs:1727`). If the buffer moved on while the diff was being
//!      computed, the diff's base is stale and applying it would silently
//!      discard the user's intervening edit. Zed sets `has_conflict` instead
//!      (`buffer.rs:1745-1752`) and leaves the buffer alone.
//!
//! Note the `else` branch is not unconditional. `has_conflict` is set only when
//! the diff actually carries edits, or when there are edits since the base
//! version. A version that advanced with no net change (type, undo) must NOT
//! raise a conflict - otherwise a harmless reload would nag the user.
//!
//! This module is only the decision. HARU has no Rope and no transaction log,
//! so "apply the diff" is the editor's `pushEditOperations`; what belongs here
//! is the predicate that says whether the caller is *allowed* to apply it.

/// What a reload is allowed to do with the text it just read.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ReloadDecision {
    /// The diff's base is still the buffer's current version. The caller may
    /// replace the buffer, undoably.
    Apply,
    /// The buffer moved while the diff was computed. The caller must NOT
    /// write; it parks the incoming text and asks the user.
    Conflict,
    /// The buffer moved, but neither side has a net change since the base
    /// version. Safe to re-stamp as saved with nothing applied - and, per Zed,
    /// deliberately NOT a conflict.
    NoopRebase,
}

/// Inputs to [`decide_reload`], all of them already known at the call site.
#[derive(Debug, Clone, Copy)]
pub struct ReloadInputs {
    /// The buffer's version *now* — after the read, after the diff.
    pub current_version: u64,
    /// `diff.base_version`: the version the diff was computed against.
    pub base_version: u64,
    /// Whether the diff carries at least one edit.
    pub diff_has_edits: bool,
    /// Whether the buffer has any edit after `base_version`.
    pub edits_since_base: bool,
}

/// The guard. `diff_has_edits` and `edits_since_base` are only consulted on the
/// stale branch; when the versions match, the caller may always apply.
pub fn decide_reload(i: ReloadInputs) -> ReloadDecision {
    if i.current_version == i.base_version {
        return ReloadDecision::Apply;
    }
    if i.diff_has_edits || i.edits_since_base {
        ReloadDecision::Conflict
    } else {
        ReloadDecision::NoopRebase
    }
}

/// Whether a reload outcome should mark the buffer dirty. This is Zed's
/// `has_conflict` -> `is_dirty` edge (`buffer.rs:2522`): a buffer with a parked
/// conflict is always dirty, because there are edits on one side that the
/// other side has not absorbed.
pub fn conflict_marks_dirty(decision: ReloadDecision) -> bool {
    matches!(decision, ReloadDecision::Conflict)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(current: u64, base: u64, diff: bool, since: bool) -> ReloadDecision {
        decide_reload(ReloadInputs {
            current_version: current,
            base_version: base,
            diff_has_edits: diff,
            edits_since_base: since,
        })
    }

    // -- The load-bearing case ------------------------------------------------

    #[test]
    fn a_matching_version_applies_the_diff() {
        assert_eq!(at(7, 7, true, false), ReloadDecision::Apply);
        // Even a diff that carries nothing is an Apply: the versions agree, so
        // there is nothing stale to protect.
        assert_eq!(at(7, 7, false, false), ReloadDecision::Apply);
    }

    #[test]
    fn a_moved_version_with_edits_on_either_side_is_a_conflict() {
        // The user typed while the reload was in flight. Applying the diff now
        // would compute against a base the buffer no longer matches, and the
        // keystroke would be silently dropped.
        assert_eq!(at(8, 7, true, true), ReloadDecision::Conflict);
        // Disk changed but the user has not touched the buffer since the read
        // began - the version moved for some other reason (an undo, a harness
        // touch). The diff's base is still stale, so still a conflict.
        assert_eq!(at(8, 7, true, false), ReloadDecision::Conflict);
        // Version moved, diff is empty, but there ARE edits since base.
        assert_eq!(at(8, 7, false, true), ReloadDecision::Conflict);
    }

    // -- The subtle one -------------------------------------------------------

    #[test]
    fn a_moved_version_with_no_edits_on_either_side_rebases_without_conflict() {
        // Type then undo: the version advanced, but the text is back where it
        // was and the diff is empty. Zed must not nag here, and neither do we.
        assert_eq!(at(8, 7, false, false), ReloadDecision::NoopRebase);
    }

    #[test]
    fn the_guard_never_answers_apply_on_a_moved_version() {
        // The whole guarantee, stated as an invariant over the input space.
        for current in 0..6u64 {
            for base in 0..6u64 {
                for diff in [false, true] {
                    for since in [false, true] {
                        let d = at(current, base, diff, since);
                        if current != base {
                            assert_ne!(
                                d,
                                ReloadDecision::Apply,
                                "version {} vs base {} (diff={}, since={}) must not apply",
                                current,
                                base,
                                diff,
                                since
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn only_a_conflict_marks_the_buffer_dirty() {
        assert!(conflict_marks_dirty(ReloadDecision::Conflict));
        assert!(!conflict_marks_dirty(ReloadDecision::Apply));
        assert!(!conflict_marks_dirty(ReloadDecision::NoopRebase));
    }
}
