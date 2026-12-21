//! Bounded exponential reconnect backoff with jitter.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Return `(min, max)` bounds for the delay before a reconnect attempt.
/// `attempt` starts at 1. Authentication failures use a slower 30-60 second
/// range so revoked credentials do not create a tight retry loop.
pub fn backoff_bounds(attempt: u32, auth_failure: bool) -> (Duration, Duration) {
    let attempt = attempt.clamp(1, 16);
    let (base_ms, cap_ms) = if auth_failure {
        (30_000u64, 60_000u64)
    } else {
        (1_000u64, 30_000u64)
    };
    let factor = 1u64 << (attempt - 1).min(6);
    let nominal = base_ms.saturating_mul(factor).min(cap_ms);
    let min = (nominal * 80 / 100).max(500);
    let max = (nominal * 120 / 100).min(cap_ms);
    (Duration::from_millis(min), Duration::from_millis(max))
}

/// Compute a jittered delay in the bounds returned by [`backoff_bounds`].
pub fn backoff_delay(attempt: u32, auth_failure: bool) -> Duration {
    let (min, max) = backoff_bounds(attempt, auth_failure);
    let span = max.saturating_sub(min).as_millis() as u64;
    if span == 0 {
        return min;
    }
    // Jitter does not need cryptographic randomness; mix the clock and PID.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 ^ (d.as_secs() << 7))
        .unwrap_or(0);
    let mixed = nanos
        .wrapping_mul(6364136223846793005)
        .wrapping_add(std::process::id() as u64)
        .wrapping_add(attempt as u64 * 1442695040888963407);
    let offset = (mixed >> 16) % (span + 1);
    min + Duration::from_millis(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_backoff_grows_and_caps() {
        let (min1, max1) = backoff_bounds(1, false);
        let (min4, _max4) = backoff_bounds(4, false);
        assert!(min1 >= Duration::from_millis(800));
        assert!(max1 <= Duration::from_millis(1200));
        assert!(min4 > max1);
        let (_, max_large) = backoff_bounds(50, false);
        assert!(max_large <= Duration::from_secs(30));
    }

    #[test]
    fn auth_failures_back_off_slower() {
        let (min, max) = backoff_bounds(1, true);
        assert!(min >= Duration::from_secs(24));
        assert!(max <= Duration::from_secs(60));
        let (_, max_large) = backoff_bounds(99, true);
        assert!(max_large <= Duration::from_secs(60));
    }

    #[test]
    fn delay_is_within_bounds() {
        for attempt in 1..10 {
            for auth in [false, true] {
                let (min, max) = backoff_bounds(attempt, auth);
                for _ in 0..20 {
                    let d = backoff_delay(attempt, auth);
                    assert!(d >= min && d <= max, "{d:?} not in [{min:?}, {max:?}]");
                }
            }
        }
    }
}
