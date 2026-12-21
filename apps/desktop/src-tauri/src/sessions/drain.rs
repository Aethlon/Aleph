use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdmittedPrompt {
    pub prompt_id: String,
    pub user_text: String,
    pub admitted_at_ms: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionDrainState {
    Idle,
    PromotingInput,
    RunningProviderTurn,
    AwaitingToolSettlement,
    Completed,
}

pub struct SessionDrain {
    pub session_id: String,
    pub state: SessionDrainState,
    pub inbox: VecDeque<AdmittedPrompt>,
    pub max_turns_per_drain: u32,
    pub turn_count: u32,
}

impl SessionDrain {
    pub fn new(session_id: &str) -> Self {
        Self {
            session_id: session_id.to_string(),
            state: SessionDrainState::Idle,
            inbox: VecDeque::new(),
            max_turns_per_drain: 20,
            turn_count: 0,
        }
    }

    pub fn admit_prompt(&mut self, text: &str) -> String {
        let prompt_id = uuid::Uuid::new_v4().to_string();
        let prompt = AdmittedPrompt {
            prompt_id: prompt_id.clone(),
            user_text: text.to_string(),
            admitted_at_ms: chrono::Utc::now().timestamp_millis() as u64,
        };
        self.inbox.push_back(prompt);
        prompt_id
    }

    pub fn promote_next_prompt(&mut self) -> Option<AdmittedPrompt> {
        if let Some(prompt) = self.inbox.pop_front() {
            self.state = SessionDrainState::PromotingInput;
            self.turn_count = 0; // reset turn allowance on new prompt promotion
            Some(prompt)
        } else {
            if self.state != SessionDrainState::AwaitingToolSettlement {
                self.state = SessionDrainState::Idle;
            }
            None
        }
    }

    pub fn can_continue_turn(&self) -> bool {
        self.turn_count < self.max_turns_per_drain
    }

    pub fn record_turn(&mut self) {
        self.turn_count += 1;
        self.state = SessionDrainState::RunningProviderTurn;
    }
}
