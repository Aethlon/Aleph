use std::path::PathBuf;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::info;

pub enum ActorMessage {
    ParseContent { content: String, reply: tokio::sync::oneshot::Sender<String> },
    Hibernate,
}

pub struct FileActor {
    file_path: PathBuf,
    receiver: mpsc::Receiver<ActorMessage>,
    cancellation_token: CancellationToken,
    is_hibernated: bool,
}

impl FileActor {
    pub fn spawn(file_path: PathBuf) -> (mpsc::Sender<ActorMessage>, CancellationToken) {
        let (sender, receiver) = mpsc::channel(32);
        let cancellation_token = CancellationToken::new();
        let cancel_clone = cancellation_token.clone();

        let mut actor = Self {
            file_path,
            receiver,
            cancellation_token: cancel_clone,
            is_hibernated: false,
        };

        tokio::spawn(async move {
            actor.run().await;
        });

        (sender, cancellation_token)
    }

    async fn run(&mut self) {
        while let Some(msg) = self.receiver.recv().await {
            if self.cancellation_token.is_cancelled() {
                info!("FileActor for {:?} cancelled.", self.file_path);
                break;
            }

            match msg {
                ActorMessage::ParseContent { content, reply } => {
                    self.is_hibernated = false;
                    let hash = crate::indexer::merkle::MerkleTreeBuilder::compute_ast_hash("file", &content, &[]);
                    let _ = reply.send(hash);
                }
                ActorMessage::Hibernate => {
                    self.is_hibernated = true;
                    info!("FileActor for {:?} hibernated.", self.file_path);
                }
            }
        }
    }
}
