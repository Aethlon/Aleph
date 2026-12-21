use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc;
use tracing::info;

#[derive(Clone, Copy)]
pub enum PriorityLane {
    Interactive,
    Visible,
    Workspace,
    Idle,
}

pub struct PriorityTask {
    pub lane: PriorityLane,
    pub task_name: String,
    pub action: Box<dyn FnOnce() + Send + 'static>,
}

struct WorkerChannels {
    interactive_rx: mpsc::Receiver<PriorityTask>,
    visible_rx: mpsc::Receiver<PriorityTask>,
    workspace_rx: mpsc::Receiver<PriorityTask>,
    idle_rx: mpsc::Receiver<PriorityTask>,
}

/// 4-lane priority task scheduler.
///
/// IMPORTANT: `new()` never touches the tokio runtime (it is constructed via
/// `.manage(...)` before Tauri's runtime exists). The worker loop is spawned
/// lazily on the first `submit()` call, which always happens inside an async
/// tauri-command context.
pub struct MemoryScheduler {
    interactive_tx: mpsc::Sender<PriorityTask>,
    visible_tx: mpsc::Sender<PriorityTask>,
    workspace_tx: mpsc::Sender<PriorityTask>,
    idle_tx: mpsc::Sender<PriorityTask>,
    channels: parking_lot::Mutex<Option<WorkerChannels>>,
    spawned: AtomicBool,
}

impl Default for MemoryScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryScheduler {
    pub fn new() -> Self {
        let (interactive_tx, interactive_rx) = mpsc::channel::<PriorityTask>(100);
        let (visible_tx, visible_rx) = mpsc::channel::<PriorityTask>(500);
        let (workspace_tx, workspace_rx) = mpsc::channel::<PriorityTask>(1000);
        let (idle_tx, idle_rx) = mpsc::channel::<PriorityTask>(2000);

        info!("4-lane HARU MemoryScheduler initialized (lazy worker).");
        Self {
            interactive_tx,
            visible_tx,
            workspace_tx,
            idle_tx,
            channels: parking_lot::Mutex::new(Some(WorkerChannels {
                interactive_rx,
                visible_rx,
                workspace_rx,
                idle_rx,
            })),
            spawned: AtomicBool::new(false),
        }
    }

    /// Spawn the worker loop once, on first use (inside the tokio runtime).
    fn ensure_worker(&self) {
        if self.spawned.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(channels) = self.channels.lock().take() else {
            return;
        };
        tokio::spawn(async move {
            let WorkerChannels {
                mut interactive_rx,
                mut visible_rx,
                mut workspace_rx,
                mut idle_rx,
            } = channels;
            loop {
                if let Ok(task) = interactive_rx.try_recv() {
                    (task.action)();
                    continue;
                }
                if let Ok(task) = visible_rx.try_recv() {
                    (task.action)();
                    continue;
                }
                if let Ok(task) = workspace_rx.try_recv() {
                    (task.action)();
                    continue;
                }
                if let Ok(task) = idle_rx.try_recv() {
                    (task.action)();
                    continue;
                }
                tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
            }
        });
    }

    pub async fn submit(
        &self,
        lane: PriorityLane,
        name: String,
        action: impl FnOnce() + Send + 'static,
    ) {
        self.ensure_worker();
        let task = PriorityTask {
            lane,
            task_name: name,
            action: Box::new(action),
        };
        let tx = match lane {
            PriorityLane::Interactive => &self.interactive_tx,
            PriorityLane::Visible => &self.visible_tx,
            PriorityLane::Workspace => &self.workspace_tx,
            PriorityLane::Idle => &self.idle_tx,
        };
        let _ = tx.send(task).await;
    }
}
