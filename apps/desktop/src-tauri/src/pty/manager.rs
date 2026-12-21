use parking_lot::Mutex;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

const READ_BUF_SIZE: usize = 64 * 1024;
const _LIVENESS_INTERVAL_S: u64 = 60;

pub struct PtySession {
    pub id: String,
    pub writer: Mutex<Box<dyn Write + Send>>,
    pub pty_master: Mutex<Box<dyn MasterPty + Send>>,
    pub process: Mutex<Box<dyn portable_pty::Child + Send>>,
    pub created_at: Instant,
    pub shell_name: String,
    pub cwd: String,
    pub last_input: Mutex<Instant>,
    pub is_alive: Arc<AtomicBool>,
}

impl PtySession {
    pub fn write_input(&self, data: &[u8]) -> anyhow::Result<()> {
        let mut writer_guard = self.writer.lock();
        let mut input_guard = self.last_input.lock();
        *input_guard = Instant::now();
        writer_guard.write_all(data)?;
        writer_guard.flush()?;
        Ok(())
    }

    pub fn resize(&self, rows: u16, cols: u16) -> anyhow::Result<()> {
        self.pty_master.lock().resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        Ok(())
    }
}

pub struct PtyManager {
    pub sessions: Mutex<HashMap<String, Arc<PtySession>>>,
}

impl PtyManager {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
        }
    }

    pub fn spawn_session<F>(
        &self,
        id: String,
        shell: String,
        cwd: String,
        env_overlay: HashMap<String, String>,
        mut on_output: F,
    ) -> anyhow::Result<Arc<PtySession>>
    where
        F: FnMut(&str, &[u8]) + Send + 'static,
    {
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let mut cmd = CommandBuilder::new(&shell);
        cmd.cwd(&cwd);
        for (k, v) in env_overlay {
            cmd.env(k, v);
        }

        let process = pair.slave.spawn_command(cmd)?;
        let writer = pair.master.take_writer()?;
        let mut reader = pair.master.try_clone_reader()?;

        let is_alive = Arc::new(AtomicBool::new(true));
        let is_alive_clone = is_alive.clone();
        let session_id = id.clone();

        // Spawn background PTY reader thread with 64KB buffer
        std::thread::spawn(move || {
            let mut buf = [0u8; READ_BUF_SIZE];
            while is_alive_clone.load(Ordering::Relaxed) {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        on_output(&session_id, &buf[..n]);
                    }
                    Err(_) => break,
                }
            }
            is_alive_clone.store(false, Ordering::Relaxed);
        });

        let session = Arc::new(PtySession {
            id: id.clone(),
            writer: Mutex::new(writer),
            pty_master: Mutex::new(pair.master),
            process: Mutex::new(process),
            created_at: Instant::now(),
            shell_name: shell,
            cwd,
            last_input: Mutex::new(Instant::now()),
            is_alive,
        });

        self.sessions.lock().insert(id, session.clone());
        Ok(session)
    }

    pub fn terminate(&self, id: &str) -> bool {
        if let Some(session) = self.sessions.lock().remove(id) {
            session.is_alive.store(false, Ordering::Relaxed);
            true
        } else {
            false
        }
    }
}

impl Default for PtyManager {
    fn default() -> Self {
        Self::new()
    }
}
