//! Per-objective recovery policy. No tool payloads survive observation.
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Keep both the request context and final diagnostics. The marker itself is
/// required when even the smallest useful excerpt no longer fits.
pub fn bounded_observation(text: &str, tokens: usize) -> String {
    const MARK: &str = "\n[Output truncated; request a narrower range if needed.]\n";
    let limit = tokens.saturating_mul(4);
    if text.len() <= limit || text.chars().count() <= limit {
        return text.to_owned();
    }
    let available = limit.saturating_sub(MARK.len());
    let head = available - available / 3;
    let mut result: String = text.chars().take(head).collect();
    result.push_str(MARK);
    let tail = text.chars().rev().take(available / 3).collect::<Vec<_>>();
    result.extend(tail.into_iter().rev());
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnproductiveEscalation {
    None,
    StrategyChange,
    SettleIncomplete,
}

#[derive(Debug, Default)]
pub struct UnproductiveTurns {
    pub consecutive: u32,
    recent: VecDeque<u64>,
}

impl UnproductiveTurns {
    /// Compare the request AND its result. Two different paths may legitimately
    /// contain identical text. Polls, commands and user interactions have their
    /// own semantics and must not be deduplicated as file observations.
    pub fn observe(&mut self, name: &str, args: &str, output: &str) -> bool {
        let text = output.trim();
        if text.is_empty() || name == "stage" {
            return false;
        }
        if !matches!(
            name,
            "view_file"
                | "view_file_range"
                | "batch_read"
                | "grep_search"
                | "find_files"
                | "list_dir"
                | "read_lines"
                | "rg_search"
                | "git_diff"
                | "git_status"
                | "memory_search"
                | "tool_search"
        ) {
            return true;
        }
        let mut hasher = DefaultHasher::new();
        (name, args, text).hash(&mut hasher);
        let key = hasher.finish();
        if self.recent.contains(&key) {
            return false;
        }
        if self.recent.len() == 64 {
            self.recent.pop_front();
        }
        self.recent.push_back(key);
        true
    }

    pub fn record(&mut self, productive: bool) -> UnproductiveEscalation {
        self.consecutive = if productive {
            0
        } else {
            self.consecutive.saturating_add(1)
        };
        match self.consecutive {
            2 => UnproductiveEscalation::StrategyChange,
            4.. => UnproductiveEscalation::SettleIncomplete,
            _ => UnproductiveEscalation::None,
        }
    }

    pub fn reset(&mut self) {
        self.consecutive = 0;
        self.recent.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_results_keep_unicode_and_terminal_diagnostics() {
        let raw = format!("start {} critical error", "界".repeat(500));
        let clipped = bounded_observation(&raw, 64);
        assert!(clipped.starts_with("start"));
        assert!(clipped.ends_with("critical error"));
        assert_eq!(clipped.chars().count(), 256);
        assert!(bounded_observation(&raw, 0).contains("truncated"));
        assert_eq!(bounded_observation("ok", 1), "ok");
    }
    #[test]
    fn alternating_cached_reads_recover_once_then_stop() {
        use UnproductiveEscalation::*;
        let mut state = UnproductiveTurns::default();
        for (i, expected) in [None, None, None, StrategyChange, None, SettleIncomplete]
            .into_iter()
            .enumerate()
        {
            let fresh = state.observe("view_file", ["a", "b"][i % 2], "same");
            assert_eq!(state.record(fresh), expected);
        }
        state.reset();
        assert!(state.observe("view_file", "a", "same"));
        assert!(state.observe("view_file", "a", "changed"));
    }

    #[test]
    fn evidence_is_bounded_and_excludes_empty_calls() {
        let mut state = UnproductiveTurns::default();
        assert!(!state.observe("view_file", "a", "   "));
        assert!(!state.observe("stage", "a", "ok"));
        for i in 0..100 {
            assert!(state.observe("grep_search", &i.to_string(), "found"));
            assert!(state.observe("run_command", "check", "passed"));
        }
        assert_eq!(state.recent.len(), 64);
        assert!(state.observe("grep_search", "0", "found"));
    }
}
