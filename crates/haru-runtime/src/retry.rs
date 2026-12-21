//! Shared retry policy for one model turn.
//!
//! The desktop harness owns provider failover, streaming and typed errors, but
//! the schedule itself is policy: three same-provider attempts at 2s/4s/8s, a
//! provider `retry-after` that wins over the fixed delay, and a hard ceiling so
//! a hostile or mistaken header cannot wedge a session.

/// Backoff schedule for retryable model-turn failures.
#[derive(Debug, Clone, Copy)]
pub struct RetrySchedule {
    /// Delay in seconds for each same-provider retry.
    pub backoff_secs: &'static [u64],
    /// Ceiling on a provider-supplied `retry-after`.
    pub max_retry_after_secs: u64,
}

impl Default for RetrySchedule {
    fn default() -> Self {
        Self {
            backoff_secs: &[2, 4, 8],
            max_retry_after_secs: 600,
        }
    }
}

impl RetrySchedule {
    /// Number of retries this schedule allows after the first attempt.
    pub fn max_retries(&self) -> usize {
        self.backoff_secs.len()
    }

    /// Wait before retry `attempt` (0-based), or `None` when the schedule is
    /// exhausted. A provider `retry_after` raises the delay but is capped.
    pub fn wait_secs(&self, attempt: usize, retry_after: Option<u64>) -> Option<u64> {
        let base = *self.backoff_secs.get(attempt)?;
        Some(match retry_after {
            Some(seconds) => base.max(seconds.min(self.max_retry_after_secs)),
            None => base,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_schedule_is_two_four_eight() {
        let schedule = RetrySchedule::default();
        assert_eq!(schedule.max_retries(), 3);
        assert_eq!(schedule.wait_secs(0, None), Some(2));
        assert_eq!(schedule.wait_secs(1, None), Some(4));
        assert_eq!(schedule.wait_secs(2, None), Some(8));
        assert_eq!(schedule.wait_secs(3, None), None);
    }

    #[test]
    fn retry_after_wins_but_is_capped() {
        let schedule = RetrySchedule::default();
        assert_eq!(schedule.wait_secs(0, Some(30)), Some(30));
        assert_eq!(schedule.wait_secs(1, Some(1)), Some(4));
        assert_eq!(schedule.wait_secs(0, Some(86_400)), Some(600));
    }
}
