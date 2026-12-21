//! The server implementation of [`haru_host::HaruHost`].
//!
//! One `LocalHost` per task. It owns the workspace confinement decision (the
//! request's `dir`, validated by the HTTP layer), the artifact data directory,
//! the SSE sink, the cancellation flag and git checkpoints.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use haru_host::{Access, Checkpoint, HaruHost};

use crate::{emit_task, TaskStore};

/// Anything that wants the host's progress events. Tasks write them into the
/// task view and SSE bus; orchestrations write them into the run's event log.
pub trait HostSink: Send + Sync {
    fn emit(&self, kind: &str, message: &str);
}

#[derive(Clone)]
pub struct TaskSink {
    pub tasks: TaskStore,
    pub task_id: String,
}

impl TaskSink {
    pub fn emit(&self, kind: &str, message: &str) {
        emit_task(&self.tasks, &self.task_id, kind, message);
    }
}

impl HostSink for TaskSink {
    fn emit(&self, kind: &str, message: &str) {
        TaskSink::emit(self, kind, message);
    }
}

pub struct LocalHost {
    workspace: PathBuf,
    data_dir: PathBuf,
    access: Access,
    sink: Arc<dyn HostSink>,
    cancel: Arc<AtomicBool>,
}

impl LocalHost {
    pub fn new(
        workspace: PathBuf,
        data_dir: PathBuf,
        access: Access,
        sink: Arc<dyn HostSink>,
        cancel: Arc<AtomicBool>,
    ) -> Self {
        Self {
            workspace,
            data_dir,
            access,
            sink,
            cancel,
        }
    }
}

impl HaruHost for LocalHost {
    fn workspace(&self) -> &Path {
        &self.workspace
    }

    fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn access(&self) -> Access {
        self.access
    }

    fn emit(&self, kind: &str, message: &str) {
        self.sink.emit(kind, message);
    }

    fn checkpoint(&self, label: &str) -> Result<Checkpoint, String> {
        let checkpoint = crate::checkpoint::create(&self.workspace, &self.data_dir, label)?;
        self.emit(
            "checkpoint",
            &format!("{} {}", checkpoint.short, label.trim()),
        );
        Ok(checkpoint)
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}
