//! Runtime-owned, per-turn guidance for the harness turn engine.
//!
//! The harness already classifies the request (`run_loop::heuristic_intent`)
//! and infers the workflow stage from the tools the model actually calls
//! (`kernel::StageTracker`). This module turns those existing signals into one
//! short guidance section placed at the END of the system prompt.
//!
//! Keeping the guidance last is deliberate: identity, operating rules, tool
//! catalogue and response contract stay a stable prefix that a provider can
//! cache, while only the tail is replaced when the phase changes. Nothing here
//! calls a model or adds a turn, and there is no stage tool: the phase is
//! selected locally from signals the run loop already has.
//!
//! The phases are deliberately different contracts:
//!   - [`Phase::Investigate`] is read-only. A read, search, reproduction or
//!     read-only tool result is evidence; it never grants a workspace edit.
//!   - [`Phase::PrepareEdit`] is for a request that asks for both investigation
//!     and a change. It asks for evidence first and then transitions to edit
//!     guidance once the model starts editing; it is not a prohibition.
//!   - [`Phase::Edit`] is selected when the request asks for a change without an
//!     investigation-first instruction, and keeps evidence gathering as the
//!     step before the edit.
//!   - [`Phase::Verify`] is for the request that explicitly asks for a check,
//!     or for an edit request whose last tool call moved it into the verify
//!     stage.
//!
//! These signals choose guidance only. They are not a permission gate: the host
//! access level and router approvals still decide whether a write may run.

/// The guidance contract for the current turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Investigate,
    PrepareEdit,
    Edit,
    Verify,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Investigate => "investigate",
            Self::PrepareEdit => "prepare-edit",
            Self::Edit => "edit",
            Self::Verify => "verify",
        }
    }
}

/// Verbs that can start an imperative edit request. Kept conservative on
/// purpose: wrongly showing edit guidance is worse than asking the user to
/// repeat the request.
const EDIT_VERBS: [&str; 25] = [
    "fix",
    "implement",
    "add",
    "remove",
    "delete",
    "update",
    "change",
    "modify",
    "refactor",
    "rename",
    "write",
    "edit",
    "patch",
    "correct",
    "repair",
    "replace",
    "migrate",
    "bump",
    "apply",
    "introduce",
    "resolve",
    "improve",
    "optimize",
    "optimise",
    "port",
];

/// Cues that ask for understanding, not a change.
const READ_ONLY_CUES: [&str; 22] = [
    "investigate",
    "diagnose",
    "diagnostic",
    "root cause",
    "what's wrong",
    "what is wrong",
    "why ",
    "how do",
    "how does",
    "explain",
    "analyze",
    "analyse",
    "audit",
    "review",
    "look into",
    "find out",
    "trace",
    "map ",
    "outline",
    "show me",
    "show how",
    "diagram",
];

/// Explicit read-only instructions. These override edit cues in the same
/// request: "fix X. Read-only: do not edit." is a read-only request.
const READ_ONLY_INSTRUCTIONS: &[&str] = &[
    "read-only",
    "read only",
    "readonly",
    "do not edit",
    "don't edit",
    "do not modify",
    "don't modify",
    "do not change",
    "don't change",
    "do not write",
    "don't write",
    "do not touch",
    "don't touch",
    "do not make changes",
    "don't make changes",
    "do not implement",
    "don't implement",
    "do not apply",
    "don't apply",
    "no edits",
    "no changes",
    "no modification",
    "no modifications",
    "without editing",
    "without modifying",
    "without changing",
    "no code changes",
];

/// Prefixes that turn a question into a request. After one of these is
/// stripped, an edit verb makes the request an edit request.
const REQUEST_PREFIXES: [&str; 7] = [
    "can you ",
    "could you ",
    "would you ",
    "will you ",
    "please ",
    "go ahead and ",
    "help me ",
];

/// Prefixes that explicitly ask for a check rather than an edit.
const VERIFY_PREFIXES: [&str; 8] = [
    "verify ",
    "validate ",
    "run the tests",
    "run tests",
    "check that ",
    "make sure ",
    "confirm ",
    "sanity check ",
];

const QUESTION_STARTS: [&str; 15] = [
    "what", "why", "how", "where", "when", "who", "which", "is", "are", "does", "do", "did",
    "should", "can", "could",
];

fn normalize(goal: &str) -> String {
    goal.replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// True when the request explicitly says not to edit. This is the strongest
/// read-only signal: it beats an edit verb in the same request.
pub fn read_only_requested(goal: &str) -> bool {
    let goal = normalize(goal);
    READ_ONLY_INSTRUCTIONS
        .iter()
        .any(|instruction| goal.contains(instruction))
}

fn contains_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .any(|token| token == word)
}

fn starts_with_edit_verb(text: &str) -> bool {
    EDIT_VERBS.iter().any(|verb| {
        text.strip_prefix(verb)
            .is_some_and(|rest| rest.is_empty() || !rest.starts_with(|c: char| c.is_alphanumeric()))
    })
}

/// Strip stacked request prefixes: "can you please fix" -> "fix".
fn strip_request_prefix(mut text: &str) -> &str {
    loop {
        let mut stripped = false;
        for prefix in REQUEST_PREFIXES {
            if let Some(rest) = text.strip_prefix(prefix) {
                text = rest;
                stripped = true;
                break;
            }
        }
        if !stripped {
            return text;
        }
    }
}

/// "review the code and fix it" / "investigate, then implement" join the
/// investigation to a change. The conjunction marks an edit request.
fn joins_an_edit(text: &str) -> bool {
    let words: Vec<&str> = text
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .filter(|word| !word.is_empty())
        .collect();
    words
        .windows(2)
        .any(|pair| (pair[0] == "and" || pair[0] == "then") && EDIT_VERBS.contains(&pair[1]))
}

/// True when some sentence in the request is an imperative edit.
///
/// Looking at sentence starts (not just the first word of the whole prompt)
/// handles "why does the build fail? fix it" without treating "how do I fix
/// it?" as an edit request.
fn has_explicit_edit_command(text: &str) -> bool {
    for segment in text.split(['.', ';', '!', '?', '\n']) {
        let segment = strip_request_prefix(segment.trim());
        if starts_with_edit_verb(segment) {
            return true;
        }
    }
    joins_an_edit(text)
}

fn starts_with_question(text: &str) -> bool {
    text.split_whitespace()
        .next()
        .is_some_and(|first| QUESTION_STARTS.contains(&first))
}

fn requests_verification(text: &str) -> bool {
    let text = strip_request_prefix(text.trim());
    VERIFY_PREFIXES
        .iter()
        .any(|prefix| text.starts_with(prefix))
}

/// Whether the request reads like investigation rather than a direct change.
fn investigates(goal: &str) -> bool {
    READ_ONLY_CUES.iter().any(|cue| goal.contains(cue))
        || [
            "find bug",
            "find bugs",
            "find issue",
            "find issues",
            "look for",
            "bug hunt",
        ]
        .iter()
        .any(|cue| goal.contains(cue))
}

/// A request that asks for both investigation and a change. These get evidence
/// first, then edit guidance once the model starts editing.
fn investigates_and_edits(goal: &str) -> bool {
    investigates(goal) && has_explicit_edit_command(goal)
}

/// Whether the request reads like it asks for a workspace change.
///
/// This chooses guidance only; it is not a permission gate. The host access
/// level and router approvals remain authoritative, so a wrong heuristic can at
/// most produce the wrong guidance, never an unauthorized write. An explicit
/// read-only instruction in the same request wins over every edit cue.
pub fn edit_requested(goal: &str, intent: &str) -> bool {
    let goal = normalize(goal);
    if goal.is_empty() {
        return intent == "execute";
    }
    if read_only_requested(&goal) {
        return false;
    }
    if has_explicit_edit_command(&goal) {
        return true;
    }
    if requests_verification(&goal) {
        return false;
    }
    if goal.ends_with('?') || starts_with_question(&goal) {
        return false;
    }
    if investigates(&goal) {
        return false;
    }
    if intent == "execute" {
        return true;
    }
    EDIT_VERBS.iter().any(|verb| contains_word(&goal, verb))
}

/// Phrases that explicitly withdraw, cancel or supersede the prior request.
const SUPERSEDE_PHRASES: &[&str] = &[
    "never mind",
    "nevermind",
    "nvm",
    "forget it",
    "forget that",
    "not needed anymore",
    "not needed any more",
    "no longer needed",
    "no need",
    "we're done",
    "we are done",
    "we're all done",
];

/// Phrases that report the prior problem is resolved, which also withdraws it.
const WORKS_NOW_PHRASES: &[&str] = &[
    "it works now",
    "it works fine",
    "it's working now",
    "it is working now",
    "it's working fine",
    "it is working fine",
    "working fine now",
    "works fine now",
    "works now",
    "working now",
    "that works now",
    "that's working",
    "that is working",
    "that's fine now",
    "that is fine now",
    "it's fine now",
    "it is fine now",
    "fixed now",
    "that fixed it",
    "it's fixed",
    "it is fixed",
    "all good now",
    "we're good now",
    "we are good now",
];

/// True when a steer explicitly withdraws, cancels or supersedes the prior
/// request ("nvm", "never mind", "it works now", "we're done", "stop that").
///
/// This is deliberately narrow: ordinary questions and continuations
/// ("continue", "what is the status?", "does it work now?") and unrelated
/// imperative uses ("stop the server", "cancel the subscription") stay false
/// so they never wipe an active goal. It only classifies wording; callers own
/// the run-scoped suppression and never rewrite the durable goal.
pub fn steer_supersedes_objective(steer: &str) -> bool {
    let normalized = normalize(steer);
    if normalized.is_empty() {
        return false;
    }
    if SUPERSEDE_PHRASES
        .iter()
        .any(|phrase| contains_phrase(&normalized, phrase))
    {
        return true;
    }
    if WORKS_NOW_PHRASES
        .iter()
        .any(|phrase| contains_phrase(&normalized, phrase))
    {
        let question = normalized.ends_with('?') || starts_with_question(&normalized);
        return !question;
    }
    cancellation_verb_directive(&normalized)
}

/// Leading conversational filler stripped before reading a cancellation verb.
fn strip_steer_fillers(mut text: &str) -> &str {
    loop {
        let before = text;
        text = text.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, ',' | '.' | ':' | ';' | '-' | '—' | '!')
        });
        for filler in [
            "okay ",
            "ok ",
            "alright ",
            "oh ",
            "wait ",
            "please ",
            "just ",
            "actually ",
            "hey ",
        ] {
            if let Some(rest) = text.strip_prefix(filler) {
                text = rest;
            }
        }
        if text == before {
            return text;
        }
    }
}

/// A cancellation verb only counts when it stands alone or points at the task
/// itself ("stop", "stop that", "stop it now", "cancel the task"), not when it
/// takes an unrelated object ("stop the server").
fn cancellation_verb_directive(normalized: &str) -> bool {
    let text = strip_steer_fillers(normalized);
    for verb in ["stop", "cancel", "abort"] {
        let Some(rest) = text.strip_prefix(verb) else {
            continue;
        };
        if rest.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            continue;
        }
        let rest = rest.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
        if rest.is_empty() {
            return true;
        }
        let first = rest.split_whitespace().next().unwrap_or("");
        if matches!(
            first,
            "it" | "that"
                | "this"
                | "now"
                | "please"
                | "working"
                | "investigating"
                | "everything"
                | "all"
                | "doing"
        ) || rest.starts_with("the task")
            || rest.starts_with("the request")
            || rest.starts_with("the run")
            || rest.starts_with("the old")
        {
            return true;
        }
    }
    false
}

/// Trim punctuation/connectors from the start of a candidate replacement
/// instruction.
fn trim_direction_prefix(mut text: &str) -> &str {
    loop {
        let before = text;
        text = text.trim_matches(|c: char| {
            c.is_whitespace() || matches!(c, ',' | '.' | ':' | ';' | '-' | '—' | '!' | '?')
        });
        text = text.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, ',' | '.' | ':' | ';' | '-' | '—' | '!')
        });
        text = strip_request_prefix(text);
        for prefix in [
            "and ",
            "then ",
            "but ",
            "just ",
            "also ",
            "so ",
            "okay ",
            "ok ",
            "alright ",
            "actually ",
            "wait ",
        ] {
            if let Some(rest) = text.strip_prefix(prefix) {
                text = rest;
            }
        }
        if text == before {
            return text;
        }
    }
}

fn has_direction_signal(text: &str) -> bool {
    let normalized = normalize(text);
    if normalized.is_empty() {
        return false;
    }
    if read_only_requested(&normalized) || requests_verification(&normalized) {
        return true;
    }
    if edit_requested(&normalized, "") {
        return true;
    }
    investigates(&normalized) && !starts_with_question(&normalized) && !normalized.ends_with('?')
}

/// True when a steer itself carries an actionable edit/verify/read-only/
/// investigation direction (as opposed to a plain continuation or question).
pub fn steer_has_direction(steer: &str) -> bool {
    has_direction_signal(steer)
}

/// Extract a genuinely new request carried by a superseding steer, if any:
/// "nvm stop that and instead run tests" -> "run tests". Returns `None` for a
/// pure withdrawal ("okay nvm it is working fine right now :)"), so a
/// cancellation is not mistaken for an investigation instruction.
pub fn steer_replacement_direction(steer: &str) -> Option<String> {
    let normalized = normalize(steer);
    if normalized.is_empty() {
        return None;
    }
    let mut candidates: Vec<String> = Vec::new();
    if let Some((_, end)) = find_phrase_span(&normalized, "instead") {
        let after = trim_direction_prefix(&normalized[end..]);
        if !after.is_empty() {
            candidates.push(after.to_string());
        }
    }
    let mut cue_end: Option<usize> = None;
    for phrase in SUPERSEDE_PHRASES.iter().chain(WORKS_NOW_PHRASES.iter()) {
        if let Some((_, end)) = find_phrase_span(&normalized, phrase) {
            cue_end = Some(cue_end.map_or(end, |current| current.min(end)));
        }
    }
    if cancellation_verb_directive(&normalized) {
        let text = strip_steer_fillers(&normalized);
        for verb in ["stop", "cancel", "abort"] {
            if text.starts_with(verb) {
                cue_end = Some(cue_end.map_or(verb.len(), |current| current.min(verb.len())));
            }
        }
    }
    if let Some(end) = cue_end {
        let after = &normalized[end.min(normalized.len())..];
        for clause in after.split(|c: char| matches!(c, ',' | ';' | '\n' | '.')) {
            for piece in clause
                .split(" and ")
                .flat_map(|part| part.split(" then "))
                .flat_map(|part| part.split(" but "))
            {
                let candidate = trim_direction_prefix(piece);
                if !candidate.is_empty() {
                    candidates.push(candidate.to_string());
                }
            }
        }
    }
    candidates.into_iter().find_map(|candidate| {
        let candidate = trim_direction_prefix(&candidate);
        (has_direction_signal(candidate) && !steer_supersedes_objective(candidate))
            .then(|| candidate.to_string())
    })
}

/// The explicit final-tail instruction for a superseding steer. It tells the
/// model that the latest user steer controls the turn and that old
/// investigation/objective pressure is dead, while keeping any genuinely new
/// request's phase guidance after it.
pub const SUPERSEDED_STEER: &str =
    "## Runtime Guidance — Latest user steer supersedes earlier objectives\n\
The latest user steer supersedes the earlier request, objective, definition of done, continuation \
observations, and execution ledger. Stop the previous investigation now and do not call tools for \
the old task. Acknowledge the change briefly and answer the new direction in the latest user \
steer. If the steer contains a genuinely new request, follow only that request; do not resume or \
re-check the old task unless the steer explicitly asks for it.";

pub fn superseding_guidance(replacement_guidance: Option<&str>) -> String {
    match replacement_guidance
        .map(str::trim)
        .filter(|guidance| !guidance.is_empty())
    {
        Some(guidance) => format!("{SUPERSEDED_STEER}\n\n{guidance}"),
        None => SUPERSEDED_STEER.to_string(),
    }
}

/// Goal text for this turn's guidance.
///
/// A user steer replaces the opening prompt when it carries its own guidance
/// signal ("now fix it", "for now do not edit files", "run the tests"), or when
/// it explicitly withdraws/supersedes the prior request. A plain status
/// question or "continue" must not erase the opening request's edit/read-only
/// instruction, so it falls back to the opening goal until a superseding steer
/// has retired that opening goal for the rest of the run.
pub fn effective_goal<'a>(
    opening: &'a str,
    latest_steer: Option<&'a str>,
    intent: &str,
) -> &'a str {
    effective_goal_with_supersession(opening, latest_steer, intent, false)
}

/// [`effective_goal`] with the run's sticky supersession state. Once a steer
/// has superseded the opening request, every later steer controls the
/// guidance goal and the retired opening goal is never restored.
pub fn effective_goal_with_supersession<'a>(
    opening: &'a str,
    latest_steer: Option<&'a str>,
    intent: &str,
    superseded: bool,
) -> &'a str {
    let Some(steer) = latest_steer
        .map(str::trim)
        .filter(|steer| !steer.is_empty())
    else {
        return opening;
    };
    if superseded || steer_supersedes_objective(steer) {
        return steer;
    }
    let normalized = normalize(steer);
    let investigation_directive = investigates(&normalized)
        && !starts_with_question(&normalized)
        && !normalized.ends_with('?');
    if read_only_requested(&normalized)
        || requests_verification(&normalized)
        || edit_requested(&normalized, intent)
        || investigation_directive
    {
        steer
    } else {
        opening
    }
}

/// Select the guidance contract for this turn.
///
/// Mode and stage are existing signals; `goal` decides which guidance fits.
/// This is not a permission check. Plan mode always gets read-only guidance,
/// and a read-only request never gets edit guidance just because the model
/// happened to call a write tool and moved the stage tracker to `build`.
pub fn select_phase(mode: &str, intent: &str, stage: &str, goal: &str) -> Phase {
    if mode == "plan" {
        return Phase::Investigate;
    }
    let normalized = normalize(goal);
    // A verification request is non-mutating, so it survives a read-only
    // instruction unless the same request also has an edit command.
    if requests_verification(&normalized) && !has_explicit_edit_command(&normalized) {
        return Phase::Verify;
    }
    if read_only_requested(&normalized) {
        return Phase::Investigate;
    }
    // Investigation plus a change: gather evidence first, then switch to the
    // edit guidance when the model's stage actually reaches the edit.
    if investigates_and_edits(&normalized) {
        return match stage {
            "build" => Phase::Edit,
            "verify" => Phase::Verify,
            _ => Phase::PrepareEdit,
        };
    }
    if !edit_requested(&normalized, intent) {
        return Phase::Investigate;
    }
    if stage == "verify" {
        Phase::Verify
    } else {
        Phase::Edit
    }
}

pub const INVESTIGATE: &str = "## Runtime Guidance — Investigate (read-only)\n\
This request is investigation only. Read the failing path, its callers, and the smallest \
reproduction before naming a cause, and cite the evidence (file:line, command output). A read, \
search, or read-only tool result never grants edit permission: do not write or patch files; report \
the cause and the exact change you would make.";

pub const PREPARE_EDIT: &str = "## Runtime Guidance — Investigate first, then edit\n\
The request asks for a change, but evidence comes first. Read the failing path, its callers, and the \
smallest reproduction, and cite the evidence (file:line, command output). Once the cause is \
evidenced, make the smallest coherent change; the harness switches to edit guidance when you start \
editing. Do not open with an edit.";

pub const EDIT: &str = "## Runtime Guidance — Edit\n\
The request asks for a change. Read the failing path and its callers first, then make the smallest \
coherent edit and name the files changed. Evidence stays primary: if the code contradicts the \
request, say so instead of forcing the change. Add a focused regression test when this is a real bug \
fix or the request asks for coverage; do not add a broad test suite yet. The verify step runs the \
focused check once the edit is in place.";

pub const VERIFY: &str = "## Runtime Guidance — Verify\n\
Run the focused check that proves this change (tsc/eslint/cargo test for code, build for web), read \
any failure, and stop when the check is green. Repair a failure only when the current request asks \
for the fix; a verify-only request reports the failure instead. For a real bug fix without coverage, \
add one focused regression test before the final green check. Do not re-run a green check or start \
unrelated work.";

/// How the final answer should be shaped for this request.
///
/// This is a wording heuristic, not a second model call and not a licence to
/// invent structure: it only decides whether the runtime adds one short note
/// to the tail of the prompt. The stable prompt still tells the model to judge
/// quick answers and to ground every visual in evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerShape {
    /// The user explicitly asked for prose, Markdown, or no widget.
    Plain,
    /// A substantial explanation whose structure is the answer.
    Visual,
    /// No extra note; the stable prompt's judgment applies.
    Default,
}

/// Explicit requests for a text-only answer. These override every structural
/// cue in the same request: "plain text, explain the architecture" stays text.
const PLAIN_ANSWER_CUES: &[&str] = &[
    "plain text",
    "plain-text",
    "plain markdown",
    "markdown only",
    "markdown-only",
    "just markdown",
    "text only",
    "text-only",
    "prose only",
    "just text",
    "just prose",
    "no widget",
    "no widgets",
    "any widget",
    "any widgets",
    "without a widget",
    "without widgets",
    "no haru-ui",
    "no interactive",
    "no diagram",
    "no diagrams",
    "without a diagram",
    "without diagrams",
    "no chart",
    "no charts",
    "without a chart",
    "without charts",
    "no visualization",
    "no visualisation",
    "do not use a widget",
    "don't use a widget",
    "do not use widgets",
    "don't use widgets",
];

/// Subjects whose answer is mostly structure. Kept deliberately narrower than
/// "anything technical": a bug diagnosis or a one-file edit should not be
/// forced into a diagram.
const STRUCTURAL_CUES: &[&str] = &[
    "architecture",
    "architectural",
    "data flow",
    "data-flow",
    "dataflow",
    "lifecycle",
    "life cycle",
    "life-cycle",
    "dependency",
    "dependencies",
    "dependency graph",
    "pipeline",
    "topology",
    "request path",
    "call path",
    "control flow",
    "event flow",
    "event bus",
    "state machine",
    "sequence diagram",
    "module graph",
    "component diagram",
    "component hierarchy",
    "component boundary",
    "subsystem",
    "wiring",
    "end-to-end",
    "end to end",
];

/// True when `phrase` occurs as a whole phrase, not inside a longer word.
///
/// A plain `contains` treats "context only" as "text only", which would make a
/// bug report look like an explicit request for plain output. Boundaries are
/// any non-alphanumeric character, so hyphenated cues still match.
fn contains_phrase(text: &str, phrase: &str) -> bool {
    find_phrase_span(text, phrase).is_some()
}

/// Byte span of the first whole-phrase occurrence of `phrase` in `text`.
fn find_phrase_span(text: &str, phrase: &str) -> Option<(usize, usize)> {
    let mut start = 0;
    while let Some(index) = text[start..].find(phrase) {
        let absolute = start + index;
        let before = text[..absolute].chars().next_back();
        let after = text[absolute + phrase.len()..].chars().next();
        let boundary = |ch: Option<char>| ch.is_none_or(|c| !c.is_alphanumeric());
        if boundary(before) && boundary(after) {
            return Some((absolute, absolute + phrase.len()));
        }
        start = absolute + phrase.len();
    }
    None
}

fn asks_for_plain_answer(goal: &str) -> bool {
    PLAIN_ANSWER_CUES
        .iter()
        .any(|cue| contains_phrase(goal, cue))
}

/// "explain how the bus works" or "how does the loop connect" reads as a
/// mechanism explanation. "how do I fix X?" does not: it is a task question
/// even though it contains "how".
fn explains_a_mechanism(goal: &str) -> bool {
    let explanatory = goal.contains("explain how ") || goal.contains("how does ");
    let mechanism = [
        "work",
        "works",
        "flow",
        "flows",
        "connect",
        "connects",
        "communicate",
        "communicates",
        "talk",
        "talks",
    ]
    .iter()
    .any(|word| contains_word(goal, word));
    (explanatory && mechanism) || (goal.contains("how do ") && goal.contains("work together"))
}

/// "trace the request through the harness" is a path explanation even when the
/// request never uses the word "architecture".
fn traces_a_path(goal: &str) -> bool {
    goal.contains("trace the ")
        && [
            "flow",
            "request",
            "event",
            "data",
            "call",
            "lifecycle",
            "path",
            "through",
        ]
        .iter()
        .any(|word| contains_word(goal, word))
}

/// A bare definition question ("what is dependency injection?") is a quick
/// answer unless it names a scope that needs several parts. This keeps the
/// structural cue "dependency" from turning a one-line definition into a
/// diagram.
fn is_quick_definition(goal: &str) -> bool {
    let definition = ["what is ", "what are ", "what's ", "define "]
        .iter()
        .any(|prefix| goal.starts_with(prefix));
    if !definition {
        return false;
    }
    let scoped = [
        "architecture",
        "lifecycle",
        "data flow",
        "request path",
        "event flow",
        "dependency graph",
        "between",
        "how ",
    ]
    .iter()
    .any(|cue| contains_phrase(goal, cue));
    !scoped
}

/// Choose the answer shape from wording alone, with no model round trip.
///
/// Explicit plain output wins over every structural cue. Otherwise only a
/// genuinely structural subject selects `Visual`; everything else stays
/// `Default` so the stable prompt can keep short answers short.
pub fn answer_shape(goal: &str) -> AnswerShape {
    let goal = normalize(goal);
    if goal.is_empty() {
        return AnswerShape::Default;
    }
    if asks_for_plain_answer(&goal) {
        return AnswerShape::Plain;
    }
    if is_quick_definition(&goal) {
        return AnswerShape::Default;
    }
    let structural = STRUCTURAL_CUES
        .iter()
        .any(|cue| contains_phrase(&goal, cue))
        || goal.contains("walk me through ")
        || explains_a_mechanism(&goal)
        || traces_a_path(&goal);
    if structural {
        AnswerShape::Visual
    } else {
        AnswerShape::Default
    }
}

pub const VISUAL_ANSWER: &str = "## Runtime Guidance — Answer Shape\n\
This is a substantial architecture/flow/lifecycle/dependency explanation: the structure is the answer. \
Lead the final answer with exactly one `haru-ui` visual grounded in the files you read (flow for an ordered \
request/data/event path; table or cards for grouped components or findings), then a concise summary of at most \
three bullets or two or three sentences. Put optional detail after that and do not repeat the widget's facts. \
Title and node copy must name the real system or flow, never \"Interactive Widget\"; do not invent parts or edges.";

pub const PLAIN_ANSWER: &str = "## Runtime Guidance — Answer Shape\n\
The user explicitly asked for plain text, Markdown, or no visual/interactive answer. \
Answer in concise Markdown; emit no `haru-ui` block, image, Mermaid, ASCII art, or diagram.";

/// Render the phase section plus one optional answer-shape note.
///
/// The visual note is only attached to read-only investigation, where the final
/// answer is the explanation itself. A request that is about to edit keeps the
/// edit guidance even if it mentions a flow, and the stable prompt's judgment
/// still applies to any incidental explanation.
pub fn section_with_shape(phase: Phase, goal: &str) -> String {
    let base = section(phase);
    match answer_shape(goal) {
        AnswerShape::Plain => format!("{base}\n\n{PLAIN_ANSWER}"),
        AnswerShape::Visual if phase == Phase::Investigate => {
            format!("{base}\n\n{VISUAL_ANSWER}")
        }
        _ => base.to_string(),
    }
}

/// Render the one guidance section for a phase.
pub fn section(phase: Phase) -> &'static str {
    match phase {
        Phase::Investigate => INVESTIGATE,
        Phase::PrepareEdit => PREPARE_EDIT,
        Phase::Edit => EDIT,
        Phase::Verify => VERIFY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_investigation_never_selects_edit_guidance() {
        let phase = select_phase(
            "work",
            "research",
            "explore",
            "investigate why the parser drops the last line",
        );
        assert_eq!(phase, Phase::Investigate);
        assert!(section(phase).contains("never grants edit permission"));
        assert!(section(phase).contains("file:line"));
    }

    #[test]
    fn a_question_about_a_fix_stays_read_only() {
        for goal in [
            "how do I fix the parser?",
            "what is wrong with the parser?",
            "can you explain how to fix the parser?",
            "review the parser and tell me what is broken",
        ] {
            assert_eq!(
                select_phase("work", "execute", "understand", goal),
                Phase::Investigate,
                "{goal}"
            );
        }
    }

    #[test]
    fn trace_map_and_outline_are_read_only_explanations() {
        for goal in [
            "trace the data flow from the composer to the Rust loop",
            "map the request path through the harness",
            "outline the dependency graph between the agent and swarm modules",
            "show how the event bus connects the turn loop",
        ] {
            assert_eq!(
                select_phase("work", "execute", "understand", goal),
                Phase::Investigate,
                "{goal}"
            );
            assert_eq!(answer_shape(goal), AnswerShape::Visual, "{goal}");
            assert!(
                section_with_shape(Phase::Investigate, goal).contains(VISUAL_ANSWER),
                "{goal}"
            );
        }
    }

    #[test]
    fn explicit_read_only_instructions_override_edit_cues() {
        for goal in [
            "Find bugs and fix ideas. Read-only: do not edit.",
            "Please fix the following. For now do not edit files.",
            "Fix the parser, but don't modify any files.",
            "Investigate and fix the crash. Do not change code.",
            "Implement the retry fix. No edits until I approve.",
        ] {
            assert_eq!(
                select_phase("work", "execute", "build", goal),
                Phase::Investigate,
                "{goal}"
            );
            assert!(!edit_requested(goal, "execute"), "{goal}");
        }
    }

    #[test]
    fn an_explicit_edit_request_selects_edit() {
        for goal in [
            "fix the parser",
            "please fix the parser",
            "can you fix the parser?",
            "implement the missing newline handling",
            "the build fails. fix it",
            "add a regression test for the parser",
            "verify and fix the parser",
        ] {
            assert_eq!(
                select_phase("work", "execute", "understand", goal),
                Phase::Edit,
                "{goal}"
            );
        }
    }

    #[test]
    fn a_combined_investigation_and_edit_is_evidence_first() {
        for goal in [
            "investigate the parser and fix it",
            "review the parser and update the error message",
            "find bugs and fix ideas",
            "audit the retry loop, then implement the fix",
        ] {
            assert_eq!(
                select_phase("work", "research", "understand", goal),
                Phase::PrepareEdit,
                "{goal}"
            );
            assert_eq!(
                select_phase("work", "research", "build", goal),
                Phase::Edit,
                "{goal}"
            );
            assert_eq!(
                select_phase("work", "research", "verify", goal),
                Phase::Verify,
                "{goal}"
            );
        }
    }

    #[test]
    fn an_edit_request_moves_to_verify_only_after_the_stage_does() {
        let goal = "fix the parser";
        assert_eq!(
            select_phase("work", "execute", "explore", goal),
            Phase::Edit
        );
        assert_eq!(select_phase("work", "execute", "build", goal), Phase::Edit);
        assert_eq!(
            select_phase("work", "execute", "verify", goal),
            Phase::Verify
        );
    }

    #[test]
    fn stage_alone_never_selects_edit_guidance() {
        // A read-only run whose last call was a write or a reproduction command
        // still gets read-only guidance.
        assert_eq!(
            select_phase("work", "research", "build", "investigate the crash"),
            Phase::Investigate
        );
        assert_eq!(
            select_phase("work", "answer", "verify", "why does the test fail?"),
            Phase::Investigate
        );
    }

    #[test]
    fn plan_mode_is_always_read_only() {
        assert_eq!(
            select_phase("plan", "execute", "build", "fix the parser"),
            Phase::Investigate
        );
    }

    #[test]
    fn an_explicit_verification_request_selects_verify() {
        for goal in [
            "verify the parser change",
            "please verify the parser change",
            "run the tests",
            "make sure the build passes",
        ] {
            assert_eq!(
                select_phase("work", "execute", "understand", goal),
                Phase::Verify,
                "{goal}"
            );
        }
    }

    #[test]
    fn edit_and_verify_guidance_align_on_focused_regression_coverage() {
        assert!(EDIT.contains("focused regression test"));
        assert!(EDIT.contains("do not add a broad test suite"));
        assert!(VERIFY.contains("focused regression test"));
        assert!(VERIFY.contains("cargo test"));
        // A verify-only request must not inherit edit permission from the
        // verification guidance.
        assert!(VERIFY.contains("verify-only"));
        assert!(VERIFY.contains("reports the failure"));
    }

    #[test]
    fn a_later_steer_replaces_the_stale_opening_goal() {
        assert_eq!(effective_goal("opening", None, "execute"), "opening");
        assert_eq!(effective_goal("opening", Some("   "), "execute"), "opening");

        let goal = effective_goal("investigate why it fails", Some("now fix it"), "research");
        assert_eq!(goal, "now fix it");
        assert_eq!(
            select_phase("work", "research", "understand", goal),
            Phase::Edit
        );

        let goal = effective_goal(
            "fix the parser",
            Some("for now do not edit files"),
            "execute",
        );
        assert_eq!(
            select_phase("work", "execute", "build", goal),
            Phase::Investigate
        );
    }

    #[test]
    fn a_plain_steer_does_not_erase_the_opening_instruction() {
        // A status question must not turn an edit run read-only, and "continue"
        // must not turn a read-only run into an edit.
        assert_eq!(
            effective_goal("fix the parser", Some("what is the status?"), "execute"),
            "fix the parser"
        );
        assert_eq!(
            effective_goal("investigate only", Some("continue"), "research"),
            "investigate only"
        );
    }

    #[test]
    fn an_investigation_steer_can_narrow_or_precede_an_edit() {
        let goal = effective_goal(
            "investigate the parser",
            Some("first review the parser and fix it"),
            "research",
        );
        assert_eq!(
            select_phase("work", "research", "understand", goal),
            Phase::PrepareEdit
        );

        let goal = effective_goal(
            "fix the parser",
            Some("look into the retry loop first"),
            "execute",
        );
        assert_eq!(
            select_phase("work", "execute", "explore", goal),
            Phase::Investigate
        );
    }

    #[test]
    fn every_phase_is_short_and_has_no_stage_command() {
        for phase in [
            Phase::Investigate,
            Phase::PrepareEdit,
            Phase::Edit,
            Phase::Verify,
        ] {
            let text = section(phase);
            assert!(
                text.len() < 800,
                "{} guidance grew too long",
                phase.as_str()
            );
            assert!(!text.contains("call `stage`"), "{}", phase.as_str());
            assert!(!text.contains("announce a stage"), "{}", phase.as_str());
        }
    }

    #[test]
    fn substantial_structural_questions_select_a_visual_answer() {
        for goal in [
            "explain the architecture of the harness",
            "walk me through the request lifecycle",
            "trace the data flow from the composer to the Rust loop",
            "how does the event bus work?",
            "describe the dependency graph between the agent and swarm modules",
            "explain how the provider registry connects to the turn loop",
            "map the end-to-end request path",
        ] {
            assert_eq!(answer_shape(goal), AnswerShape::Visual, "{goal}");
        }
    }

    #[test]
    fn quick_and_debugging_questions_stay_default() {
        for goal in [
            "what is a worktree?",
            "what is dependency injection?",
            "what is a pipeline?",
            "summarize this file",
            "why does the test fail?",
            "investigate why the parser drops the last line",
            "how do I fix the parser?",
            "fix the off-by-one in the pagination helper",
            "run the tests",
        ] {
            assert_eq!(answer_shape(goal), AnswerShape::Default, "{goal}");
        }
    }

    #[test]
    fn a_scoped_definition_still_gets_the_visual() {
        for goal in [
            "what is the request lifecycle?",
            "what is the architecture of the harness?",
            "what are the dependencies between the agent and swarm modules?",
        ] {
            assert_eq!(answer_shape(goal), AnswerShape::Visual, "{goal}");
        }
    }

    #[test]
    fn explicit_plain_requests_override_the_visual_default() {
        for goal in [
            "explain the architecture in plain text",
            "walk me through the request lifecycle, markdown only",
            "describe the data flow with no widget",
            "explain the dependency graph without diagrams",
            "text-only answer: how does the event bus work?",
            "explain the architecture. Do not use widgets.",
            "explain the architecture with any widgets",
            "describe the data flow in plain markdown",
            "walk me through the lifecycle without charts",
        ] {
            assert_eq!(answer_shape(goal), AnswerShape::Plain, "{goal}");
        }
    }

    #[test]
    fn plain_text_inside_a_longer_word_is_not_a_plain_request() {
        // "context only" must not match "text only"; the boundary check is what
        // keeps a normal bug report from suppressing the visual.
        assert_eq!(
            answer_shape("explain the architecture using the request context only"),
            AnswerShape::Visual
        );
    }

    #[test]
    fn the_visual_note_is_only_attached_to_a_read_only_explanation() {
        let architecture = "explain the request lifecycle through the harness";
        let investigating = section_with_shape(Phase::Investigate, architecture);
        assert!(investigating.contains(INVESTIGATE));
        assert!(investigating.contains(VISUAL_ANSWER));

        let editing = section_with_shape(Phase::Edit, "fix the parser and explain its flow");
        assert!(editing.contains(EDIT));
        assert!(!editing.contains(VISUAL_ANSWER));
    }

    #[test]
    fn an_explicit_plain_request_removes_the_visual_note_in_every_phase() {
        let goal = "explain the architecture in plain text";
        for phase in [Phase::Investigate, Phase::Edit, Phase::Verify] {
            let text = section_with_shape(phase, goal);
            assert!(text.contains(PLAIN_ANSWER), "{}", phase.as_str());
            assert!(!text.contains(VISUAL_ANSWER), "{}", phase.as_str());
        }
    }

    #[test]
    fn the_answer_shape_notes_match_the_typed_haru_ui_contract() {
        assert!(VISUAL_ANSWER.contains("exactly one `haru-ui` visual"));
        assert!(VISUAL_ANSWER.contains("flow for an ordered"));
        assert!(VISUAL_ANSWER.contains("table or cards"));
        assert!(VISUAL_ANSWER.contains("concise summary"));
        assert!(VISUAL_ANSWER.contains("never \"Interactive Widget\""));
        assert!(VISUAL_ANSWER.contains("do not invent"));
        assert!(PLAIN_ANSWER.contains("emit no `haru-ui` block"));
        assert!(PLAIN_ANSWER.contains("Mermaid"));
        assert!(PLAIN_ANSWER.contains("Markdown"));
    }

    #[test]
    fn nvm_and_works_now_steers_supersede_and_become_the_effective_goal() {
        for steer in [
            "okay nvm it is working fine right now :)",
            "never mind, it works now",
            "nevermind",
            "it works now",
            "that's fine now",
            "no need",
            "not needed anymore",
            "we're done",
            "stop",
            "please stop that",
            "cancel the task",
            "forget it",
            "nvm stop that",
        ] {
            assert!(steer_supersedes_objective(steer), "{steer}");
            assert_eq!(
                effective_goal(
                    "investigate why the parser drops the last line",
                    Some(steer),
                    "research"
                ),
                steer,
                "{steer}"
            );
        }
        // Once superseded, a later plain follow-up stays on the steer instead
        // of falling back to the retired opening request.
        assert_eq!(
            effective_goal_with_supersession(
                "investigate the parser",
                Some("continue"),
                "research",
                true
            ),
            "continue"
        );
    }

    #[test]
    fn normal_questions_and_continuations_do_not_supersede_the_active_goal() {
        for steer in [
            "",
            "   ",
            "continue",
            "what is the status?",
            "does it work now?",
            "why does the parser still fail?",
            "sounds good, continue",
            "stop the server and rerun the tests",
            "cancel the subscription",
            "please continue investigating",
        ] {
            assert!(!steer_supersedes_safe(steer), "{steer}");
        }
        let opening = "investigate the parser";
        for steer in ["continue", "what is the status?", "does it work now?"] {
            assert_eq!(effective_goal(opening, Some(steer), "research"), opening);
        }
    }

    /// Helper keeps the assertion list readable while exercising the public
    /// classifier exactly as production does.
    fn steer_supersedes_safe(steer: &str) -> bool {
        steer_supersedes_objective(steer)
    }

    #[test]
    fn a_superseding_steer_with_a_replacement_keeps_the_new_direction() {
        let steer = "nvm stop that and instead run tests";
        assert!(steer_supersedes_objective(steer));
        assert_eq!(
            effective_goal("fix the parser", Some(steer), "execute"),
            steer
        );
        let direction = steer_replacement_direction(steer).expect("new request");
        assert_eq!(direction, "run tests");
        assert_eq!(
            select_phase("work", "execute", "understand", &direction),
            Phase::Verify
        );

        let steer = "never mind that, fix the parser";
        let direction = steer_replacement_direction(steer).expect("new request");
        assert_eq!(direction, "fix the parser");
        assert_eq!(
            select_phase("work", "execute", "understand", &direction),
            Phase::Edit
        );

        // A pure withdrawal carries no replacement phase guidance.
        assert!(steer_replacement_direction("okay nvm it is working fine right now :)").is_none());
    }

    #[test]
    fn superseded_tail_tells_the_model_to_stop_the_old_task_and_acknowledge() {
        let tail = superseding_guidance(None);
        assert!(tail.contains("supersedes the earlier request"));
        assert!(tail.contains("Stop the previous investigation"));
        assert!(tail.contains("do not call tools for the old task"));
        assert!(tail.contains("Acknowledge the change briefly"));
        assert!(tail.contains("answer the new direction"));
        assert!(!tail.contains("investigation only"));

        let with_verify = superseding_guidance(Some(section(Phase::Verify)));
        assert!(with_verify.starts_with(SUPERSEDED_STEER));
        assert!(with_verify.contains("Run the focused check"));
    }
}
