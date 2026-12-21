use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextEpoch {
    pub epoch_id: String,
    pub baseline_system_prompt: String,
    pub created_at_ms: u64,
    pub is_active: bool,
}

pub struct CompactionEngine {
    pub active_epoch: Option<ContextEpoch>,
    pub max_tokens_before_compaction: usize,
}

impl Default for CompactionEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl CompactionEngine {
    pub fn new() -> Self {
        Self {
            active_epoch: None,
            max_tokens_before_compaction: 100_000,
        }
    }

    pub fn initialize_epoch(&mut self, baseline_prompt: &str) -> ContextEpoch {
        let epoch = ContextEpoch {
            epoch_id: uuid::Uuid::new_v4().to_string(),
            baseline_system_prompt: baseline_prompt.to_string(),
            created_at_ms: chrono::Utc::now().timestamp_millis() as u64,
            is_active: true,
        };
        self.active_epoch = Some(epoch.clone());
        epoch
    }

    pub fn should_compact(&self, estimated_current_tokens: usize) -> bool {
        estimated_current_tokens >= self.max_tokens_before_compaction
    }

    pub fn compact(&mut self, summary_text: &str) -> ContextEpoch {
        let new_baseline = format!(
            "=== COMPACTED CONTEXT SUMMARY (NEW EPOCH) ===\n{}",
            summary_text
        );
        self.initialize_epoch(&new_baseline)
    }
}
