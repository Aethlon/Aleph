//! A tiny, dependency-free harness self-test that can run from the release
//! binary (`haru.exe --self-test`). It exists because the Windows GNU test
//! executable cannot always start under the Tauri/WebView2 loader; this path
//! exercises the pure harness invariants without creating a window or DB.

use crate::agent::goals::ThreadGoal;

fn ok(name: &str) {
    println!("ok  {name}");
}

pub fn run() -> i32 {
    let mut failed = 0usize;
    let mut check = |name: &str, condition: bool| {
        if condition {
            ok(name);
        } else {
            eprintln!("FAIL {name}");
            failed += 1;
        }
    };

    let preamble = "Completed the audit. Findings below are from the source.";
    let summary = "Completed the audit.\n\n## Findings\n1. Budget and compaction behavior.\n2. Loop detection and progress.\n3. Verification evidence.\n4. Tool history and durability.\n5. Completion gate behavior.";
    check(
        "final answer prefers a longer summary over a preamble",
        crate::agent::run_loop::pick_visible_answer(preamble, Some(summary)) == summary,
    );
    check(
        "final answer keeps ordinary prose",
        crate::agent::run_loop::pick_visible_answer("A real answer.", Some("Done."))
            == "A real answer.",
    );

    let goal = ThreadGoal {
        thread_id: "self-test".into(),
        goal: "ship".into(),
        definition_of_done: vec!["tests pass".into()],
        constraints: vec![],
        side_notes: vec![],
        updated_at_ms: 0,
    };
    check(
        "goal gate rejects a missing Goal check",
        crate::agent::run_loop::goal_check_gap(&goal, "Done.").is_some(),
    );
    check(
        "goal gate accepts checked evidence",
        crate::agent::run_loop::goal_check_gap(
            &goal,
            "## Goal check\n- [x] tests pass - cargo test: 42 passed\n",
        )
        .is_none(),
    );
    check(
        "goal gate rejects an unchecked item",
        crate::agent::run_loop::goal_check_gap(
            &goal,
            "## Goal check\n- [ ] tests pass - blocked\n",
        )
        .is_some(),
    );

    check(
        "provider JSON envelope becomes prose",
        crate::swarm::llm::parse_structured_envelope(
            "```json\n{\"explanation\":\"Done.\",\"summary\":\"report\",\"done\":true}\n```",
        )
        .is_some(),
    );
    check(
        "ordinary text is not an envelope",
        crate::swarm::llm::parse_structured_envelope("just prose").is_none(),
    );

    let long = "x".repeat(5000);
    let serialized = crate::agent::compaction::serialize_history(&[serde_json::json!({
        "role": "user",
        "content": long,
    })]);
    check(
        "compaction keeps full messages",
        serialized.chars().count() > 5000,
    );

    if failed == 0 {
        println!("self-test: all checks passed");
        0
    } else {
        eprintln!("self-test: {failed} check(s) failed");
        1
    }
}
