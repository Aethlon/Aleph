use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use crate::indexer::actor::{FileActor, ActorMessage};

pub struct ActorSupervisor {
    actors: Arc<Mutex<HashMap<PathBuf, (mpsc::Sender<ActorMessage>, CancellationToken)>>>,
}

impl ActorSupervisor {
    pub fn new() -> Self {
        Self {
            actors: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn get_or_spawn(&self, path: PathBuf) -> mpsc::Sender<ActorMessage> {
        let mut map = self.actors.lock().unwrap();
        if let Some((sender, cancel)) = map.get(&path) {
            if !cancel.is_cancelled() {
                return sender.clone();
            }
        }

        let (sender, cancel) = FileActor::spawn(path.clone());
        map.insert(path, (sender.clone(), cancel));
        sender
    }
}
