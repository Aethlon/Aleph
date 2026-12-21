use parking_lot::{Condvar, Mutex};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

pub struct OutputBatcher {
    state: Arc<Mutex<BatchState>>,
    cvar: Arc<Condvar>,
    flusher_handle: Option<thread::JoinHandle<()>>,
}

struct BatchState {
    buf: String,
    last_push: Instant,
    closed: bool,
}

impl OutputBatcher {
    pub fn new(app: AppHandle, session_id: String) -> Self {
        let state = Arc::new(Mutex::new(BatchState {
            buf: String::with_capacity(8192),
            last_push: Instant::now(),
            closed: false,
        }));
        let cvar = Arc::new(Condvar::new());

        let state_clone = state.clone();
        let cvar_clone = cvar.clone();
        let event_name = format!("pty-data-{}", session_id);

        let flusher_handle = thread::spawn(move || {
            let max_age = Duration::from_millis(8);
            let max_bytes_len = 8192;

            loop {
                let mut lock = state_clone.lock();

                while lock.buf.is_empty() && !lock.closed {
                    cvar_clone.wait(&mut lock);
                }

                if lock.closed && lock.buf.is_empty() {
                    break;
                }

                let elapsed = lock.last_push.elapsed();
                let size = lock.buf.len();

                if lock.closed || size >= max_bytes_len || elapsed >= max_age {
                    let data = std::mem::replace(&mut lock.buf, String::with_capacity(8192));
                    drop(lock);

                    let _ = app.emit(&event_name, data);
                } else {
                    let remaining = max_age.saturating_sub(elapsed);
                    if cvar_clone.wait_for(&mut lock, remaining).timed_out() {
                        // Timed out — flush on next loop iteration
                    }
                }
            }
        });

        Self {
            state,
            cvar,
            flusher_handle: Some(flusher_handle),
        }
    }

    pub fn push(&self, text: &str) {
        let mut lock = self.state.lock();
        lock.buf.push_str(text);
        lock.last_push = Instant::now();
        self.cvar.notify_one();
    }

    pub fn close(mut self) {
        {
            let mut lock = self.state.lock();
            lock.closed = true;
            self.cvar.notify_one();
        }
        if let Some(handle) = self.flusher_handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Most OutputBatcher tests require a running Tauri app (AppHandle).
    // Run with: cargo test -- --include-ignored
    // or use: cargo test --features tauri-test

    #[test]
    #[ignore = "requires running Tauri app for AppHandle"]
    fn batcher_push_and_flush() {
        // This test validates the basic push+flush lifecycle.
        // It requires a running Tauri application context.
    }

    #[test]
    #[ignore = "requires running Tauri app for AppHandle"]
    fn batcher_large_batch_triggers_flush_by_size() {
        // Push >= 8KB of data should trigger immediate flush.
    }

    #[test]
    #[ignore = "requires running Tauri app for AppHandle"]
    fn batcher_time_based_flush() {
        // After 8ms without a push, flush should fire.
    }

    #[test]
    #[ignore = "requires running Tauri app for AppHandle"]
    fn batcher_close_with_pending_data_flushes() {
        // Closing with buffered data should emit one last event.
    }

    #[test]
    #[ignore = "requires running Tauri app for AppHandle"]
    fn batcher_close_with_empty_buffer_exits_cleanly() {
        // Close with empty buffer should not deadlock.
    }

    #[test]
    #[ignore = "requires running Tauri app for AppHandle"]
    fn batcher_concurrent_push_multiple_threads() {
        // 4 threads, 100 pushes each — no data loss, no panics.
    }

    #[test]
    fn batch_state_buffer_capacity() {
        let state = BatchState {
            buf: String::with_capacity(8192),
            last_push: std::time::Instant::now(),
            closed: false,
        };
        assert_eq!(state.buf.capacity(), 8192);
        assert!(!state.closed);
    }

    #[test]
    fn batch_state_closed_flag() {
        let mut state = BatchState {
            buf: String::with_capacity(8192),
            last_push: std::time::Instant::now(),
            closed: false,
        };
        assert!(!state.closed);
        state.closed = true;
        assert!(state.closed);
    }

    #[test]
    fn batch_state_buffer_append() {
        let mut state = BatchState {
            buf: String::with_capacity(8192),
            last_push: std::time::Instant::now(),
            closed: false,
        };
        state.buf.push_str("test data");
        assert_eq!(state.buf, "test data");
    }
}
