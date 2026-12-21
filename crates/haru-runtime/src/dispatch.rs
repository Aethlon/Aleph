//! Shared tool-dispatch scheduling.
//!
//! The desktop harness and the headless server both run batches of read-only
//! tool calls. This module owns the bounded-concurrency scheduler and the
//! cooperative cancellation policy so the two loops cannot drift: at most N
//! reads in flight, an abort observed on every poll, and a short grace window
//! for in-flight work before the batch is dropped.
//!
//! The caller supplies the futures and the cancellation source; this module
//! never knows what a tool result is.

use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use futures::stream::StreamExt;

/// A boxed tool future carrying its original call index and elapsed time.
pub type IndexedFuture<T> = BoxFuture<'static, (usize, T, i64)>;

/// Cooperative cancellation for a batch. Implementations latch an observed
/// abort so a cleared global flag cannot restart scheduling.
pub trait Cancellation: Send + Sync {
    fn cancelled(&self) -> bool;
}

#[derive(Debug, Clone, Copy)]
pub struct BatchLimits {
    /// Maximum futures polled at once. Values below 1 are treated as 1.
    pub max_concurrent: usize,
    /// How often an in-flight batch checks cancellation.
    pub poll_interval: Duration,
    /// After cancellation is observed, how long in-flight work may still
    /// finish before the batch is dropped.
    pub cancel_grace: Duration,
}

impl Default for BatchLimits {
    fn default() -> Self {
        Self {
            max_concurrent: 4,
            poll_interval: Duration::from_millis(100),
            cancel_grace: Duration::from_millis(2_000),
        }
    }
}

/// Drain a batch at up to [`BatchLimits::max_concurrent`], returning
/// completions in completion order. The caller restores call order.
///
/// Cancellation is checked synchronously on entry so an abort is observed even
/// when the stream keeps producing results and the timer branch rarely wins.
/// After the grace window the remaining futures are dropped; the caller records
/// a cancellation result for every index that never completed.
pub async fn drain_read_batch<T, C>(
    batch: Vec<IndexedFuture<T>>,
    cancel: &C,
    limits: BatchLimits,
) -> Vec<(usize, T, i64)>
where
    T: Send + 'static,
    C: Cancellation + ?Sized,
{
    let mut stream =
        Box::pin(futures::stream::iter(batch).buffer_unordered(limits.max_concurrent.max(1)));
    let mut done = Vec::new();
    let mut abort_seen_at: Option<Instant> = None;

    loop {
        if abort_seen_at.is_none() && cancel.cancelled() {
            abort_seen_at = Some(Instant::now());
        }
        if abort_seen_at
            .map(|at| at.elapsed() >= limits.cancel_grace)
            .unwrap_or(false)
        {
            break;
        }

        tokio::select! {
            biased;
            item = stream.next() => {
                match item {
                    Some(item) => done.push(item),
                    None => break,
                }
            }
            _ = tokio::time::sleep(limits.poll_interval) => {}
        }
    }

    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    struct Never;

    impl Cancellation for Never {
        fn cancelled(&self) -> bool {
            false
        }
    }

    struct Flag(Arc<AtomicBool>);

    impl Cancellation for Flag {
        fn cancelled(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
    }

    #[tokio::test]
    async fn respects_the_concurrency_limit_and_keeps_indices() {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut batch: Vec<IndexedFuture<usize>> = Vec::new();
        for index in 0..6usize {
            let active = active.clone();
            let peak = peak.clone();
            batch.push(Box::pin(async move {
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(15)).await;
                active.fetch_sub(1, Ordering::SeqCst);
                (index, index * 10, index as i64)
            }));
        }

        let done = drain_read_batch(
            batch,
            &Never,
            BatchLimits {
                max_concurrent: 2,
                ..Default::default()
            },
        )
        .await;

        assert_eq!(done.len(), 6);
        assert!(peak.load(Ordering::SeqCst) <= 2);
        let mut indices: Vec<usize> = done.iter().map(|(index, _, _)| *index).collect();
        indices.sort_unstable();
        assert_eq!(indices, vec![0, 1, 2, 3, 4, 5]);
    }

    #[tokio::test]
    async fn cancellation_drops_slow_work_after_the_grace_window() {
        let flag = Arc::new(AtomicBool::new(true));
        let mut batch: Vec<IndexedFuture<usize>> = Vec::new();
        for index in 0..3usize {
            batch.push(Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(500)).await;
                (index, index, index as i64)
            }));
        }

        let started = Instant::now();
        let done = drain_read_batch(
            batch,
            &Flag(flag),
            BatchLimits {
                max_concurrent: 1,
                poll_interval: Duration::from_millis(5),
                cancel_grace: Duration::from_millis(20),
            },
        )
        .await;

        assert!(done.is_empty());
        assert!(
            started.elapsed() < Duration::from_millis(400),
            "batch took {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn a_completed_batch_returns_every_result() {
        let mut batch: Vec<IndexedFuture<usize>> = Vec::new();
        batch.push(Box::pin(async {
            tokio::time::sleep(Duration::from_millis(25)).await;
            (0usize, 1usize, 25i64)
        }));
        batch.push(Box::pin(async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            (1usize, 2usize, 5i64)
        }));

        let done = drain_read_batch(batch, &Never, BatchLimits::default()).await;
        assert_eq!(done.len(), 2);
        assert_eq!(done[0].0, 1, "completion order is preserved");
    }
}
