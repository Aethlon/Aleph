//! Scripted stream for `haru --demo`: the whole agent window (cards, tools,
//! diffs, retry, question) without a daemon or a provider key.
//!
//! The script is a list of `(tick, event)` pairs; the app clock in `App`
//! advances it, so the demo is deterministic and testable.

use std::collections::VecDeque;

use crate::client::{CliEvent, PendingQuestion, QuestionItem, StreamEvent};

/// One scripted run, in 66 ms ticks.
pub fn events() -> VecDeque<(u64, CliEvent)> {
    let mut queue = VecDeque::new();
    let mut at = 0u64;
    let mut push = |delay: u64, event: CliEvent| {
        at += delay;
        queue.push_back((at, event));
    };

    push(
        2,
        CliEvent::Stream(StreamEvent::Notice(
            "demo mode · no daemon, no provider key".to_string(),
        )),
    );
    push(
        2,
        CliEvent::Stream(StreamEvent::Retry {
            attempt: 1,
            delay_ms: 600,
        }),
    );
    push(
        4,
        CliEvent::Stream(StreamEvent::Text("# Demo answer\n\n".to_string())),
    );
    push(
        1,
        CliEvent::Stream(StreamEvent::Text(
            "This window is the real TUI fed by a scripted stream: **streaming markdown**, a code block, a coloured diff, compact tool traces, plan and approval cards.\n"
                .to_string(),
        )),
    );
    push(
        2,
        CliEvent::Stream(StreamEvent::ToolStart {
            name: "view_file".to_string(),
            hint: "crates/haru-cli/src/tui/demo.rs".to_string(),
        }),
    );
    push(
        2,
        CliEvent::Stream(StreamEvent::ToolEnd {
            name: "view_file".to_string(),
            ok: true,
            error: None,
        }),
    );
    push(
        2,
        CliEvent::Stream(StreamEvent::Text(
            "```rust\nfn main() {\n    println!(\"hello from haru\");\n}\n```\n".to_string(),
        )),
    );
    push(
        2,
        CliEvent::Stream(StreamEvent::Text(
            "```diff\n@@ -1,3 +1,3 @@\n-old line\n+new line\n context\n```\n".to_string(),
        )),
    );
    push(
        3,
        CliEvent::Plan {
            plan_id: "demo-plan".to_string(),
            goal: "show the whole window".to_string(),
            steps: vec![
                "stream a markdown answer".to_string(),
                "draw a plan card".to_string(),
                "ask a question".to_string(),
            ],
        },
    );
    push(
        2,
        CliEvent::ToolApproval {
            approval_id: "demo-approval".to_string(),
            sentence: "Haru wants to run: cargo test -p haru-cli".to_string(),
        },
    );
    push(2, CliEvent::ToolApprovalResolved { approved: true });
    push(
        2,
        CliEvent::Stream(StreamEvent::Text(
            "- lists keep their shape\n- `inline code` stays quiet\n- wide 你好 characters stay aligned\n"
                .to_string(),
        )),
    );
    push(
        2,
        CliEvent::Stream(StreamEvent::Verification {
            ok: true,
            detail: "green".to_string(),
        }),
    );
    push(
        2,
        CliEvent::Stream(StreamEvent::Step {
            tokens: 1280,
            tool_calls: 2,
        }),
    );
    push(
        2,
        CliEvent::Stream(StreamEvent::Finish {
            summary: "demo finished".to_string(),
        }),
    );
    queue
}

/// A pending question the demo leaves on screen after the run, so `/answer`
/// and the answer prompt can be tried offline.
pub fn question() -> PendingQuestion {
    PendingQuestion {
        question_id: "demo-question".to_string(),
        session_id: "demo-session".to_string(),
        thread_id: "demo-thread".to_string(),
        header: Some("Demo question".to_string()),
        questions: vec![QuestionItem {
            question: "Which database should the demo use?".to_string(),
            options: vec!["SQLite".to_string(), "Postgres".to_string()],
            multi_select: false,
            allow_other: true,
        }],
        allow_other: true,
        answerable: true,
        blocked_reason: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_is_ordered_and_covers_every_card() {
        let events = events();
        assert!(events.len() >= 10);
        let mut last = 0;
        let mut saw_plan = false;
        let mut saw_approval = false;
        let mut saw_diff = false;
        let mut saw_retry = false;
        for (at, event) in &events {
            assert!(*at >= last, "ticks must not go backwards");
            last = *at;
            match event {
                CliEvent::Plan { .. } => saw_plan = true,
                CliEvent::ToolApproval { .. } => saw_approval = true,
                CliEvent::Stream(StreamEvent::Retry { .. }) => saw_retry = true,
                CliEvent::Stream(StreamEvent::Text(text)) if text.contains("```diff") => {
                    saw_diff = true
                }
                _ => {}
            }
        }
        assert!(saw_plan && saw_approval && saw_diff && saw_retry);
    }

    #[test]
    fn question_is_answerable_and_lists_options() {
        let question = question();
        assert!(question.answerable);
        assert_eq!(question.questions[0].options.len(), 2);
    }
}
