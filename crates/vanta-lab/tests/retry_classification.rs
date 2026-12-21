//! Executable proof for HARU's soft-retry classification.
//!
//! **This is a REPLICA.** The real gate, `agent::run_loop::turn_retryable`, is a
//! private `fn` in a private module of the `haru_lib` crate, and `haru` is the
//! workspace *root* package (deliberately not a member), so nothing under
//! `crates/` can depend on it without a dependency cycle. The functions
//! below are copies of:
//!
//! * `llm::error::LlmError` + its `Display` impl  -> `apps/desktop/src-tauri/src/llm/error.rs`
//! * `llm::error::LlmError::is_retryable`          -> `apps/desktop/src-tauri/src/llm/error.rs`
//! * `agent::run_loop::turn_retryable`             -> `apps/desktop/src-tauri/src/agent/run_loop.rs`
//! * `swarm::llm::is_retryable_error` + its helpers (the *live* gate)
//!   -> `apps/desktop/src-tauri/src/swarm/llm.rs`
//!
//! History, because it is the whole point of the file: the replica originally
//! existed to show that the real `turn_retryable` never ran in production, since
//! `call_with_retry` short-circuited before it could be read. That has been
//! fixed, and so has the prose gate it fell back to - which searched for
//! `http 429` in a rendering that reads `llm rate limited (retry after
//! Some(2)s): slow down`, so rate limiting got zero retries. The live gate now
//! recovers the `LlmError` *variant* and asks `is_retryable`, so this replica
//! asserts the table below actually holds.

/// Verbatim copy of `LlmError` from `apps/desktop/src-tauri/src/llm/error.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LlmError {
    Auth(String),
    RateLimited {
        retry_after: Option<u64>,
        detail: String,
    },
    Transport(String),
    BadRequest(String),
    BadResponse(String),
    Timeout(String),
    Cancelled(String),
    ModelNotFound(String),
    ContentFiltered(String),
    Internal(String),
}

impl std::fmt::Display for LlmError {
    // Verbatim from the `#[error(...)]` attributes in `apps/desktop/src-tauri/src/llm/error.rs`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LlmError::Auth(s) => write!(f, "llm auth failed: {s}"),
            LlmError::RateLimited {
                retry_after,
                detail,
            } => write!(
                f,
                "llm rate limited (retry after {retry_after:?}s): {detail}"
            ),
            LlmError::Transport(s) => write!(f, "llm transport error: {s}"),
            LlmError::BadRequest(s) => write!(f, "llm bad request: {s}"),
            LlmError::BadResponse(s) => write!(f, "llm bad response: {s}"),
            LlmError::Timeout(s) => write!(f, "llm request timed out: {s}"),
            LlmError::Cancelled(s) => write!(f, "llm call cancelled: {s}"),
            LlmError::ModelNotFound(s) => write!(f, "llm model not found: {s}"),
            LlmError::ContentFiltered(s) => write!(f, "llm content filtered: {s}"),
            LlmError::Internal(s) => write!(f, "llm internal error: {s}"),
        }
    }
}

/// Verbatim copy of `LlmError::is_retryable` (`apps/desktop/src-tauri/src/llm/error.rs:64`).
impl LlmError {
    fn is_retryable(&self) -> bool {
        matches!(
            self,
            LlmError::Auth(_)
                | LlmError::RateLimited { .. }
                | LlmError::Transport(_)
                | LlmError::Timeout(_)
        )
    }

    /// Verbatim copy of `status()` (`apps/desktop/src-tauri/src/llm/error.rs`).
    fn status(&self) -> Option<u16> {
        match self {
            LlmError::Auth(_) => Some(401),
            LlmError::RateLimited { .. } => Some(429),
            LlmError::ModelNotFound(_) => Some(404),
            LlmError::Timeout(_) => Some(408),
            LlmError::BadRequest(_) | LlmError::ContentFiltered(_) => Some(400),
            LlmError::Transport(d) => {
                let idx = d.find("HTTP ")? + 5;
                let digits: String = d[idx..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                digits.parse().ok()
            }
            LlmError::BadResponse(_) | LlmError::Cancelled(_) | LlmError::Internal(_) => None,
        }
    }

    /// Copy of `from_status`'s status -> variant mapping
    /// (`apps/desktop/src-tauri/src/llm/error.rs`). Redaction and truncation are elided: they
    /// only change the `detail` payload, never the variant, so they cannot move
    /// a retry verdict.
    fn from_status(status: u16, body: &str) -> Self {
        match status {
            401 | 403 => LlmError::Auth(body.to_string()),
            408 => LlmError::Timeout(body.to_string()),
            413 | 422 => LlmError::BadRequest(body.to_string()),
            429 => LlmError::RateLimited {
                retry_after: None,
                detail: body.to_string(),
            },
            400 => {
                let lower = body.to_lowercase();
                if lower.contains("model") && lower.contains("not") {
                    LlmError::ModelNotFound(body.to_string())
                } else if lower.contains("safety")
                    || lower.contains("content filter")
                    || lower.contains("prohibited_content")
                {
                    LlmError::ContentFiltered(body.to_string())
                } else {
                    LlmError::BadRequest(body.to_string())
                }
            }
            404 => LlmError::ModelNotFound(body.to_string()),
            s if (500..600).contains(&s) => LlmError::Transport(format!("HTTP {s}: {body}")),
            other => LlmError::BadResponse(format!("HTTP {other}: {body}")),
        }
    }
}

/// Verbatim copy of `turn_retryable` (`apps/desktop/src-tauri/src/agent/run_loop.rs`).
fn turn_retryable(err: &LlmError) -> bool {
    err.is_retryable() && !matches!(err, LlmError::Auth(_))
}

/// Verbatim copy of `swarm::llm::is_retryable_error` (`apps/desktop/src-tauri/src/swarm/llm.rs`).
/// This is the gate `call_with_retry` reaches whenever `typed_retryable` is
/// `None`, and the one `haru_turn_call_with_failover` uses for both its primary
/// retry budget and its failover.
fn is_retryable_error(msg: &str) -> bool {
    match llm_error_of(msg) {
        Some(err) => err.is_retryable() && !matches!(err, LlmError::Auth(_)),
        None => is_transient_transport_prose(msg),
    }
}

/// Verbatim copy of `swarm::llm::llm_error_of`. Recovers the variant from the
/// `Display` prefix its `#[error(..)]` attribute renders - never from the
/// detail - so a reworded message cannot flip a verdict.
fn llm_error_of(msg: &str) -> Option<LlmError> {
    let lower = msg.to_ascii_lowercase();
    let detail = |prefix: &str| {
        msg[prefix.len()..]
            .trim_start_matches([' ', ':'])
            .to_string()
    };

    if lower.starts_with("llm rate limited") {
        return Some(LlmError::RateLimited {
            retry_after: retry_after_secs(&lower),
            detail: detail("llm rate limited"),
        });
    }
    if lower.starts_with("llm transport error") {
        return Some(LlmError::Transport(detail("llm transport error")));
    }
    if lower.starts_with("llm request timed out") {
        return Some(LlmError::Timeout(detail("llm request timed out")));
    }
    if lower.starts_with("llm auth failed") {
        return Some(LlmError::Auth(detail("llm auth failed")));
    }
    if lower.starts_with("llm model not found") {
        return Some(LlmError::ModelNotFound(detail("llm model not found")));
    }
    if lower.starts_with("llm content filtered") {
        return Some(LlmError::ContentFiltered(detail("llm content filtered")));
    }
    if lower.starts_with("llm call cancelled") {
        return Some(LlmError::Cancelled(detail("llm call cancelled")));
    }
    if lower.starts_with("llm bad request") {
        return Some(LlmError::BadRequest(detail("llm bad request")));
    }
    if lower.starts_with("llm bad response") {
        return Some(LlmError::BadResponse(detail("llm bad response")));
    }
    if lower.starts_with("llm internal error") {
        return Some(LlmError::Internal(detail("llm internal error")));
    }

    if let Some(rest) = strip_prefix(&lower, msg, "llm endpoint returned http ") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(status) = digits.parse::<u16>() {
            let body = rest[digits.len()..].trim_start_matches([' ', ':']);
            return Some(LlmError::from_status(status, body));
        }
    }

    if strip_prefix(&lower, msg, "llm request failed").is_some()
        || strip_prefix(&lower, msg, "llm stream read failed").is_some()
        || strip_prefix(&lower, msg, "llm read failed").is_some()
        || strip_prefix(&lower, msg, "http client error").is_some()
    {
        return Some(LlmError::Transport(msg.to_string()));
    }

    if strip_prefix(&lower, msg, "llm returned non-json").is_some()
        || strip_prefix(&lower, msg, "unrecognized llm response shape").is_some()
    {
        return Some(LlmError::BadResponse(msg.to_string()));
    }

    None
}

/// Verbatim copy of `swarm::llm::strip_prefix`.
fn strip_prefix<'a>(lower: &str, msg: &'a str, prefix: &str) -> Option<&'a str> {
    if lower.starts_with(prefix) {
        Some(&msg[prefix.len()..])
    } else {
        None
    }
}

/// Verbatim copy of `swarm::llm::retry_after_secs`.
fn retry_after_secs(lower: &str) -> Option<u64> {
    let (_, tail) = lower.split_once("retry after ")?;
    let digits: String = tail
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// Verbatim copy of `swarm::llm::is_transient_transport_prose`. No HTTP status
/// digit appears here on purpose: that is exactly the token class that made the
/// old gate miss a 429 and retry a bad request that mentioned `512`.
fn is_transient_transport_prose(msg: &str) -> bool {
    const MARKERS: &[&str] = &[
        "connect",
        "timed out",
        "timeout",
        "broken pipe",
        "unexpected eof",
        "incomplete message",
        "econnrefused",
        "econnreset",
        "etimedout",
        "enotfound",
        "epipe",
    ];
    let lower = msg.to_ascii_lowercase();
    MARKERS.iter().any(|m| lower.contains(m))
}

/// The gate that shipped before the typed fix, from `git show HEAD`
/// (`apps/desktop/src-tauri/src/agent/run_loop.rs`).
fn old_inline_gate(e: &str) -> bool {
    e.contains("429") || e.contains('5')
}

/// The prose gate that shipped in `swarm/llm.rs` before this fix.
fn old_prose_gate(m: &str) -> bool {
    let m = m.to_lowercase();
    m.contains("llm request failed")
        || m.contains("llm read failed")
        || m.contains("llm stream read failed")
        || m.contains("http client error")
        || m.contains("http 401")
        || m.contains("http 403")
        || m.contains("http 429")
        || m.contains("http 5")
        || m.contains("timed out")
        || m.contains("timeout")
        || m.contains("connect")
}

/// The table the review asked for: one row per `LlmError` variant, with the
/// verdict the *intent* of `turn_retryable` requires.
fn required_table() -> Vec<(&'static str, LlmError, bool)> {
    vec![
        ("timeout", LlmError::Timeout("read deadline".into()), true),
        (
            "5xx transport",
            LlmError::Transport("HTTP 503: upstream".into()),
            true,
        ),
        (
            "429 rate limited",
            LlmError::RateLimited {
                retry_after: Some(2),
                detail: "slow down".into(),
            },
            true,
        ),
        (
            "connect failure",
            LlmError::Transport("error sending request".into()),
            true,
        ),
        (
            "bad request",
            LlmError::BadRequest("context length must be <= 512 tokens".into()),
            false,
        ),
        ("auth", LlmError::Auth("invalid api key".into()), false),
        (
            "content filtered",
            LlmError::ContentFiltered("policy".into()),
            false,
        ),
        (
            "cancelled",
            LlmError::Cancelled("session aborted".into()),
            false,
        ),
        (
            "model not found",
            LlmError::ModelNotFound("gpt-nope".into()),
            false,
        ),
        (
            "bad response",
            LlmError::BadResponse("truncated JSON".into()),
            false,
        ),
        ("internal", LlmError::Internal("boom".into()), false),
    ]
}

fn print_row(label: &str, err: &LlmError, want: bool, got: bool, verdict: &str) {
    println!(
        "  {label:<20} | {:<62} | want={:<5} got={:<5} | {verdict}",
        err.to_string(),
        want,
        got
    );
}

#[test]
fn typed_gate_matches_the_required_table() {
    println!("\n=== typed gate `turn_retryable` vs the required table ===");
    let mut wrong = 0usize;
    for (label, err, want) in required_table() {
        let got = turn_retryable(&err);
        let verdict = if got == want { "ok" } else { "MISMATCH" };
        if got != want {
            wrong += 1;
        }
        print_row(label, &err, want, got, verdict);
    }
    println!("  -> {wrong} mismatches");
    assert_eq!(wrong, 0, "the typed gate must satisfy the required table");
}

#[test]
fn auth_stays_retryable_for_failover() {
    // The one asymmetry the review asked about explicitly.
    let err = LlmError::Auth("invalid api key".into());
    println!("\n=== auth: retry against same provider vs failover ===");
    println!("  is_retryable (failover)   = {}", err.is_retryable());
    println!("  turn_retryable (same pvr) = {}", turn_retryable(&err));
    assert!(
        err.is_retryable(),
        "failover must still see this as retryable"
    );
    assert!(!turn_retryable(&err), "same-provider retry must not");
}

#[test]
fn old_inline_gate_would_have_failed_this_table() {
    // Teeth: this asserts the OLD gate *disagrees* with the required table, so
    // the table above is not trivially satisfiable.
    println!("\n=== old inline gate `e.contains(\"429\") || e.contains('5')` ===");
    let mut wrong: Vec<(&str, String, bool, bool)> = Vec::new();
    for (label, err, want) in required_table() {
        let rendered = err.to_string();
        let got = old_inline_gate(&rendered);
        if got != want {
            wrong.push((label, rendered, want, got));
        }
        print_row(
            label,
            &err,
            want,
            got,
            if got == want { "ok" } else { "MISMATCH" },
        );
    }
    println!("  -> {} rows the old gate got wrong", wrong.len());
    for (label, rendered, want, got) in &wrong {
        println!("     WRONG: {label:<20} rendered={rendered:?} want={want} got={got}");
    }

    // The two failure modes the review predicted, by name.
    let timeout = LlmError::Timeout("connection closed".into()).to_string();
    assert!(
        !timeout.contains('5') && !timeout.contains("429"),
        "premise: a timeout rendering must contain neither marker, else this test proves nothing: {timeout}"
    );
    assert!(
        !old_inline_gate(&timeout),
        "the old gate should have missed the timeout"
    );

    let bad = LlmError::BadRequest("context length must be <= 512 tokens".into()).to_string();
    assert!(bad.contains('5'), "premise: {bad}");
    assert!(
        old_inline_gate(&bad),
        "the old gate should have retried this permanent bad request"
    );

    assert!(
        !wrong.is_empty(),
        "if the old gate agreed everywhere this test would have no teeth"
    );
}

#[test]
fn the_gate_that_actually_runs_now_satisfies_the_table() {
    // The finding this file was written to record: `call_with_retry` used to
    // clear `typed_retryable` before reaching this gate, so the verdict came
    // from a prose search - and a 429 rendered as
    // `llm rate limited (retry after Some(2)s): slow down` matched none of its
    // markers, so rate limiting got zero retries. The gate now recovers the
    // variant and asks `is_retryable`.
    println!("\n=== LIVE gate `is_retryable_error` (swarm/llm.rs) ===");
    let mut wrong = 0usize;
    for (label, err, want) in required_table() {
        let got = is_retryable_error(&err.to_string());
        let verdict = if got == want { "ok" } else { "MISMATCH" };
        if got != want {
            wrong += 1;
        }
        print_row(label, &err, want, got, verdict);
    }
    println!("  -> {wrong} mismatches");

    let rl = LlmError::RateLimited {
        retry_after: Some(2),
        detail: "slow down".into(),
    };
    println!(
        "\n  429 rendering: {:?}\n    contains \"http 429\"? {}\n    old prose gate says retry? {}\n    live gate says retry? {}\n    turn_retryable says retry? {}",
        rl.to_string(),
        rl.to_string().to_lowercase().contains("http 429"),
        old_prose_gate(&rl.to_string()),
        is_retryable_error(&rl.to_string()),
        turn_retryable(&rl),
    );
    assert_eq!(
        wrong, 0,
        "the live gate must satisfy the required table; a mismatch means a variant \
         is missing from `llm_error_of` or the policy moved"
    );
}

#[test]
fn the_old_prose_gate_would_have_missed_this_table() {
    // Teeth for the fix above: the previous gate has to DISAGREE, or the test
    // it replaced proved nothing.
    println!("\n=== OLD prose gate `swarm::llm::is_retryable_error` ===");
    let wrong: Vec<(&str, String, bool, bool)> = required_table()
        .into_iter()
        .map(|(label, err, want)| {
            let rendered = err.to_string();
            let got = old_prose_gate(&rendered);
            print_row(
                label,
                &err,
                want,
                got,
                if got == want { "ok" } else { "MISMATCH" },
            );
            (label, rendered, want, got)
        })
        .filter(|(_, _, want, got)| want != got)
        .collect();
    println!("  -> {} rows the old prose gate got wrong", wrong.len());
    for (label, rendered, want, got) in &wrong {
        println!("     WRONG: {label:<20} rendered={rendered:?} want={want} got={got}");
    }

    let rl = LlmError::RateLimited {
        retry_after: Some(2),
        detail: "slow down".into(),
    }
    .to_string();
    assert!(!rl.to_lowercase().contains("http 429"), "premise: {rl}");
    assert!(!old_prose_gate(&rl), "the old gate missed the rendered 429");

    let connect = LlmError::Transport("error sending request".into()).to_string();
    assert!(
        !old_prose_gate(&connect),
        "the old gate missed the connect failure"
    );
    assert!(is_retryable_error(&connect), "the live gate retries it");

    assert!(
        !wrong.is_empty(),
        "if the old prose gate agreed everywhere this test would have no teeth"
    );
}

#[test]
fn the_live_gate_also_handles_this_modules_own_renderings() {
    // `swarm::llm::turn_call_inner` builds its own strings at the point of
    // failure, so there is no `LlmError` to recover and they are classified by
    // shape instead. These are the messages that actually flow through
    // `haru_turn_call_with_failover`.
    println!("\n=== live gate vs swarm/llm.rs's own error strings ===");
    let rows: &[(&str, &str, bool)] = &[
        ("429", "LLM endpoint returned HTTP 429: slow down", true),
        ("503", "LLM endpoint returned HTTP 503: upstream", true),
        ("408", "LLM endpoint returned HTTP 408: slow", true),
        ("401", "LLM endpoint returned HTTP 401: bad key", false),
        (
            "400",
            "LLM endpoint returned HTTP 400: max_tokens too large",
            false,
        ),
        ("connect", "LLM request failed: error sending request", true),
        ("read", "LLM read failed: connection reset", true),
        ("stream", "LLM stream read failed: unexpected eof", true),
        ("client", "HTTP client error: builder failed", true),
        (
            "non-json",
            "LLM returned non-JSON (expected value): <html>",
            false,
        ),
        ("shape", "Unrecognized LLM response shape: {}", false),
        ("foreign prose", "gateway said no", false),
    ];
    for (label, msg, want) in rows {
        let got = is_retryable_error(msg);
        println!("  {label:<14} | want={want:<5} got={got:<5} | {msg}");
        assert_eq!(got, *want, "{label}: {msg}");
    }
}

#[test]
fn detect_provider_never_returns_none_for_a_real_url() {
    // `call_with_retry` gates the legacy arm on `known = detect_provider(..).is_some()`
    // and does `if known { return Err(e) }` BEFORE reading `typed_retryable`.
    // `catalog::detect_provider` ends in an unconditional `Some("openai")`, so
    // `known` is true for every non-empty endpoint and the retry `Err` arm is
    // unreachable.
    fn detect_provider(url: &str) -> Option<&'static str> {
        let u = url.trim().to_ascii_lowercase();
        if u.is_empty() {
            return None;
        }
        // Replicates only the fall-through that matters: the terminal default.
        Some("openai")
    }

    println!("\n=== `detect_provider` fall-through ===");
    for url in [
        "https://api.openai.com/v1/chat/completions",
        "https://api.anthropic.com/v1/messages",
        "https://generativelanguage.googleapis.com/v1beta/models",
        "http://localhost:11434/v1/chat/completions",
        "http://127.0.0.1:1234/v1/chat/completions",
        "https://api.groq.com/openai/v1/chat/completions",
        "https://some-unknown-gateway.internal/v1/chat/completions",
    ] {
        let p = detect_provider(url);
        println!("  known={:<5} {url}", p.is_some());
        assert!(p.is_some(), "{url} was treated as unknown to the catalog");
    }
    assert_eq!(detect_provider("").is_some(), false);
    println!("  -> `known` is true for every non-empty endpoint URL");
}

#[test]
fn status_mapping_agrees_with_the_retry_table() {
    // Cross-check: every row whose retry verdict is true is a 408/429/5xx, and
    // every row that is false is 4xx-or-none. Guards against the two tables
    // drifting apart in a later edit.
    println!("\n=== status() vs required retry verdict ===");
    for (label, err, want) in required_table() {
        let status = err.status();
        let s = match status {
            Some(s) => s.to_string(),
            None => "none".to_string(),
        };
        println!("  {label:<20} | status={s:<5} | retry={want}");
        match (status, want) {
            (Some(408), true) | (Some(429), true) => {}
            (Some(code), true) => assert!(
                (500..600).contains(&code),
                "{label}: status {code} disagrees with retry=true"
            ),
            // A connect failure never got a response, so there is no status to
            // report -- retryable with `None` is the correct shape.
            (None, true) => {}
            (Some(400), false) | (Some(401), false) | (Some(404), false) | (None, false) => {}
            (got, want) => panic!("{label}: status {got:?} disagrees with retry={want}"),
        }
    }
}
