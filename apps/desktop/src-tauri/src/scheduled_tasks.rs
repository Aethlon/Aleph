//! Scheduled & chat-triggered agent tasks.
//!
//! Stores recurring (`interval`, `daily`), chat-triggered (`on_chat`), and
//! reusable (`manual`) tasks in `global.db` (`scheduled_tasks`), executes due
//! schedules via `agent::harness::harness_start_task`, triggers matching
//! `on_chat` rules when regular user chats start, and tracks completion back
//! to the schedule row.
//!
//! Automation triggers (Aleph vocabulary, normalized on write): `at`
//! (one-shot at `trigger_at_ms`), `every` (stored as legacy `interval`,
//! minutes in `interval_minutes`), and `daily` (time-of-day in `daily_time`).
//! Legacy `interval` / `daily` / `on_chat` / `manual` rows keep working: the
//! stored `trigger_kind` column already existed, and every new column is an
//! additive `ALTER` with a derived default. The background ticker is gated by
//! a single-row leader lease (`automation_leader_lease`) so two app instances
//! sharing one `global.db` never double-fire, and at most
//! [`MAX_CONCURRENT_AUTOMATION_RUNS`] scheduled runs start concurrently.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{
    Datelike, FixedOffset, Local, LocalResult, NaiveDate, NaiveTime, TimeZone, Timelike, Utc,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::agent::harness::{harness_start_task, HarnessOptions};

const MAX_INTERVAL_MINUTES: u32 = 10_080; // 7 days
const SCHEDULER_POLL_SECS: u64 = 20;
/// A fire more than this long after its due time is recorded as `late`.
const LATE_THRESHOLD_MS: i64 = 5 * 60_000;
/// Hard cap on concurrently starting scheduled/automation runs.
pub const MAX_CONCURRENT_AUTOMATION_RUNS: usize = 4;
/// Leader-lease TTL for the scheduler tick; renewed every poll tick.
const AUTOMATION_LEADER_LEASE_TTL_MS: i64 = 90_000;
/// A start claim older than this never reported back and is settled
/// `interrupted` instead of re-fired: the run may have started.
const START_CLAIM_STALE_MS: i64 = 5 * 60_000;
/// The single dir-less lease row for the scheduler leader.
const AUTOMATION_LEADER_SCOPE: &str = "scheduler";
/// Maximum trigger-history rows retained per task (oldest rows are pruned).
pub const MAX_RUN_HISTORY_PER_TASK: usize = 1000;
/// Maximum rows returned by one history query.
pub const MAX_HISTORY_QUERY_LIMIT: usize = 200;
/// Event/webhook payloads appended to a task prompt are capped at 8 KiB.
pub const MAX_EVENT_PAYLOAD_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledTask {
    pub id: String,
    pub dir: String,
    pub name: String,
    pub prompt: String,
    /// `interval` | `daily` | `at` | `on_chat` | `manual`
    pub trigger: String,
    /// Aleph trigger kind derived from `trigger`: `every` | `at` | `daily`
    /// | `on_chat` | `manual`.
    #[serde(default = "default_trigger_kind")]
    pub trigger_kind: String,
    pub interval_minutes: u32,
    #[serde(default)]
    pub daily_time: Option<String>,
    #[serde(default)]
    pub chat_pattern: Option<String>,
    pub enabled: bool,
    #[serde(default)]
    pub worktree: bool,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub next_run_at_ms: Option<i64>,
    #[serde(default)]
    pub last_run_at_ms: Option<i64>,
    #[serde(default)]
    pub last_status: Option<String>,
    #[serde(default)]
    pub last_session_id: Option<String>,
    pub run_count: u64,
    #[serde(default)]
    pub workflow_json: Option<String>,
    /// Which built-in specialist runs the task: `haru` (default), `pr-review`,
    /// `bug-hunter`, or `code-review`.
    #[serde(default = "default_agent")]
    pub agent: String,
    /// Crew bot reference (id or name) that runs the task. `None` runs the
    /// generic harness agent.
    #[serde(default)]
    pub bot_id: Option<String>,
    /// Crew room that receives the scheduled message (optional).
    #[serde(default)]
    pub room_id: Option<String>,
    /// One-shot fire instant for `at` triggers (epoch ms); `None` otherwise.
    #[serde(default)]
    pub trigger_at_ms: Option<i64>,
    /// Optional hard deadline (epoch ms). A tick that finds the task expired
    /// settles it `done` with outcome `expired` and never fires it.
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    /// Optional per-run budget in ms (`> 0` on write). A run past its
    /// deadline is settled `timeout` and aborted by the scheduler tick.
    #[serde(default)]
    pub timeout_ms: Option<i64>,
    /// Wall-clock deadline for the active run, set when it starts and cleared
    /// when it settles. Durable, so a restart still enforces it.
    #[serde(default)]
    pub timeout_at_ms: Option<i64>,
    /// Optional server-checked wake gate: `branch-head` | `file-hash` |
    /// `pr-checks`. A gated task only wakes the model when the observed value
    /// changes.
    #[serde(default)]
    pub watch_gate: Option<String>,
    /// Branch, dir-relative file, or PR selector for [`Self::watch_gate`].
    #[serde(default)]
    pub watch_target: Option<String>,
    /// Last successfully observed gate value.
    #[serde(default)]
    pub watch_last_value: Option<String>,
    #[serde(default)]
    pub watch_checked_at_ms: Option<i64>,
    #[serde(default)]
    pub watch_error: Option<String>,
    /// Wakes allowed per UTC day for a gated task.
    #[serde(default = "default_wake_budget")]
    pub wake_budget_per_day: u32,
    #[serde(default)]
    pub wakes_today: u32,
    #[serde(default)]
    pub wake_day: Option<String>,
    /// Outcome of the most recent fire attempt: `fired` | `late` | `skipped`
    /// | `failed` | `expired`. `None` until the first attempt.
    #[serde(default)]
    pub last_outcome: Option<String>,
    /// Lifecycle status: `active` | `paused` | `done`. Kept in sync with
    /// `enabled` (`paused`/`done` imply disabled); `done` is terminal until
    /// an explicit re-enable/edit re-arms the task.
    #[serde(default = "default_task_status")]
    pub status: String,
    /// 5-field cron expression (`minute hour day month weekday`) for `cron`
    /// triggers. `None` for every other trigger kind.
    #[serde(default)]
    pub cron_expr: Option<String>,
    /// Timezone for cron/daily schedules: `local` (default), `utc`, or a fixed
    /// offset like `+02:00` / `-05:30`.
    #[serde(default)]
    pub timezone: Option<String>,
    /// What to do when a recurring slot was missed while the app was offline:
    /// `skip` (default; advance to the next future slot, record `skipped`) or
    /// `catch_up` (fire once, record `late`, then advance).
    #[serde(default = "default_missed_run_policy")]
    pub missed_run_policy: String,
    /// When true a fire records outcome `dry_run` and history without starting
    /// a harness/bot run and without incrementing `run_count`.
    #[serde(default)]
    pub dry_run: bool,
    /// Substring (or `*`) matched against event names for `event` triggers.
    #[serde(default)]
    pub event_pattern: Option<String>,
    /// Shared secret token matched by `scheduled_tasks_webhook` for `webhook`
    /// triggers. Local-only metadata; never echoed in error messages.
    #[serde(default)]
    pub webhook_token: Option<String>,
}

pub fn default_task_status() -> String {
    "active".to_string()
}

pub fn default_missed_run_policy() -> String {
    "skip".to_string()
}

pub fn default_wake_budget() -> u32 {
    4
}

/// Lenient read-side normalization for `missed_run_policy`: anything unknown
/// falls back to `skip` so an old/corrupt row can never block a tick.
pub fn normalize_missed_run_policy(raw: Option<&str>) -> String {
    match raw.unwrap_or("skip").trim().to_ascii_lowercase().as_str() {
        "catch_up" | "catch-up" | "catchup" => "catch_up".to_string(),
        _ => "skip".to_string(),
    }
}

/// Strict write-side validation for `missed_run_policy`.
pub fn parse_missed_run_policy(raw: Option<&str>) -> Result<String, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok("skip".to_string()),
        Some(value) => match value.to_ascii_lowercase().as_str() {
            "skip" => Ok("skip".to_string()),
            "catch_up" | "catch-up" | "catchup" => Ok("catch_up".to_string()),
            _ => Err(format!(
                "Invalid missed_run_policy '{value}': use 'skip' or 'catch_up'."
            )),
        },
    }
}

/// Trigger-history row stored in `scheduled_task_runs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledTaskRun {
    pub id: String,
    pub task_id: String,
    pub started_at_ms: i64,
    #[serde(default)]
    pub finished_at_ms: Option<i64>,
    pub outcome: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub created_at_ms: i64,
}

pub fn default_trigger_kind() -> String {
    "every".to_string()
}

/// Derive the lifecycle status from the stored value and `enabled`, so a
/// legacy row (no `status` column value, or a stale one) still reads
/// correctly: enabled rows are `active`, disabled rows are `paused`, and only
/// an explicit `done` (expired or fired one-shot) is terminal.
pub fn normalize_task_status(stored: Option<&str>, enabled: bool) -> String {
    match stored.map(str::trim) {
        Some("done") => "done".to_string(),
        Some("paused") => "paused".to_string(),
        Some("active") => {
            if enabled {
                "active".to_string()
            } else {
                "paused".to_string()
            }
        }
        _ => {
            if enabled {
                "active".to_string()
            } else {
                "paused".to_string()
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateScheduledTaskInput {
    #[serde(default)]
    pub id: Option<String>,
    pub dir: String,
    #[serde(default)]
    pub name: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub trigger: Option<String>,
    #[serde(default)]
    pub interval_minutes: Option<u32>,
    #[serde(default)]
    pub daily_time: Option<String>,
    #[serde(default)]
    pub chat_pattern: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub worktree: Option<bool>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub workflow_json: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub room_id: Option<String>,
}

/// Automation-vocabulary upsert input for the `scheduled_tasks_create_automation`
/// command. Superset of [`CreateScheduledTaskInput`]: `trigger_kind` accepts
/// Aleph's `at` / `every` / `daily` (falling back to the legacy `trigger`
/// field when absent), and the `*_at_ms` / `expires_at_ms` / `timeout_ms`
/// fields carry the one-shot instant and lifecycle bounds. `None` on an edit
/// preserves the stored value instead of clearing it.
#[derive(Debug, Clone, Deserialize)]
pub struct UpsertScheduledTaskInput {
    #[serde(default)]
    pub id: Option<String>,
    pub dir: String,
    #[serde(default)]
    pub name: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub trigger: Option<String>,
    /// Aleph trigger kind (`at` | `every` | `daily` | `on_chat` | `manual`).
    /// Wins over `trigger` when both are sent.
    #[serde(default)]
    pub trigger_kind: Option<String>,
    /// One-shot instant (epoch ms) for `at` triggers.
    #[serde(default)]
    pub trigger_at_ms: Option<i64>,
    #[serde(default)]
    pub interval_minutes: Option<u32>,
    #[serde(default)]
    pub daily_time: Option<String>,
    #[serde(default)]
    pub chat_pattern: Option<String>,
    /// Hard deadline (epoch ms); at/after it the task settles `done`/`expired`.
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    /// Per-run budget in ms (`> 0` kept, otherwise treated as unset).
    #[serde(default)]
    pub timeout_ms: Option<i64>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub worktree: Option<bool>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub workflow_json: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub room_id: Option<String>,
    /// 5-field cron expression for `cron` triggers.
    #[serde(default)]
    pub cron_expr: Option<String>,
    /// `local` | `utc` | fixed offset (`+02:00`, `-05:30`).
    #[serde(default)]
    pub timezone: Option<String>,
    /// `skip` | `catch_up`.
    #[serde(default)]
    pub missed_run_policy: Option<String>,
    /// Record `dry_run` outcomes instead of starting real runs.
    #[serde(default)]
    pub dry_run: Option<bool>,
    /// Event-name substring or `*` for `event` triggers.
    #[serde(default)]
    pub event_pattern: Option<String>,
    /// Token matched by `scheduled_tasks_webhook` for `webhook` triggers.
    #[serde(default)]
    pub webhook_token: Option<String>,
}

/// Legacy create input mapped onto the automation input. `enabled` keeps its
/// historical default (`true` when absent) so existing callers observe no
/// behavior change; the new fields start unset.
fn legacy_to_upsert(input: CreateScheduledTaskInput) -> UpsertScheduledTaskInput {
    UpsertScheduledTaskInput {
        id: input.id,
        dir: input.dir,
        name: input.name,
        prompt: input.prompt,
        trigger: input.trigger,
        trigger_kind: None,
        trigger_at_ms: None,
        interval_minutes: input.interval_minutes,
        daily_time: input.daily_time,
        chat_pattern: input.chat_pattern,
        expires_at_ms: None,
        timeout_ms: None,
        enabled: Some(input.enabled.unwrap_or(true)),
        worktree: input.worktree,
        provider: input.provider,
        model: input.model,
        workflow_json: input.workflow_json,
        agent: input.agent,
        bot_id: input.bot_id,
        room_id: input.room_id,
        cron_expr: None,
        timezone: None,
        missed_run_policy: None,
        dry_run: None,
        event_pattern: None,
        webhook_token: None,
    }
}

pub fn default_agent() -> String {
    "haru".to_string()
}

/// Normalize the specialist that runs a scheduled task. Unknown values fall
/// back to the general HARU agent so an old row can never block a run.
pub fn normalize_agent(raw: Option<&str>) -> String {
    match raw.unwrap_or("haru").trim().to_ascii_lowercase().as_str() {
        "pr" | "pr_review" | "pr-review" | "reviewer" | "pr reviewer" => "pr-review".to_string(),
        "bug" | "bug_hunter" | "bug-hunter" | "bug hunter" => "bug-hunter".to_string(),
        "code_review" | "code-review" | "code reviewer" => "code-review".to_string(),
        _ => "haru".to_string(),
    }
}

/// Role instructions prepended to a scheduled task prompt. The harness system
/// prompt stays intact, so the specialist still has the full tool guidance and
/// the `skill` tool it needs to load its procedure.
pub fn agent_prompt_prefix(agent: &str) -> Option<String> {
    let block = match normalize_agent(Some(agent)).as_str() {
        "pr-review" => {
            "You are Aleph's PR reviewer for this unattended run. Load the `pr-review` skill with the skill tool before inspecting anything. Work read-only: never edit, stage, commit, or post comments. Read git_status and the full patches, read every changed and untracked file, run the relevant checks, and report findings as file:line with severity (BLOCKER, MAJOR, MINOR, NIT), why it matters, and a concrete fix. End with exactly one verdict: APPROVE, REQUEST CHANGES, or BLOCKED. A check you could not run is not green."
        }
        "bug-hunter" => {
            "You are Aleph's bug hunter for this unattended run. Load the `bug-hunter` skill with the skill tool before reproducing anything. Produce, in order: a reproduction with the exact command and output, the smallest root cause with file:line, a regression test that fails before and passes after, a minimal fix with no unrelated refactor, and verification of the original failing command plus the nearest suite. End with FIXED or BLOCKED. Never weaken or skip an existing test."
        }
        "code-review" => {
            "You are Aleph's code reviewer for this unattended run. Load the `code-review` skill with the skill tool before reviewing. Focus on correctness, security, regressions, API breaks, missing tests, and repo conventions. Report file:line with severity and a concrete fix, then end with APPROVE, REQUEST CHANGES, or BLOCKED."
        }
        _ => return None,
    };
    Some(format!("{block}\n\n---\n\n"))
}

/// Normalize a trigger onto the storage-canonical vocabulary:
/// `interval` | `daily` | `at` | `on_chat` | `manual` | `cron` | `event` |
/// `webhook`. Aleph's `every` maps to legacy `interval` (the value existing
/// rows and readers already use); `at` is the one genuinely new kind. Legacy
/// aliases are preserved verbatim (`once` stays `manual`, as before) so old
/// rows/callers are unaffected.
pub fn normalize_trigger(raw: Option<&str>) -> String {
    match raw
        .unwrap_or("interval")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "daily" | "day" => "daily".to_string(),
        "at" | "one_shot" | "one-shot" | "oneshot" | "once_at" | "single" => "at".to_string(),
        "on_chat" | "on-chat" | "onchat" | "chat" | "prompt" => "on_chat".to_string(),
        "manual" | "once" | "on_demand" | "on-demand" => "manual".to_string(),
        "cron" | "cron_expr" | "cron-expression" | "cron_expression" => "cron".to_string(),
        "event" | "on_event" | "on-event" | "onevent" | "hook" => "event".to_string(),
        "webhook" | "web_hook" | "web-hook" | "incoming_webhook" => "webhook".to_string(),
        _ => "interval".to_string(),
    }
}

/// Map any trigger spelling onto Aleph's automation vocabulary:
/// `every` | `at` | `daily` | `on_chat` | `manual` | `cron` | `event` |
/// `webhook`.
pub fn normalize_trigger_kind(raw: Option<&str>) -> String {
    match normalize_trigger(raw).as_str() {
        "daily" => "daily".to_string(),
        "at" => "at".to_string(),
        "on_chat" => "on_chat".to_string(),
        "manual" => "manual".to_string(),
        "cron" => "cron".to_string(),
        "event" => "event".to_string(),
        "webhook" => "webhook".to_string(),
        _ => "every".to_string(),
    }
}

/// Timezone accepted by cron/daily scheduling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParsedTimezone {
    Local,
    Utc,
    /// Fixed offset east of UTC in seconds.
    Fixed(i32),
}

/// Parse `local` / `utc` / fixed offset (`+02:00`, `-05:30`, `+0200`, `+02`).
/// Named IANA zones are intentionally unsupported without a tz database and
/// return a validation error.
pub fn parse_timezone(raw: Option<&str>) -> Result<ParsedTimezone, String> {
    let text = raw.unwrap_or("local").trim();
    if text.is_empty() || text.eq_ignore_ascii_case("local") {
        return Ok(ParsedTimezone::Local);
    }
    if text.eq_ignore_ascii_case("utc")
        || text.eq_ignore_ascii_case("z")
        || text.eq_ignore_ascii_case("gmt")
    {
        return Ok(ParsedTimezone::Utc);
    }
    parse_fixed_offset(text)
        .map(ParsedTimezone::Fixed)
        .ok_or_else(|| {
            format!(
                "Unsupported timezone '{text}'. Use 'local', 'utc', or a fixed offset like '+02:00' or '-05:30'."
            )
        })
}

fn parse_fixed_offset(text: &str) -> Option<i32> {
    let bytes = text.as_bytes();
    let sign = match bytes.first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let rest = &text[1..];
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (hours, minutes) = if let Some((h, m)) = rest.split_once(':') {
        if h.len() != 2 || m.len() != 2 || !all_digits(h) || !all_digits(m) {
            return None;
        }
        (h.parse::<i32>().ok()?, m.parse::<i32>().ok()?)
    } else if rest.len() == 4 && all_digits(rest) {
        (
            rest[..2].parse::<i32>().ok()?,
            rest[2..].parse::<i32>().ok()?,
        )
    } else if rest.len() == 2 && all_digits(rest) {
        (rest.parse::<i32>().ok()?, 0)
    } else {
        return None;
    };
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(sign * (hours * 3600 + minutes * 60))
}

/// Validate and canonicalize a stored timezone (`None`/empty means local).
pub fn normalize_timezone(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let parsed = parse_timezone(Some(text))?;
    Ok(Some(match parsed {
        ParsedTimezone::Local => "local".to_string(),
        ParsedTimezone::Utc => "utc".to_string(),
        ParsedTimezone::Fixed(secs) => {
            let sign = if secs < 0 { '-' } else { '+' };
            let abs = secs.abs();
            format!("{sign}{:02}:{:02}", abs / 3600, (abs % 3600) / 60)
        }
    }))
}

/// Parsed 5-field cron expression. Field lists are sorted and de-duplicated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSchedule {
    pub minutes: Vec<u32>,
    pub hours: Vec<u32>,
    pub days_of_month: Vec<u32>,
    pub months: Vec<u32>,
    pub days_of_week: Vec<u32>,
    dom_wildcard: bool,
    dow_wildcard: bool,
}

fn parse_cron_num(text: &str, min: u32, max: u32, name: &str) -> Result<u32, String> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("Invalid cron {name} value '{text}'."));
    }
    let value: u32 = text
        .parse()
        .map_err(|_| format!("Invalid cron {name} value '{text}'."))?;
    if value < min || value > max {
        return Err(format!(
            "Cron {name} value {value} is out of range ({min}-{max})."
        ));
    }
    Ok(value)
}

fn parse_cron_field(
    field: &str,
    min: u32,
    max: u32,
    name: &str,
) -> Result<(Vec<u32>, bool), String> {
    let trimmed = field.trim();
    if trimmed.is_empty() {
        return Err(format!("Cron {name} field cannot be empty."));
    }
    let wildcard = trimmed.starts_with('*');
    let mut values = BTreeSet::new();
    for part in trimmed.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(format!("Invalid cron {name} list '{field}'."));
        }
        let (range_part, step_part) = match part.split_once('/') {
            Some((range, step)) => (range.trim(), Some(step.trim())),
            None => (part, None),
        };
        let step: u32 = match step_part {
            Some(step) => {
                if step.is_empty() || !step.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!("Invalid cron {name} step '{step}'."));
                }
                let value: u32 = step
                    .parse()
                    .map_err(|_| format!("Invalid cron {name} step '{step}'."))?;
                if value == 0 {
                    return Err(format!("Cron {name} step must be greater than zero."));
                }
                value
            }
            None => 1,
        };
        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let a = parse_cron_num(a.trim(), min, max, name)?;
            let b = parse_cron_num(b.trim(), min, max, name)?;
            if a > b {
                return Err(format!(
                    "Cron {name} range start {a} is after range end {b}."
                ));
            }
            (a, b)
        } else {
            let a = parse_cron_num(range_part, min, max, name)?;
            if step_part.is_some() {
                (a, max)
            } else {
                (a, a)
            }
        };
        let mut value = start;
        while value <= end {
            values.insert(value);
            value = value.saturating_add(step);
        }
    }
    if values.is_empty() {
        return Err(format!("Cron {name} field '{field}' matched no values."));
    }
    Ok((values.into_iter().collect(), wildcard))
}

/// Parse a 5-field cron expression (`minute hour day month weekday`).
/// Supports `*`, lists (`1,15`), ranges (`1-5`), steps (`*/15`, `0-30/5`,
/// `10/5`), and weekday `0-7` with both `0` and `7` meaning Sunday.
pub fn parse_cron_expr(expr: &str) -> Result<CronSchedule, String> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(
            "Cron expression must have exactly 5 fields (minute hour day month weekday)."
                .to_string(),
        );
    }
    let (minutes, _) = parse_cron_field(fields[0], 0, 59, "minute")?;
    let (hours, _) = parse_cron_field(fields[1], 0, 23, "hour")?;
    let (days_of_month, dom_wildcard) = parse_cron_field(fields[2], 1, 31, "day-of-month")?;
    let (months, _) = parse_cron_field(fields[3], 1, 12, "month")?;
    let (weekdays, dow_wildcard) = parse_cron_field(fields[4], 0, 7, "weekday")?;
    let days_of_week: Vec<u32> = weekdays
        .into_iter()
        .map(|d| if d == 7 { 0 } else { d })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok(CronSchedule {
        minutes,
        hours,
        days_of_month,
        months,
        days_of_week,
        dom_wildcard,
        dow_wildcard,
    })
}

impl CronSchedule {
    /// Standard cron day semantics: when both day-of-month and weekday are
    /// restricted the day matches if either matches; otherwise both must.
    pub fn matches_date(&self, date: NaiveDate) -> bool {
        if !self.months.contains(&date.month()) {
            return false;
        }
        let dom_match = self.days_of_month.contains(&date.day());
        let dow = date.weekday().num_days_from_sunday();
        let dow_match = self.days_of_week.contains(&dow);
        if self.dom_wildcard || self.dow_wildcard {
            dom_match && dow_match
        } else {
            dom_match || dow_match
        }
    }

    pub fn matches_time(&self, hour: u32, minute: u32) -> bool {
        self.hours.contains(&hour) && self.minutes.contains(&minute)
    }
}

fn next_cron_after_in_tz<Tz: TimeZone>(
    schedule: &CronSchedule,
    tz: &Tz,
    after_ms: i64,
) -> Option<i64> {
    let after = tz.timestamp_millis_opt(after_ms).single()?;
    let start_date = after.date_naive();
    let start_minute = after.hour() * 60 + after.minute();
    // Eight years of days covers leap-day schedules (Feb 29).
    for day_offset in 0..=366 * 8 {
        let date = start_date + chrono::Duration::days(day_offset);
        if !schedule.matches_date(date) {
            continue;
        }
        for &hour in &schedule.hours {
            for &minute in &schedule.minutes {
                if day_offset == 0 && hour * 60 + minute <= start_minute {
                    continue;
                }
                let Some(naive) = date.and_hms_opt(hour, minute, 0) else {
                    continue;
                };
                // DST: ambiguous local times fire once at the earliest instant;
                // nonexistent local times (spring-forward gap) are skipped.
                let dt = match tz.from_local_datetime(&naive) {
                    LocalResult::Single(dt) => dt,
                    LocalResult::Ambiguous(earliest, _) => earliest,
                    LocalResult::None => continue,
                };
                let ms = dt.timestamp_millis();
                if ms > after_ms {
                    return Some(ms);
                }
            }
        }
    }
    None
}

/// Compute the next cron occurrence strictly after `after_ms` in `timezone`.
pub fn compute_next_cron_run_ms(
    expr: &str,
    timezone: Option<&str>,
    after_ms: i64,
) -> Result<i64, String> {
    let schedule = parse_cron_expr(expr)?;
    let tz = parse_timezone(timezone)?;
    let next = match tz {
        ParsedTimezone::Local => next_cron_after_in_tz(&schedule, &Local, after_ms),
        ParsedTimezone::Utc => next_cron_after_in_tz(&schedule, &Utc, after_ms),
        ParsedTimezone::Fixed(secs) => {
            let offset = FixedOffset::east_opt(secs)
                .ok_or_else(|| "Unsupported timezone offset.".to_string())?;
            next_cron_after_in_tz(&schedule, &offset, after_ms)
        }
    };
    next.ok_or_else(|| "Cron expression has no upcoming run.".to_string())
}

/// Whether `at_ms` falls on a slot matched by the cron expression in `timezone`.
pub fn cron_matches(expr: &str, timezone: Option<&str>, at_ms: i64) -> Result<bool, String> {
    let schedule = parse_cron_expr(expr)?;
    let tz = parse_timezone(timezone)?;
    let dt = match tz {
        ParsedTimezone::Local => Local
            .timestamp_millis_opt(at_ms)
            .single()
            .map(|dt| dt.fixed_offset()),
        ParsedTimezone::Utc => Utc
            .timestamp_millis_opt(at_ms)
            .single()
            .map(|dt| dt.fixed_offset()),
        ParsedTimezone::Fixed(secs) => FixedOffset::east_opt(secs)
            .and_then(|offset| offset.timestamp_millis_opt(at_ms).single()),
    }
    .ok_or_else(|| "Invalid timestamp for timezone.".to_string())?;
    Ok(schedule.matches_date(dt.date_naive()) && schedule.matches_time(dt.hour(), dt.minute()))
}

pub fn normalize_daily_time(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    // The documented contract is 24h `HH:MM` (the scheduler schema says so and
    // the UI sends an `<input type="time">` value). Accept a single-digit hour
    // (`H:MM`) for convenience, but require exactly two minute digits: chrono's
    // `%M` alone also accepts "9:5", which is not a time the contract allows.
    let (hour, minute) = text.split_once(':')?;
    if hour.is_empty()
        || hour.len() > 2
        || !hour.chars().all(|c| c.is_ascii_digit())
        || minute.len() != 2
        || !minute.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    NaiveTime::parse_from_str(text, "%H:%M")
        .ok()
        .map(|t| t.format("%H:%M").to_string())
}

fn next_daily_after_in_tz<Tz: TimeZone>(parsed: NaiveTime, tz: &Tz, now_ms: i64) -> Option<i64> {
    let now_dt = tz.timestamp_millis_opt(now_ms).single()?;
    for day_offset in 0..=2 {
        let naive = (now_dt.date_naive() + chrono::Duration::days(day_offset)).and_time(parsed);
        let candidate = match tz.from_local_datetime(&naive) {
            LocalResult::Single(dt) => Some(dt),
            LocalResult::Ambiguous(earliest, _) => Some(earliest),
            LocalResult::None => None,
        };
        if let Some(dt) = candidate {
            if dt.timestamp_millis() > now_ms {
                return Some(dt.timestamp_millis());
            }
        }
    }
    Some(now_ms + 86_400_000)
}

/// Next daily `HH:MM` strictly after `now_ms` (in `timezone`, default local).
fn next_daily_at_ms_in_tz(
    daily_time: Option<&str>,
    timezone: Option<&str>,
    now_ms: i64,
) -> Option<i64> {
    let time_str = normalize_daily_time(daily_time).unwrap_or_else(|| "09:00".to_string());
    let parsed = NaiveTime::parse_from_str(&time_str, "%H:%M")
        .unwrap_or_else(|_| NaiveTime::from_hms_opt(9, 0, 0).expect("valid 09:00"));
    match parse_timezone(timezone).unwrap_or(ParsedTimezone::Local) {
        ParsedTimezone::Local => next_daily_after_in_tz(parsed, &Local, now_ms),
        ParsedTimezone::Utc => next_daily_after_in_tz(parsed, &Utc, now_ms),
        ParsedTimezone::Fixed(secs) => FixedOffset::east_opt(secs)
            .and_then(|offset| next_daily_after_in_tz(parsed, &offset, now_ms)),
    }
}

/// Compute the next due instant for a task being written, toggled, or fired.
///
/// - Disabled tasks and already-expired tasks never schedule (`None`).
/// - `interval`/`every`: `now + interval_minutes` (existing anchored-on-write
///   semantics, clamped to 1..=7 days).
/// - `daily`: next `daily_time` strictly after `now` (in `timezone` if set).
/// - `cron`: next matching cron slot strictly after `now` in `timezone`.
/// - `at`: the stored `trigger_at_ms` verbatim — a past instant stays due so
///   the next tick fires it immediately (and records it `late`); `None`
///   trigger time means unschedulable. Firing an `at` task settles it `done`,
///   so this never re-arms by itself.
/// - A candidate at/after `expires_at_ms` collapses to `None`: the task will
///   be settled `expired` by the sweep instead of firing at its deadline.
pub fn compute_next_run_at_ms(
    trigger: &str,
    interval_minutes: u32,
    daily_time: Option<&str>,
    trigger_at_ms: Option<i64>,
    expires_at_ms: Option<i64>,
    enabled: bool,
    now_ms: i64,
) -> Option<i64> {
    compute_next_run_at_ms_ext(
        trigger,
        interval_minutes,
        daily_time,
        None,
        None,
        trigger_at_ms,
        expires_at_ms,
        enabled,
        now_ms,
    )
}

/// Full next-run computation including cron expression and timezone.
#[allow(clippy::too_many_arguments)]
pub fn compute_next_run_at_ms_ext(
    trigger: &str,
    interval_minutes: u32,
    daily_time: Option<&str>,
    cron_expr: Option<&str>,
    timezone: Option<&str>,
    trigger_at_ms: Option<i64>,
    expires_at_ms: Option<i64>,
    enabled: bool,
    now_ms: i64,
) -> Option<i64> {
    if !enabled {
        return None;
    }
    if let Some(expires) = expires_at_ms {
        if expires <= now_ms {
            return None;
        }
    }
    let candidate = match normalize_trigger(Some(trigger)).as_str() {
        "interval" => {
            let mins = interval_minutes.clamp(1, MAX_INTERVAL_MINUTES) as i64;
            Some(now_ms + mins * 60_000)
        }
        "daily" => next_daily_at_ms_in_tz(daily_time, timezone, now_ms),
        "cron" => cron_expr.and_then(|expr| compute_next_cron_run_ms(expr, timezone, now_ms).ok()),
        "at" => trigger_at_ms,
        _ => None,
    }?;
    match expires_at_ms {
        Some(expires) if candidate >= expires => None,
        _ => Some(candidate),
    }
}

/// What the ticker should do with a due task whose `next_run_at_ms` is in the
/// past under its `missed_run_policy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissedRunDecision {
    /// Fire the task now (on time, within the late grace window, or `catch_up`).
    Fire,
    /// Missed beyond the grace window under `skip`: advance without firing.
    Skip,
}

/// Pure missed-run policy decision. A task is only "missed" when it is more
/// than [`LATE_THRESHOLD_MS`] past its due instant; smaller ticker delays
/// still fire normally. Applies to recurring triggers (`interval`, `daily`,
/// `cron`); one-shot `at` tasks always fire (never silently dropped).
pub fn decide_missed_run_policy(
    trigger: &str,
    missed_run_policy: &str,
    due_at_ms: Option<i64>,
    now_ms: i64,
) -> MissedRunDecision {
    let Some(due) = due_at_ms else {
        return MissedRunDecision::Fire;
    };
    let normalized_trigger = normalize_trigger(Some(trigger));
    if !matches!(normalized_trigger.as_str(), "interval" | "daily" | "cron") {
        return MissedRunDecision::Fire;
    }
    if now_ms.saturating_sub(due) <= LATE_THRESHOLD_MS {
        return MissedRunDecision::Fire;
    }
    match normalize_missed_run_policy(Some(missed_run_policy)).as_str() {
        "skip" => MissedRunDecision::Skip,
        _ => MissedRunDecision::Fire,
    }
}

/// Whether `expires_at_ms` has passed at `now_ms` (deadline is inclusive).
pub fn is_expired_at(expires_at_ms: Option<i64>, now_ms: i64) -> bool {
    matches!(expires_at_ms, Some(expires) if expires <= now_ms)
}

/// Which execution path a task takes when it fires. A non-empty `bot_id`
/// routes to that Crew bot; everything else keeps the generic harness path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduledRunRoute {
    Bot(String),
    Harness,
}

/// Pure routing decision for a scheduled task's `bot_id` column.
pub fn resolve_run_route(bot_id: Option<&str>) -> ScheduledRunRoute {
    match bot_id.map(str::trim).filter(|b| !b.is_empty()) {
        Some(bot) => ScheduledRunRoute::Bot(bot.to_string()),
        None => ScheduledRunRoute::Harness,
    }
}

/// Fire outcome for a successfully started run: `late` when it started more
/// than [`LATE_THRESHOLD_MS`] after its due instant, else `fired`.
pub fn classify_fire_outcome(due_at_ms: Option<i64>, fired_at_ms: i64) -> &'static str {
    match due_at_ms {
        Some(due) if fired_at_ms.saturating_sub(due) > LATE_THRESHOLD_MS => "late",
        _ => "fired",
    }
}

/// Counting semaphore for concurrent automation runs. The production instance
/// is [`AUTOMATION_RUN_LIMITER`]; the type is parameterized so tests exercise
/// the cap on an isolated limiter instead of the shared static.
pub struct RunLimiter {
    running: AtomicUsize,
    max: usize,
}

impl RunLimiter {
    pub const fn new(max: usize) -> Self {
        Self {
            running: AtomicUsize::new(0),
            max,
        }
    }

    /// Take a permit when below the cap. The permit releases on drop.
    pub fn try_acquire(&self) -> Option<RunPermit<'_>> {
        loop {
            let current = self.running.load(Ordering::SeqCst);
            if current >= self.max {
                return None;
            }
            if self
                .running
                .compare_exchange(current, current + 1, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                return Some(RunPermit { limiter: self });
            }
        }
    }

    pub fn running(&self) -> usize {
        self.running.load(Ordering::SeqCst)
    }
}

/// RAII permit from [`RunLimiter::try_acquire`].
pub struct RunPermit<'a> {
    limiter: &'a RunLimiter,
}

impl Drop for RunPermit<'_> {
    fn drop(&mut self) {
        self.limiter.running.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Shared cap for scheduled/automation run starts (scheduler + chat triggers).
pub static AUTOMATION_RUN_LIMITER: RunLimiter = RunLimiter::new(MAX_CONCURRENT_AUTOMATION_RUNS);

pub fn matches_chat_prompt(pattern: Option<&str>, prompt: &str) -> bool {
    let trimmed = prompt.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return false;
    }
    let Some(raw_pattern) = pattern.map(str::trim).filter(|p| !p.is_empty()) else {
        return true;
    };
    let lower_prompt = trimmed.to_ascii_lowercase();
    raw_pattern
        .split('|')
        .map(str::trim)
        .filter(|tok| !tok.is_empty())
        .any(|tok| lower_prompt.contains(&tok.to_ascii_lowercase()))
}

fn derive_name(name: Option<&str>, prompt: &str) -> String {
    if let Some(explicit) = name.map(str::trim).filter(|n| !n.is_empty()) {
        return explicit.chars().take(72).collect();
    }
    let single = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = single.chars().take(52).collect();
    if single.chars().count() > 52 {
        short.push_str("...");
    }
    if short.is_empty() {
        "Scheduled task".to_string()
    } else {
        short
    }
}

fn ensure_table(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS scheduled_tasks (
           id TEXT PRIMARY KEY,
           dir TEXT NOT NULL,
           name TEXT NOT NULL,
           prompt TEXT NOT NULL,
           trigger_kind TEXT NOT NULL,
           interval_minutes INTEGER NOT NULL DEFAULT 60,
           daily_time TEXT,
           chat_pattern TEXT,
           enabled INTEGER NOT NULL DEFAULT 1,
           worktree INTEGER NOT NULL DEFAULT 0,
           provider TEXT,
           model TEXT,
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL,
           next_run_at_ms INTEGER,
           last_run_at_ms INTEGER,
           last_status TEXT,
           last_session_id TEXT,
           run_count INTEGER NOT NULL DEFAULT 0,
           workflow_json TEXT,
           agent TEXT,
           trigger_at_ms INTEGER,
           expires_at_ms INTEGER,
           timeout_ms INTEGER,
           timeout_at_ms INTEGER,
           watch_gate TEXT,
           watch_target TEXT,
           watch_last_value TEXT,
           watch_checked_at_ms INTEGER,
           watch_error TEXT,
           wake_budget_per_day INTEGER NOT NULL DEFAULT 4,
           wakes_today INTEGER NOT NULL DEFAULT 0,
           wake_day TEXT,
           last_outcome TEXT,
           status TEXT NOT NULL DEFAULT 'active',
           bot_id TEXT,
           cron_expr TEXT,
           timezone TEXT,
           missed_run_policy TEXT NOT NULL DEFAULT 'skip',
           dry_run INTEGER NOT NULL DEFAULT 0,
           event_pattern TEXT,
           webhook_token TEXT,
           room_id TEXT
         )",
        [],
    )
    .map_err(|e| e.to_string())?;
    let _ = conn.execute(
        "ALTER TABLE scheduled_tasks ADD COLUMN workflow_json TEXT",
        [],
    );
    let _ = conn.execute("ALTER TABLE scheduled_tasks ADD COLUMN agent TEXT", []);
    // Additive automation columns. Existing rows keep working: trigger times
    // and bounds default to NULL (unset), lifecycle status defaults to
    // 'active' and is reconciled with `enabled` below.
    for (name, decl) in [
        ("trigger_at_ms", "INTEGER"),
        ("expires_at_ms", "INTEGER"),
        ("timeout_ms", "INTEGER"),
        ("timeout_at_ms", "INTEGER"),
        ("watch_gate", "TEXT"),
        ("watch_target", "TEXT"),
        ("watch_last_value", "TEXT"),
        ("watch_checked_at_ms", "INTEGER"),
        ("watch_error", "TEXT"),
        ("wake_budget_per_day", "INTEGER NOT NULL DEFAULT 4"),
        ("wakes_today", "INTEGER NOT NULL DEFAULT 0"),
        ("wake_day", "TEXT"),
        ("last_outcome", "TEXT"),
        ("status", "TEXT NOT NULL DEFAULT 'active'"),
        ("bot_id", "TEXT"),
        ("cron_expr", "TEXT"),
        ("timezone", "TEXT"),
        ("missed_run_policy", "TEXT NOT NULL DEFAULT 'skip'"),
        ("dry_run", "INTEGER NOT NULL DEFAULT 0"),
        ("event_pattern", "TEXT"),
        ("webhook_token", "TEXT"),
        ("room_id", "TEXT"),
    ] {
        let _ = conn.execute(
            &format!("ALTER TABLE scheduled_tasks ADD COLUMN {name} {decl}"),
            [],
        );
    }
    // Derive missing trigger kinds from the legacy default (interval) and
    // fold the Aleph `every` spelling into the stored legacy value.
    let _ = conn.execute(
        "UPDATE scheduled_tasks SET trigger_kind = 'interval'
          WHERE trigger_kind IS NULL OR TRIM(trigger_kind) = '' OR trigger_kind = 'every'",
        [],
    );
    // Disabled legacy rows read as paused; 'done' rows are terminal and kept.
    let _ = conn.execute(
        "UPDATE scheduled_tasks SET status = 'paused'
          WHERE COALESCE(status, 'active') = 'active' AND enabled = 0",
        [],
    );
    ensure_automation_lease_table(conn)?;
    ensure_runs_table(conn)?;
    Ok(())
}

/// Additive trigger-history table: every fire/skip/fail/dry-run/expired event
/// appends one row, pruned to the newest [`MAX_RUN_HISTORY_PER_TASK`] per task.
fn ensure_runs_table(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS scheduled_task_runs (
           id TEXT PRIMARY KEY,
           task_id TEXT NOT NULL,
           started_at_ms INTEGER NOT NULL,
           finished_at_ms INTEGER,
           outcome TEXT NOT NULL,
           detail TEXT,
           session_id TEXT,
           dry_run INTEGER NOT NULL DEFAULT 0,
           created_at_ms INTEGER NOT NULL
         )",
        [],
    )
    .map_err(|e| e.to_string())?;
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_scheduled_task_runs_task_created
           ON scheduled_task_runs (task_id, created_at_ms DESC)",
        [],
    );
    Ok(())
}

/// Append one trigger-history row and prune old rows for that task so history
/// stays bounded at [`MAX_RUN_HISTORY_PER_TASK`] entries.
#[allow(clippy::too_many_arguments)]
pub fn record_task_run_in_conn(
    conn: &Connection,
    task_id: &str,
    started_at_ms: i64,
    finished_at_ms: Option<i64>,
    outcome: &str,
    detail: Option<&str>,
    session_id: Option<&str>,
    dry_run: bool,
    now_ms: i64,
) -> Result<ScheduledTaskRun, String> {
    ensure_runs_table(conn)?;
    let id = format!("run-{}", uuid::Uuid::new_v4());
    let outcome = outcome.trim().to_ascii_lowercase();
    conn.execute(
        "INSERT INTO scheduled_task_runs
           (id, task_id, started_at_ms, finished_at_ms, outcome, detail, session_id, dry_run, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            task_id,
            started_at_ms,
            finished_at_ms,
            outcome,
            detail,
            session_id,
            if dry_run { 1 } else { 0 },
            now_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM scheduled_task_runs
          WHERE task_id = ?1
            AND rowid NOT IN (
              SELECT rowid FROM scheduled_task_runs
               WHERE task_id = ?1
               ORDER BY created_at_ms DESC, rowid DESC
               LIMIT ?2
            )",
        params![task_id, MAX_RUN_HISTORY_PER_TASK as i64],
    )
    .map_err(|e| e.to_string())?;
    Ok(ScheduledTaskRun {
        id,
        task_id: task_id.to_string(),
        started_at_ms,
        finished_at_ms,
        outcome,
        detail: detail.map(str::to_string),
        session_id: session_id.map(str::to_string),
        dry_run,
        created_at_ms: now_ms,
    })
}

fn row_to_run(row: &rusqlite::Row<'_>) -> Result<ScheduledTaskRun, rusqlite::Error> {
    Ok(ScheduledTaskRun {
        id: row.get(0)?,
        task_id: row.get(1)?,
        started_at_ms: row.get(2)?,
        finished_at_ms: row.get(3)?,
        outcome: row
            .get::<_, Option<String>>(4)?
            .map(|o| o.trim().to_ascii_lowercase())
            .unwrap_or_default(),
        detail: row.get(5)?,
        session_id: row.get(6)?,
        dry_run: row.get::<_, i64>(7)? != 0,
        created_at_ms: row.get(8)?,
    })
}

/// Trigger history newest-first, bounded to `limit.clamp(1, 200)` rows.
pub fn list_task_runs_in_conn(
    conn: &Connection,
    task_id: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<ScheduledTaskRun>, String> {
    ensure_runs_table(conn)?;
    let limit = limit.unwrap_or(100).clamp(1, MAX_HISTORY_QUERY_LIMIT) as i64;
    let filter = task_id.map(str::trim).filter(|s| !s.is_empty());
    let mut out = Vec::new();
    if let Some(task_id) = filter {
        let mut stmt = conn
            .prepare(
                "SELECT id, task_id, started_at_ms, finished_at_ms, outcome, detail,
                        session_id, dry_run, created_at_ms
                   FROM scheduled_task_runs
                  WHERE task_id = ?1
                  ORDER BY created_at_ms DESC, rowid DESC
                  LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![task_id, limit], row_to_run)
            .map_err(|e| e.to_string())?;
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT id, task_id, started_at_ms, finished_at_ms, outcome, detail,
                        session_id, dry_run, created_at_ms
                   FROM scheduled_task_runs
                  ORDER BY created_at_ms DESC, rowid DESC
                  LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit], row_to_run)
            .map_err(|e| e.to_string())?;
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
    }
    Ok(out)
}

/// Single-row, dir-less leader lease for the scheduler tick, mirroring the
/// harness `harness_project_leases` CAS pattern (upsert only wins when the
/// previous lease has expired, so a second instance cannot take over a live
/// leader's tick).
fn ensure_automation_lease_table(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS automation_leader_lease (
           scope TEXT PRIMARY KEY,
           lease_id TEXT NOT NULL,
           owner_pid INTEGER NOT NULL,
           owner_started_s INTEGER NOT NULL,
           acquired_at_ms INTEGER NOT NULL,
           expires_at_ms INTEGER NOT NULL
         )",
        [],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Try to become the scheduler leader. Returns whether this caller now owns
/// the lease; a live lease owned by another instance blocks acquisition.
pub fn try_acquire_automation_lease(
    conn: &Connection,
    lease_id: &str,
    now_ms: i64,
    ttl_ms: i64,
) -> Result<bool, String> {
    ensure_automation_lease_table(conn)?;
    let (pid, started_s) = crate::agent::turn_claims::current_owner();
    let expires = now_ms.saturating_add(ttl_ms);
    let changed = conn
        .execute(
            "INSERT INTO automation_leader_lease
               (scope, lease_id, owner_pid, owner_started_s, acquired_at_ms, expires_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(scope) DO UPDATE SET
               lease_id = excluded.lease_id,
               owner_pid = excluded.owner_pid,
               owner_started_s = excluded.owner_started_s,
               acquired_at_ms = excluded.acquired_at_ms,
               expires_at_ms = excluded.expires_at_ms
             WHERE automation_leader_lease.expires_at_ms <= excluded.acquired_at_ms",
            params![
                AUTOMATION_LEADER_SCOPE,
                lease_id,
                pid as i64,
                started_s as i64,
                now_ms,
                expires
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed == 1)
}

/// Extend a held leader lease. Scoped to `lease_id`, so a superseded leader
/// cannot renew (or later release) the new owner's row.
pub fn renew_automation_lease(
    conn: &Connection,
    lease_id: &str,
    now_ms: i64,
    ttl_ms: i64,
) -> Result<bool, String> {
    ensure_automation_lease_table(conn)?;
    let expires = now_ms.saturating_add(ttl_ms);
    conn.execute(
        "UPDATE automation_leader_lease SET expires_at_ms = ?3
          WHERE scope = ?1 AND lease_id = ?2",
        params![AUTOMATION_LEADER_SCOPE, lease_id, expires],
    )
    .map(|rows| rows > 0)
    .map_err(|e| e.to_string())
}

/// Release the leader lease (only if still ours).
pub fn release_automation_lease(conn: &Connection, lease_id: &str) -> Result<bool, String> {
    ensure_automation_lease_table(conn)?;
    conn.execute(
        "DELETE FROM automation_leader_lease WHERE scope = ?1 AND lease_id = ?2",
        params![AUTOMATION_LEADER_SCOPE, lease_id],
    )
    .map(|rows| rows > 0)
    .map_err(|e| e.to_string())
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_table(&conn)?;
    Ok(conn)
}

/// Fallback provider/model for an unattended run. `resolve_turn(None, ..)`
/// falls back to the legacy `ai_provider` config key, which can be stale (for
/// example a placeholder DeepSeek key) while the user actually works through a
/// newer connected provider. Prefer the most recently saved credential with a
/// real key and model.
fn recent_provider_model() -> Option<(String, String)> {
    let conn = db_conn(crate::agent::permission_store::app_handle()?).ok()?;
    conn.query_row(
        "SELECT provider, model FROM provider_credentials
         WHERE api_key IS NOT NULL AND TRIM(api_key) <> ''
           AND model IS NOT NULL AND TRIM(model) <> ''
         ORDER BY updated_at DESC LIMIT 1",
        [],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )
    .ok()
}

pub fn resolve_project_dir(app: &AppHandle, dir_or_sandbox: &str) -> String {
    let trimmed = dir_or_sandbox.trim();
    if trimmed.is_empty() {
        return ".".to_string();
    }
    if let Ok(conn) = crate::db::get_global_db_connection(app) {
        if let Ok(project_dir) = conn.query_row(
            "SELECT project_dir FROM harness_thread_worktrees WHERE worktree_dir = ?1 LIMIT 1",
            params![trimmed],
            |row| row.get::<_, String>(0),
        ) {
            if !project_dir.trim().is_empty() {
                return project_dir;
            }
        }
    }
    trimmed.to_string()
}

fn row_to_task(row: &rusqlite::Row<'_>) -> Result<ScheduledTask, rusqlite::Error> {
    let enabled = row.get::<_, i64>(8)? != 0;
    let stored_status: Option<String> = row.get(25)?;
    let raw_trigger = row.get::<_, Option<String>>(4)?;
    Ok(ScheduledTask {
        id: row.get(0)?,
        dir: row.get(1)?,
        name: row.get(2)?,
        prompt: row.get(3)?,
        // Normalize on read so a legacy/Aleph spelling (`every`) still
        // surfaces as the storage-canonical kind existing readers expect.
        trigger: normalize_trigger(raw_trigger.as_deref()),
        trigger_kind: normalize_trigger_kind(raw_trigger.as_deref()),
        interval_minutes: row.get::<_, i64>(5)?.max(1) as u32,
        daily_time: row.get(6)?,
        chat_pattern: row.get(7)?,
        enabled,
        worktree: row.get::<_, i64>(9)? != 0,
        provider: row.get(10)?,
        model: row.get(11)?,
        created_at_ms: row.get(12)?,
        updated_at_ms: row.get(13)?,
        next_run_at_ms: row.get(14)?,
        last_run_at_ms: row.get(15)?,
        last_status: row.get(16)?,
        last_session_id: row.get(17)?,
        run_count: row.get::<_, i64>(18)?.max(0) as u64,
        workflow_json: row.get(19)?,
        agent: row
            .get::<_, Option<String>>(20)?
            .map(|a| normalize_agent(Some(&a)))
            .unwrap_or_else(default_agent),
        bot_id: row
            .get::<_, Option<String>>(26)?
            .map(|b| b.trim().to_string())
            .filter(|b| !b.is_empty()),
        trigger_at_ms: row.get(21)?,
        expires_at_ms: row.get(22)?,
        timeout_ms: row.get(23)?,
        last_outcome: row
            .get::<_, Option<String>>(24)?
            .map(|o| o.trim().to_ascii_lowercase())
            .filter(|o| !o.is_empty()),
        status: normalize_task_status(stored_status.as_deref(), enabled),
        cron_expr: row
            .get::<_, Option<String>>(27)?
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        timezone: row
            .get::<_, Option<String>>(28)?
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        missed_run_policy: normalize_missed_run_policy(
            row.get::<_, Option<String>>(29)?.as_deref(),
        ),
        dry_run: row.get::<_, i64>(30)? != 0,
        event_pattern: row
            .get::<_, Option<String>>(31)?
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        webhook_token: row
            .get::<_, Option<String>>(32)?
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        room_id: row
            .get::<_, Option<String>>(33)?
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        timeout_at_ms: row.get::<_, Option<i64>>(34).unwrap_or(None),
        watch_gate: row
            .get::<_, Option<String>>(35)
            .unwrap_or(None)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty()),
        watch_target: row
            .get::<_, Option<String>>(36)
            .unwrap_or(None)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        watch_last_value: row.get::<_, Option<String>>(37).unwrap_or(None),
        watch_checked_at_ms: row.get::<_, Option<i64>>(38).unwrap_or(None),
        watch_error: row
            .get::<_, Option<String>>(39)
            .unwrap_or(None)
            .filter(|s| !s.trim().is_empty()),
        wake_budget_per_day: row
            .get::<_, Option<i64>>(40)
            .unwrap_or(None)
            .map(|v| v.clamp(1, 24) as u32)
            .unwrap_or_else(default_wake_budget),
        wakes_today: row
            .get::<_, Option<i64>>(41)
            .unwrap_or(None)
            .unwrap_or(0)
            .max(0) as u32,
        wake_day: row
            .get::<_, Option<String>>(42)
            .unwrap_or(None)
            .filter(|s| !s.trim().is_empty()),
    })
}

const SELECT_COLS: &str = "id, dir, name, prompt, trigger_kind, interval_minutes, daily_time,
    chat_pattern, enabled, worktree, provider, model, created_at_ms, updated_at_ms,
    next_run_at_ms, last_run_at_ms, last_status, last_session_id, run_count, workflow_json,
    agent, trigger_at_ms, expires_at_ms, timeout_ms, last_outcome, status, bot_id,
    cron_expr, timezone, missed_run_policy, dry_run, event_pattern, webhook_token, room_id,
    timeout_at_ms, watch_gate, watch_target, watch_last_value, watch_checked_at_ms,
    watch_error, wake_budget_per_day, wakes_today, wake_day";

fn load_by_id(conn: &Connection, id: &str) -> Result<Option<ScheduledTask>, String> {
    let sql = format!("SELECT {SELECT_COLS} FROM scheduled_tasks WHERE id = ?1");
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map(params![id], row_to_task)
        .map_err(|e| e.to_string())?;
    match rows.next() {
        Some(Ok(task)) => Ok(Some(task)),
        Some(Err(e)) => Err(e.to_string()),
        None => Ok(None),
    }
}

pub fn list_tasks_in_conn(
    conn: &Connection,
    dir: Option<&str>,
) -> Result<Vec<ScheduledTask>, String> {
    ensure_table(conn)?;
    let normalized = dir.map(str::trim).filter(|d| !d.is_empty());
    let mut out = Vec::new();
    if let Some(d) = normalized {
        let sql = format!(
            "SELECT {SELECT_COLS} FROM scheduled_tasks WHERE dir = ?1 ORDER BY created_at_ms DESC"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![d], row_to_task)
            .map_err(|e| e.to_string())?;
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
    } else {
        let sql = format!("SELECT {SELECT_COLS} FROM scheduled_tasks ORDER BY created_at_ms DESC");
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], row_to_task).map_err(|e| e.to_string())?;
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
    }
    Ok(out)
}

/// Legacy upsert entry point. Delegates to the automation core so every
/// write path computes `next_run_at_ms` / lifecycle status the same way.
pub fn upsert_task_in_conn(
    conn: &Connection,
    input: CreateScheduledTaskInput,
    now_ms: i64,
) -> Result<ScheduledTask, String> {
    upsert_automation_task_in_conn(conn, legacy_to_upsert(input), now_ms)
}

/// Automation upsert core. Normalizes the trigger (`trigger_kind` wins over
/// the legacy `trigger` field), preserves unset fields on edit, derives
/// lifecycle status, and always recomputes + persists `next_run_at_ms`.
pub fn upsert_automation_task_in_conn(
    conn: &Connection,
    input: UpsertScheduledTaskInput,
    now_ms: i64,
) -> Result<ScheduledTask, String> {
    ensure_table(conn)?;
    let prompt = input.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err("Scheduled task prompt cannot be empty.".to_string());
    }
    let dir = input.dir.trim().to_string();
    if dir.is_empty() {
        return Err("Scheduled task project directory cannot be empty.".to_string());
    }
    let existing = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => load_by_id(conn, id)?,
        None => None,
    };
    let id = existing
        .as_ref()
        .map(|e| e.id.clone())
        .or_else(|| input.id.filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| format!("sched-{}", uuid::Uuid::new_v4()));
    let trigger = normalize_trigger(input.trigger_kind.as_deref().or(input.trigger.as_deref()));
    let interval_minutes = input
        .interval_minutes
        .unwrap_or(60)
        .clamp(1, MAX_INTERVAL_MINUTES);
    let daily_time = if trigger == "daily" {
        Some(
            normalize_daily_time(input.daily_time.as_deref())
                .or_else(|| existing.as_ref().and_then(|e| e.daily_time.clone()))
                .unwrap_or_else(|| "09:00".to_string()),
        )
    } else {
        None
    };
    let chat_pattern = if trigger == "on_chat" {
        input
            .chat_pattern
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| existing.as_ref().and_then(|e| e.chat_pattern.clone()))
    } else {
        None
    };
    let trigger_at_ms = if trigger == "at" {
        input
            .trigger_at_ms
            .or_else(|| existing.as_ref().and_then(|e| e.trigger_at_ms))
    } else {
        None
    };
    // `None` preserves the stored timezone; `Some("")` clears it to local.
    let timezone = match input.timezone.as_deref() {
        Some(raw) => normalize_timezone(Some(raw))?,
        None => existing.as_ref().and_then(|e| e.timezone.clone()),
    };
    let cron_expr = if trigger == "cron" {
        let expr = input
            .cron_expr
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| existing.as_ref().and_then(|e| e.cron_expr.clone()))
            .ok_or_else(|| {
                "Cron trigger requires a 5-field cron_expr (minute hour day month weekday)."
                    .to_string()
            })?;
        // Validate both syntax and that an upcoming slot exists (rejects
        // impossible dates like Feb 31).
        parse_cron_expr(&expr)?;
        compute_next_cron_run_ms(&expr, timezone.as_deref(), now_ms)?;
        Some(expr)
    } else {
        None
    };
    let event_pattern = if trigger == "event" {
        Some(
            input
                .event_pattern
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| existing.as_ref().and_then(|e| e.event_pattern.clone()))
                .unwrap_or_else(|| "*".to_string()),
        )
    } else {
        None
    };
    let webhook_token = if trigger == "webhook" {
        let token = input
            .webhook_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| existing.as_ref().and_then(|e| e.webhook_token.clone()))
            .ok_or_else(|| "Webhook trigger requires a non-empty webhook_token.".to_string())?;
        if token.len() > 256 {
            return Err("Webhook token is too long (max 256 characters).".to_string());
        }
        let conflict: Option<String> = conn
            .query_row(
                "SELECT id FROM scheduled_tasks
                  WHERE id <> ?1 AND trigger_kind = 'webhook' AND webhook_token = ?2
                  LIMIT 1",
                params![id, token],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if conflict.is_some() {
            return Err("Webhook token is already used by another task.".to_string());
        }
        Some(token)
    } else {
        None
    };
    let missed_run_policy = match input.missed_run_policy.as_deref() {
        Some(raw) if !raw.trim().is_empty() => parse_missed_run_policy(Some(raw))?,
        _ => existing
            .as_ref()
            .map(|e| e.missed_run_policy.clone())
            .unwrap_or_else(default_missed_run_policy),
    };
    let dry_run = input
        .dry_run
        .or_else(|| existing.as_ref().map(|e| e.dry_run))
        .unwrap_or(false);
    let expires_at_ms = input
        .expires_at_ms
        .or_else(|| existing.as_ref().and_then(|e| e.expires_at_ms));
    let timeout_ms = input
        .timeout_ms
        .filter(|v| *v > 0)
        .or_else(|| existing.as_ref().and_then(|e| e.timeout_ms));
    let enabled = input
        .enabled
        .or_else(|| existing.as_ref().map(|e| e.enabled))
        .unwrap_or(true);
    // `done` is terminal: only an explicit enable re-arms it. Disabling a
    // done task keeps it done instead of downgrading it to paused.
    let status = if existing.as_ref().map(|e| e.status.as_str()) == Some("done") && !enabled {
        "done".to_string()
    } else if enabled {
        "active".to_string()
    } else {
        "paused".to_string()
    };
    let worktree = input.worktree.unwrap_or(false);
    let name = derive_name(input.name.as_deref(), &prompt);
    let next_run_at_ms = if status == "done" {
        None
    } else {
        compute_next_run_at_ms_ext(
            &trigger,
            interval_minutes,
            daily_time.as_deref(),
            cron_expr.as_deref(),
            timezone.as_deref(),
            trigger_at_ms,
            expires_at_ms,
            enabled,
            now_ms,
        )
    };
    let created_at_ms = existing.as_ref().map(|e| e.created_at_ms).unwrap_or(now_ms);
    let last_run_at_ms = existing.as_ref().and_then(|e| e.last_run_at_ms);
    let last_status = existing.as_ref().and_then(|e| e.last_status.clone());
    let last_outcome = existing.as_ref().and_then(|e| e.last_outcome.clone());
    let last_session_id = existing.as_ref().and_then(|e| e.last_session_id.clone());
    let run_count = existing.as_ref().map(|e| e.run_count).unwrap_or(0);
    let workflow_json = input
        .workflow_json
        .or_else(|| existing.as_ref().and_then(|e| e.workflow_json.clone()));
    let agent = normalize_agent(
        input
            .agent
            .as_deref()
            .or_else(|| existing.as_ref().map(|e| e.agent.as_str())),
    );
    let bot_id = input
        .bot_id
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(str::to_string)
        .or_else(|| existing.as_ref().and_then(|e| e.bot_id.clone()));
    let room_id = input
        .room_id
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .or_else(|| existing.as_ref().and_then(|e| e.room_id.clone()));

    conn.execute(
        "INSERT OR REPLACE INTO scheduled_tasks (
            id, dir, name, prompt, trigger_kind, interval_minutes, daily_time,
            chat_pattern, enabled, worktree, provider, model, created_at_ms, updated_at_ms,
            next_run_at_ms, last_run_at_ms, last_status, last_session_id, run_count, workflow_json,
            agent, trigger_at_ms, expires_at_ms, timeout_ms, last_outcome, status, bot_id,
            cron_expr, timezone, missed_run_policy, dry_run, event_pattern, webhook_token, room_id
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34)",
        params![
            id,
            dir,
            name,
            prompt,
            trigger,
            interval_minutes as i64,
            daily_time,
            chat_pattern,
            if enabled { 1 } else { 0 },
            if worktree { 1 } else { 0 },
            input.provider,
            input.model,
            created_at_ms,
            now_ms,
            next_run_at_ms,
            last_run_at_ms,
            last_status,
            last_session_id,
            run_count as i64,
            workflow_json,
            agent,
            trigger_at_ms,
            expires_at_ms,
            timeout_ms,
            last_outcome,
            status,
            bot_id,
            cron_expr,
            timezone,
            missed_run_policy,
            if dry_run { 1 } else { 0 },
            event_pattern,
            webhook_token,
            room_id,
        ],
    )
    .map_err(|e| e.to_string())?;

    load_by_id(conn, &id)?.ok_or_else(|| "Failed to read back scheduled task.".to_string())
}

pub fn list_tasks(app: &AppHandle, dir: Option<&str>) -> Result<Vec<ScheduledTask>, String> {
    let conn = db_conn(app)?;
    let resolved = dir.map(|d| resolve_project_dir(app, d));
    list_tasks_in_conn(&conn, resolved.as_deref())
}

fn publish_updated(task: &ScheduledTask) {
    crate::event_bus::publish(
        crate::events::SCHEDULED_TASK_UPDATED,
        serde_json::json!({ "task": task }),
    );
}

pub fn create_task(
    app: &AppHandle,
    mut input: CreateScheduledTaskInput,
) -> Result<ScheduledTask, String> {
    input.dir = resolve_project_dir(app, &input.dir);
    let conn = db_conn(app)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let task = upsert_task_in_conn(&conn, input, now_ms)?;
    publish_updated(&task);
    Ok(task)
}

/// Create/edit via the automation input (`at`/`every`/`daily`, expiry,
/// timeout). Same persistence path as [`create_task`].
pub fn create_automation_task(
    app: &AppHandle,
    mut input: UpsertScheduledTaskInput,
) -> Result<ScheduledTask, String> {
    input.dir = resolve_project_dir(app, &input.dir);
    let conn = db_conn(app)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let task = upsert_automation_task_in_conn(&conn, input, now_ms)?;
    publish_updated(&task);
    Ok(task)
}

pub fn toggle_task(app: &AppHandle, id: &str, enabled: bool) -> Result<ScheduledTask, String> {
    let conn = db_conn(app)?;
    let existing =
        load_by_id(&conn, id)?.ok_or_else(|| format!("Scheduled task '{id}' not found."))?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    // Enabling re-arms even a `done` task (explicit user action); disabling a
    // `done` task leaves it done rather than downgrading it to paused.
    let status = if enabled {
        "active".to_string()
    } else if existing.status == "done" {
        "done".to_string()
    } else {
        "paused".to_string()
    };
    let next_run = if status == "done" {
        None
    } else {
        compute_next_run_at_ms_ext(
            &existing.trigger,
            existing.interval_minutes,
            existing.daily_time.as_deref(),
            existing.cron_expr.as_deref(),
            existing.timezone.as_deref(),
            existing.trigger_at_ms,
            existing.expires_at_ms,
            enabled,
            now_ms,
        )
    };
    conn.execute(
        "UPDATE scheduled_tasks
          SET enabled = ?1, status = ?2, next_run_at_ms = ?3, updated_at_ms = ?4
          WHERE id = ?5",
        params![if enabled { 1 } else { 0 }, status, next_run, now_ms, id],
    )
    .map_err(|e| e.to_string())?;
    let updated = load_by_id(&conn, id)?
        .ok_or_else(|| format!("Scheduled task '{id}' not found after update."))?;
    publish_updated(&updated);
    Ok(updated)
}

pub fn delete_task(app: &AppHandle, id: &str) -> Result<bool, String> {
    let conn = db_conn(app)?;
    let existing = load_by_id(&conn, id)?;
    let deleted = conn
        .execute("DELETE FROM scheduled_tasks WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    let _ = conn.execute(
        "DELETE FROM scheduled_task_runs WHERE task_id = ?1",
        params![id],
    );
    if deleted > 0 {
        crate::event_bus::publish(
            crate::events::SCHEDULED_TASK_UPDATED,
            serde_json::json!({
                "deleted_id": id,
                "dir": existing.map(|t| t.dir),
            }),
        );
    }
    Ok(deleted > 0)
}

fn next_run_for_task(task: &ScheduledTask, now_ms: i64) -> Option<i64> {
    compute_next_run_at_ms_ext(
        &task.trigger,
        task.interval_minutes,
        task.daily_time.as_deref(),
        task.cron_expr.as_deref(),
        task.timezone.as_deref(),
        task.trigger_at_ms,
        task.expires_at_ms,
        task.enabled,
        now_ms,
    )
}

/// Claim one due slot before starting its run.
///
/// The compare-and-swap on `next_run_at_ms` plus the `last_status` guard makes
/// "this slot is being fired" durable. A crash after the claim leaves
/// `starting`, which [`reconcile_stale_start_claims_in_conn`] settles instead of
/// firing the slot twice.
pub fn try_claim_due_in_conn(
    conn: &Connection,
    task: &ScheduledTask,
    now_ms: i64,
) -> Result<bool, String> {
    ensure_table(conn)?;
    let changed = conn
        .execute(
            "UPDATE scheduled_tasks
                SET last_status = 'starting', updated_at_ms = ?1
              WHERE id = ?2
                AND next_run_at_ms IS ?3
                AND enabled = 1
                AND (last_status IS NULL OR last_status NOT IN ('running', 'queued', 'starting'))",
            params![now_ms, task.id, task.next_run_at_ms],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed == 1)
}

/// Settle start claims that never reported back. At-most-once: the slot is
/// consumed (the next run is advanced), never re-fired, because the run may
/// have started before the process died.
pub fn reconcile_stale_start_claims_in_conn(
    conn: &Connection,
    now_ms: i64,
) -> Result<Vec<ScheduledTask>, String> {
    ensure_table(conn)?;
    let stale_before = now_ms - START_CLAIM_STALE_MS;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {SELECT_COLS} FROM scheduled_tasks
              WHERE last_status = 'starting' AND updated_at_ms <= ?1"
        ))
        .map_err(|e| e.to_string())?;
    let stale: Vec<ScheduledTask> = stmt
        .query_map(params![stale_before], row_to_task)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    drop(stmt);
    let mut settled = Vec::new();
    for task in stale {
        let next_run = next_run_for_task(&task, now_ms);
        let changed = conn
            .execute(
                "UPDATE scheduled_tasks
                    SET last_status = 'interrupted',
                        last_outcome = 'interrupted',
                        next_run_at_ms = ?1,
                        updated_at_ms = ?2
                  WHERE id = ?3
                    AND last_status = 'starting'
                    AND updated_at_ms <= ?4",
                params![next_run, now_ms, task.id, stale_before],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            continue;
        }
        let _ = record_task_run_in_conn(
            conn,
            &task.id,
            now_ms,
            Some(now_ms),
            "interrupted",
            Some("Start claim expired; the run may have started and is not re-fired."),
            None,
            false,
            now_ms,
        );
        if let Ok(Some(refreshed)) = load_by_id(conn, &task.id) {
            settled.push(refreshed);
        }
    }
    Ok(settled)
}

/// Record a successfully started fire: bumps `run_count`, syncs the legacy
/// `last_run_at_ms` / `last_status` columns, stamps `last_outcome`
/// (`fired` vs `late` by due-instant drift), recomputes `next_run_at_ms`,
/// settles a fired one-shot (`at`) task to `done` (disabled, no next run), and
/// appends a trigger-history row.
/// Settle runs that outlived their durable deadline.
///
/// The row is settled before the caller aborts the session, so a late session
/// outcome cannot overwrite the timeout marker. Returns each settled task and
/// the session id that should be aborted.
pub fn settle_timed_out_in_conn(
    conn: &Connection,
    now_ms: i64,
) -> Result<Vec<(ScheduledTask, String)>, String> {
    ensure_table(conn)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {SELECT_COLS} FROM scheduled_tasks
              WHERE last_status = 'running'
                AND timeout_at_ms IS NOT NULL
                AND timeout_at_ms <= ?1"
        ))
        .map_err(|e| e.to_string())?;
    let overdue: Vec<ScheduledTask> = stmt
        .query_map(params![now_ms], row_to_task)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    drop(stmt);
    let mut settled = Vec::new();
    for task in overdue {
        let Some(session_id) = task.last_session_id.clone() else {
            // Nothing to abort; still clear the deadline so it is not retried.
            conn.execute(
                "UPDATE scheduled_tasks
                    SET last_status = 'timeout',
                        last_outcome = 'timeout',
                        timeout_at_ms = NULL,
                        updated_at_ms = ?1
                  WHERE id = ?2 AND timeout_at_ms IS NOT NULL AND timeout_at_ms <= ?1",
                params![now_ms, task.id],
            )
            .map_err(|e| e.to_string())?;
            continue;
        };
        let changed = conn
            .execute(
                "UPDATE scheduled_tasks
                    SET last_status = 'timeout',
                        last_outcome = 'timeout',
                        last_session_id = NULL,
                        timeout_at_ms = NULL,
                        updated_at_ms = ?1
                  WHERE id = ?2 AND timeout_at_ms IS NOT NULL AND timeout_at_ms <= ?1",
                params![now_ms, task.id],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            continue;
        }
        let budget = task.timeout_ms.unwrap_or(0);
        let _ = record_task_run_in_conn(
            conn,
            &task.id,
            now_ms,
            Some(now_ms),
            "timeout",
            Some(&format!(
                "Run exceeded its {budget} ms budget and was aborted."
            )),
            Some(&session_id),
            false,
            now_ms,
        );
        if let Ok(Some(refreshed)) = load_by_id(conn, &task.id) {
            settled.push((refreshed, session_id));
        }
    }
    Ok(settled)
}

/// Probe one wake gate. Read-only and bounded: the gate kind is a fixed
/// vocabulary, never a command the model wrote.
fn probe_watch_gate(kind: &str, target: &str, dir: &str) -> Result<String, String> {
    match kind {
        "branch-head" => {
            let branch = if target.trim().is_empty() {
                "HEAD"
            } else {
                target.trim()
            };
            let output = crate::git::git_command(dir)
                .args(["rev-parse", "--verify", branch])
                .output()
                .map_err(|e| format!("git rev-parse: {e}"))?;
            if !output.status.success() {
                return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
            }
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        }
        "file-hash" => {
            let root = std::fs::canonicalize(dir).map_err(|e| format!("{dir}: {e}"))?;
            let candidate = root.join(target.trim());
            let canonical = candidate
                .canonicalize()
                .map_err(|e| format!("{}: {e}", candidate.display()))?;
            if !canonical.starts_with(&root) {
                return Err("gate target escapes the project directory".to_string());
            }
            let bytes = std::fs::read(&canonical).map_err(|e| e.to_string())?;
            use sha2::{Digest, Sha256};
            Ok(format!("{:x}", Sha256::digest(&bytes)))
        }
        "pr-checks" => {
            let output = crate::proc::hidden_cmd("gh")
                .current_dir(dir)
                .args(["pr", "checks", target.trim()])
                .output()
                .map_err(|e| format!("gh pr checks: {e}"))?;
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if stdout.is_empty() {
                return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
            }
            Ok(stdout)
        }
        other => Err(format!("unknown wake gate '{other}'")),
    }
}

/// Persist one gate observation.
pub fn persist_gate_outcome_in_conn(
    conn: &Connection,
    id: &str,
    outcome: &crate::agent::wake_gate::GateOutcome,
    now_ms: i64,
) -> Result<(), String> {
    conn.execute(
        "UPDATE scheduled_tasks
            SET watch_last_value = ?1,
                wake_day = ?2,
                wakes_today = ?3,
                watch_checked_at_ms = ?4,
                watch_error = ?5,
                updated_at_ms = ?4
          WHERE id = ?6",
        params![
            outcome.last_value,
            outcome.wake_day,
            outcome.wakes_today,
            now_ms,
            outcome.error,
            id
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Consume one due slot without starting a run (a quiet gate check).
pub fn advance_slot_quietly_in_conn(
    conn: &Connection,
    task: &ScheduledTask,
    now_ms: i64,
) -> Result<(), String> {
    ensure_table(conn)?;
    let next_run = next_run_for_task(task, now_ms);
    conn.execute(
        "UPDATE scheduled_tasks
            SET next_run_at_ms = ?1, updated_at_ms = ?2
          WHERE id = ?3 AND next_run_at_ms IS ?4",
        params![next_run, now_ms, task.id, task.next_run_at_ms],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Configure (or clear) a task's wake gate. Changing the kind or target resets
/// the observation and the daily counter; re-saving the same gate keeps them.
pub fn set_gate_in_conn(
    conn: &Connection,
    id: &str,
    gate: Option<&str>,
    target: Option<&str>,
    wake_budget_per_day: Option<u32>,
) -> Result<ScheduledTask, String> {
    ensure_table(conn)?;
    let task = load_by_id(conn, id)?.ok_or_else(|| format!("Scheduled task '{id}' not found."))?;
    let gate = gate
        .map(|g| g.trim().to_ascii_lowercase())
        .filter(|g| !g.is_empty());
    if let Some(kind) = gate.as_deref() {
        if !crate::agent::wake_gate::is_supported_kind(kind) {
            return Err(format!(
                "Unsupported wake gate '{kind}': use branch-head, file-hash or pr-checks."
            ));
        }
    }
    let target = target
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    if gate.is_some() && target.is_none() {
        return Err("A wake gate needs a target (branch, file or PR).".to_string());
    }
    let budget = wake_budget_per_day
        .map(|b| b.clamp(1, 24))
        .unwrap_or_else(|| task.wake_budget_per_day.clamp(1, 24));
    let same = task.watch_gate == gate && task.watch_target == target;
    let keep = same && gate.is_some();
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "UPDATE scheduled_tasks
            SET watch_gate = ?1,
                watch_target = ?2,
                wake_budget_per_day = ?3,
                watch_last_value = CASE WHEN ?4 THEN watch_last_value ELSE NULL END,
                watch_checked_at_ms = CASE WHEN ?4 THEN watch_checked_at_ms ELSE NULL END,
                wake_day = CASE WHEN ?4 THEN wake_day ELSE NULL END,
                wakes_today = CASE WHEN ?4 THEN wakes_today ELSE 0 END,
                watch_error = NULL,
                updated_at_ms = ?5
          WHERE id = ?6",
        params![gate, target, budget, keep, now_ms, id],
    )
    .map_err(|e| e.to_string())?;
    load_by_id(conn, id)?.ok_or_else(|| "Scheduled task disappeared.".to_string())
}

#[tauri::command]
pub async fn scheduled_task_set_gate(
    app_handle: AppHandle,
    id: String,
    gate: Option<String>,
    target: Option<String>,
    wake_budget_per_day: Option<u32>,
) -> Result<ScheduledTask, String> {
    let task = {
        let conn = db_conn(&app_handle)?;
        set_gate_in_conn(
            &conn,
            &id,
            gate.as_deref(),
            target.as_deref(),
            wake_budget_per_day,
        )?
    };
    publish_updated(&task);
    Ok(task)
}

pub fn apply_fire_outcome_in_conn(
    conn: &Connection,
    task: &ScheduledTask,
    session_id: &str,
    run_status: &str,
    now_ms: i64,
) -> Result<ScheduledTask, String> {
    apply_fire_outcome_with_reason_in_conn(conn, task, session_id, run_status, now_ms, None)
}

/// [`apply_fire_outcome_in_conn`] with the trigger reason recorded in history.
pub fn apply_fire_outcome_with_reason_in_conn(
    conn: &Connection,
    task: &ScheduledTask,
    session_id: &str,
    run_status: &str,
    now_ms: i64,
    reason: Option<&str>,
) -> Result<ScheduledTask, String> {
    ensure_table(conn)?;
    let outcome = classify_fire_outcome(task.next_run_at_ms, now_ms);
    let (enabled, status, next_run) = if task.trigger == "at" {
        (0, "done".to_string(), None)
    } else {
        (
            if task.enabled { 1 } else { 0 },
            normalize_task_status(Some(&task.status), task.enabled),
            next_run_for_task(task, now_ms),
        )
    };
    // The deadline is durable: a restart still settles a run that outlived it.
    let timeout_at = task.timeout_ms.map(|ms| now_ms.saturating_add(ms));
    conn.execute(
        "UPDATE scheduled_tasks
         SET last_run_at_ms = ?1,
             next_run_at_ms = ?2,
             last_status = ?3,
             last_session_id = ?4,
             last_outcome = ?5,
             run_count = run_count + 1,
             enabled = ?6,
             status = ?7,
             timeout_at_ms = ?9,
             updated_at_ms = ?1
         WHERE id = ?8",
        params![
            now_ms, next_run, run_status, session_id, outcome, enabled, status, task.id, timeout_at
        ],
    )
    .map_err(|e| e.to_string())?;
    let detail = match reason {
        Some(reason) => format!("Run started (status: {run_status}, reason: {reason})"),
        None => format!("Run started (status: {run_status})"),
    };
    let _ = record_task_run_in_conn(
        conn,
        &task.id,
        now_ms,
        Some(now_ms),
        outcome,
        Some(&detail),
        Some(session_id),
        false,
        now_ms,
    )?;
    load_by_id(conn, &task.id)?.ok_or_else(|| "Scheduled task disappeared.".to_string())
}

/// Record a fire attempt that never started (harness start error): outcome
/// `failed`, legacy `last_status` kept in sync, next run recomputed so the
/// ticker does not hot-retry, and `run_count` untouched (nothing ran).
pub fn record_start_failure_in_conn(
    conn: &Connection,
    task: &ScheduledTask,
    now_ms: i64,
) -> Result<ScheduledTask, String> {
    ensure_table(conn)?;
    let next_run = next_run_for_task(task, now_ms);
    conn.execute(
        "UPDATE scheduled_tasks
          SET last_run_at_ms = ?1,
              next_run_at_ms = ?2,
              last_status = 'failed',
              last_outcome = 'failed',
              timeout_at_ms = NULL,
              updated_at_ms = ?1
          WHERE id = ?3",
        params![now_ms, next_run, task.id],
    )
    .map_err(|e| e.to_string())?;
    let _ = record_task_run_in_conn(
        conn,
        &task.id,
        now_ms,
        Some(now_ms),
        "failed",
        Some("Failed to start run."),
        None,
        false,
        now_ms,
    )?;
    load_by_id(conn, &task.id)?.ok_or_else(|| "Scheduled task disappeared.".to_string())
}

/// Record a fire attempt suppressed at fire time (task disabled, done, or
/// over the concurrency cap on a non-retryable path): outcome `skipped`,
/// attempt time kept in `last_run_at_ms`, lifecycle status reconciled
/// (`done` stays terminal, disabled reads `paused`).
pub fn record_skipped_in_conn(
    conn: &Connection,
    task: &ScheduledTask,
    now_ms: i64,
) -> Result<ScheduledTask, String> {
    ensure_table(conn)?;
    let (enabled, status, next_run) = if task.status == "done" {
        (0, "done".to_string(), None)
    } else if !task.enabled {
        (0, "paused".to_string(), None)
    } else {
        (1, "active".to_string(), next_run_for_task(task, now_ms))
    };
    conn.execute(
        "UPDATE scheduled_tasks
          SET last_run_at_ms = ?1,
              next_run_at_ms = ?2,
              last_outcome = 'skipped',
              enabled = ?3,
              status = ?4,
              timeout_at_ms = NULL,
              updated_at_ms = ?1
          WHERE id = ?5",
        params![now_ms, next_run, enabled, status, task.id],
    )
    .map_err(|e| e.to_string())?;
    let _ = record_task_run_in_conn(
        conn,
        &task.id,
        now_ms,
        Some(now_ms),
        "skipped",
        Some("Fire skipped (disabled, done, or over concurrency cap)."),
        None,
        false,
        now_ms,
    )?;
    load_by_id(conn, &task.id)?.ok_or_else(|| "Scheduled task disappeared.".to_string())
}

/// Record a missed recurring slot under `missed_run_policy = 'skip'`: do not
/// fire, advance `next_run_at_ms` to the next future slot, stamp outcome
/// `skipped`, and append history.
pub fn record_missed_skip_in_conn(
    conn: &Connection,
    task: &ScheduledTask,
    now_ms: i64,
) -> Result<ScheduledTask, String> {
    ensure_table(conn)?;
    let next_run = next_run_for_task(task, now_ms);
    conn.execute(
        "UPDATE scheduled_tasks
          SET last_run_at_ms = ?1,
              next_run_at_ms = ?2,
              last_outcome = 'skipped',
              timeout_at_ms = NULL,
              updated_at_ms = ?1
          WHERE id = ?3",
        params![now_ms, next_run, task.id],
    )
    .map_err(|e| e.to_string())?;
    let detail = format!(
        "Missed run skipped by policy (due_at_ms={}, now_ms={now_ms}).",
        task.next_run_at_ms.unwrap_or(0)
    );
    let _ = record_task_run_in_conn(
        conn,
        &task.id,
        now_ms,
        Some(now_ms),
        "skipped",
        Some(&detail),
        None,
        task.dry_run,
        now_ms,
    )?;
    load_by_id(conn, &task.id)?.ok_or_else(|| "Scheduled task disappeared.".to_string())
}

/// Record a dry-run fire: outcome and status `dry_run`, no harness/bot call,
/// `run_count` unchanged, next run advanced (or `at` settled `done`), and a
/// history row with `dry_run = 1`.
pub fn apply_dry_run_in_conn(
    conn: &Connection,
    task: &ScheduledTask,
    now_ms: i64,
) -> Result<ScheduledTask, String> {
    apply_dry_run_with_reason_in_conn(conn, task, now_ms, None)
}

/// [`apply_dry_run_in_conn`] with the trigger reason recorded in history.
pub fn apply_dry_run_with_reason_in_conn(
    conn: &Connection,
    task: &ScheduledTask,
    now_ms: i64,
    reason: Option<&str>,
) -> Result<ScheduledTask, String> {
    ensure_table(conn)?;
    let (enabled, status, next_run) = if task.trigger == "at" {
        (0, "done".to_string(), None)
    } else {
        (
            if task.enabled { 1 } else { 0 },
            normalize_task_status(Some(&task.status), task.enabled),
            next_run_for_task(task, now_ms),
        )
    };
    conn.execute(
        "UPDATE scheduled_tasks
          SET last_run_at_ms = ?1,
              next_run_at_ms = ?2,
              last_status = 'dry_run',
              last_session_id = NULL,
              last_outcome = 'dry_run',
              enabled = ?3,
              status = ?4,
              updated_at_ms = ?1
          WHERE id = ?5",
        params![now_ms, next_run, enabled, status, task.id],
    )
    .map_err(|e| e.to_string())?;
    let preview: String = task.prompt.trim().chars().take(160).collect();
    let detail = match reason {
        Some(reason) => format!("Dry run ({reason}): would run prompt: {preview}"),
        None => format!("Dry run: would run prompt: {preview}"),
    };
    let _ = record_task_run_in_conn(
        conn,
        &task.id,
        now_ms,
        Some(now_ms),
        "dry_run",
        Some(&detail),
        None,
        true,
        now_ms,
    )?;
    load_by_id(conn, &task.id)?.ok_or_else(|| "Scheduled task disappeared.".to_string())
}

/// Settle one expired task: terminal `done`, disabled, no next run, outcome
/// and legacy status both `expired`. `last_run_at_ms` keeps the last real run.
pub fn settle_expired_in_conn(
    conn: &Connection,
    task: &ScheduledTask,
    now_ms: i64,
) -> Result<ScheduledTask, String> {
    ensure_table(conn)?;
    conn.execute(
        "UPDATE scheduled_tasks
          SET enabled = 0,
              status = 'done',
              next_run_at_ms = NULL,
              last_status = 'expired',
              last_outcome = 'expired',
              updated_at_ms = ?1
          WHERE id = ?2",
        params![now_ms, task.id],
    )
    .map_err(|e| e.to_string())?;
    let _ = record_task_run_in_conn(
        conn,
        &task.id,
        now_ms,
        Some(now_ms),
        "expired",
        Some("Task expired before firing."),
        None,
        task.dry_run,
        now_ms,
    )?;
    load_by_id(conn, &task.id)?.ok_or_else(|| "Scheduled task disappeared.".to_string())
}

/// Settle every non-`done` task whose `expires_at_ms` has passed. Returns the
/// settled rows so the caller can publish them.
pub fn settle_expired_tasks_in_conn(
    conn: &Connection,
    now_ms: i64,
) -> Result<Vec<ScheduledTask>, String> {
    ensure_table(conn)?;
    let ids: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT id FROM scheduled_tasks
                  WHERE expires_at_ms IS NOT NULL
                    AND expires_at_ms <= ?1
                    AND COALESCE(status, 'active') <> 'done'",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![now_ms], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut ids = Vec::new();
        for r in rows {
            ids.push(r.map_err(|e| e.to_string())?);
        }
        ids
    };
    let mut settled = Vec::new();
    for id in ids {
        if let Some(task) = load_by_id(conn, &id)? {
            settled.push(settle_expired_in_conn(conn, &task, now_ms)?);
        }
    }
    Ok(settled)
}

/// Best-effort app-level outcome recording for fire paths that must not fail
/// the caller (failed start, skipped fire). Returns the refreshed row.
fn record_outcome_best_effort(
    app: &AppHandle,
    task: &ScheduledTask,
    now_ms: i64,
    failed: bool,
) -> Option<ScheduledTask> {
    let conn = db_conn(app).ok()?;
    let updated = if failed {
        record_start_failure_in_conn(&conn, task, now_ms).ok()?
    } else {
        record_skipped_in_conn(&conn, task, now_ms).ok()?
    };
    publish_updated(&updated);
    Some(updated)
}

fn mark_triggered_in_db(
    app: &AppHandle,
    task: &ScheduledTask,
    session_id: &str,
    status: &str,
    now_ms: i64,
    reason: Option<&str>,
) -> Result<ScheduledTask, String> {
    let conn = db_conn(app)?;
    apply_fire_outcome_with_reason_in_conn(&conn, task, session_id, status, now_ms, reason)
}

/// Fire a task bound to a Crew bot. The bot's own run API resolves the bot by
/// id or name, refuses missing/disabled bots with an error, and owns the
/// persona/thread/provider. Outcome bookkeeping mirrors the harness path so
/// expiry, `late`/`fired` classification, `at` settlement, and failed-start
/// semantics stay identical.
async fn trigger_bot_task(
    app: &AppHandle,
    task: &ScheduledTask,
    bot_ref: &str,
    now_ms: i64,
    trigger_reason: &str,
) -> Result<ScheduledTask, String> {
    let prompt = task.prompt.trim();
    if prompt.is_empty() {
        let _ = record_outcome_best_effort(app, task, now_ms, true);
        return Err("Scheduled task prompt cannot be empty.".to_string());
    }
    if let Some(room_id) = task
        .room_id
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        // Mark the task with the room event id *before* the reply run is
        // spawned, so the run-start link callback always sees the active row
        // and cannot race the fire bookkeeping.
        let hook_app = app.clone();
        let hook_task = task.clone();
        let hook_reason = trigger_reason.to_string();
        match crate::agent::crew_rooms::room_send_message_with_hook(
            app.clone(),
            room_id.to_string(),
            prompt.to_string(),
            None,
            Some(bot_ref.to_string()),
            Some(Box::new(
                move |event: &crate::agent::crew_rooms::CrewRoomEvent| {
                    let updated = mark_triggered_in_db(
                        &hook_app,
                        &hook_task,
                        &event.id,
                        "running",
                        now_ms,
                        Some(hook_reason.as_str()),
                    )?;
                    publish_updated(&updated);
                    Ok(())
                },
            )),
        )
        .await
        {
            Ok(_) => {}
            Err(e) => {
                let _ = record_outcome_best_effort(app, task, now_ms, true);
                return Err(e);
            }
        }
        let updated = {
            let conn = db_conn(app)?;
            load_by_id(&conn, &task.id)?.ok_or_else(|| "Scheduled task disappeared.".to_string())?
        };
        return Ok(updated);
    }
    let result = match crate::agent::bots::run_bot_by_name_or_id(app, bot_ref, prompt).await {
        Ok(result) => result,
        Err(e) => {
            // Missing/disabled bot or bot start failure: record `failed` and
            // surface the error instead of silently falling back to the
            // generic harness agent.
            let _ = record_outcome_best_effort(app, task, now_ms, true);
            return Err(e);
        }
    };
    let session_id = result.session_id;
    let initial_status = if session_id.starts_with("queued-") {
        "queued"
    } else {
        "running"
    };
    let updated = mark_triggered_in_db(
        app,
        task,
        &session_id,
        initial_status,
        now_ms,
        Some(trigger_reason),
    )?;
    crate::event_bus::publish(
        crate::events::SCHEDULED_TASK_TRIGGERED,
        serde_json::json!({
            "task": updated,
            "session_id": session_id,
            "reason": trigger_reason,
            "bot_id": result.bot_id,
        }),
    );
    publish_updated(&updated);
    Ok(updated)
}

pub async fn trigger_task_with_overrides(
    app: &AppHandle,
    task: ScheduledTask,
    provider_override: Option<String>,
    model_override: Option<String>,
    trigger_reason: &str,
) -> Result<ScheduledTask, String> {
    trigger_task_with_overrides_ext(
        app,
        task,
        provider_override,
        model_override,
        trigger_reason,
        None,
        None,
    )
    .await
}

/// Full fire path: optional dry-run override and optional event/webhook
/// payload (bounded to 8 KiB and appended to the prompt before any route).
#[allow(clippy::too_many_arguments)]
pub async fn trigger_task_with_overrides_ext(
    app: &AppHandle,
    task: ScheduledTask,
    provider_override: Option<String>,
    model_override: Option<String>,
    trigger_reason: &str,
    dry_run_override: Option<bool>,
    payload: Option<String>,
) -> Result<ScheduledTask, String> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    // Re-read the row so a toggle/expiry between selection and fire wins:
    // a `done` or expired task never starts, and a task disabled after the
    // ticker selected it records `skipped` instead of firing. A manual
    // ("run now") fire of a merely disabled task keeps its legacy behavior.
    let mut task = match db_conn(app) {
        Ok(conn) => load_by_id(&conn, &task.id).ok().flatten().unwrap_or(task),
        Err(_) => task,
    };
    if let Some(payload) = payload.as_deref() {
        task.prompt = append_payload_to_prompt(&task.prompt, Some(payload));
    }
    if task.status == "done" {
        return Ok(record_outcome_best_effort(app, &task, now_ms, false).unwrap_or(task));
    }
    if is_expired_at(task.expires_at_ms, now_ms) {
        if let Ok(conn) = db_conn(app) {
            if let Ok(settled) = settle_expired_in_conn(&conn, &task, now_ms) {
                publish_updated(&settled);
                return Ok(settled);
            }
        }
        return Ok(task);
    }
    if trigger_reason != "manual" && !task.enabled {
        return Ok(record_outcome_best_effort(app, &task, now_ms, false).unwrap_or(task));
    }
    if dry_run_override.unwrap_or(task.dry_run) {
        let conn = db_conn(app)?;
        let updated =
            apply_dry_run_with_reason_in_conn(&conn, &task, now_ms, Some(trigger_reason))?;
        publish_updated(&updated);
        return Ok(updated);
    }
    if let ScheduledRunRoute::Bot(bot_ref) = resolve_run_route(task.bot_id.as_deref()) {
        return trigger_bot_task(app, &task, &bot_ref, now_ms, trigger_reason).await;
    }
    let thread_id = format!("sched:{}:{}", task.id, now_ms);
    let worktree_dir = if task.worktree {
        match crate::agent::worktree::harness_worktree_create(
            thread_id.clone(),
            task.dir.clone(),
            None,
        )
        .await
        {
            Ok(wt) => Some(wt.worktree_dir),
            Err(e) => {
                tracing::warn!("scheduled task {} worktree unavailable: {}", task.id, e);
                None
            }
        }
    } else {
        None
    };

    let fallback_profile = if task.provider.is_none() && provider_override.is_none() {
        recent_provider_model()
    } else {
        None
    };
    let opts = HarnessOptions {
        dir: task.dir.clone(),
        session_id: None,
        thread_id: Some(thread_id),
        prompt: match agent_prompt_prefix(&task.agent) {
            Some(prefix) => format!("{prefix}{}", task.prompt),
            None => task.prompt.clone(),
        },
        attachments: Vec::new(),
        system_prompt: None,
        history: None,
        model: task
            .model
            .clone()
            .or(model_override)
            .or_else(|| fallback_profile.as_ref().map(|(_, m)| m.clone())),
        endpoint_url: None,
        api_key: None,
        max_turns: None,
        mode: Some("agent".to_string()),
        continuity_block: None,
        provider: task
            .provider
            .clone()
            .or(provider_override)
            .or_else(|| fallback_profile.as_ref().map(|(p, _)| p.clone())),
        thinking_mode: None,
        thinking_level: None,
        skills: None,
        worktree: worktree_dir,
        remote_server_id: None,
        fallback_provider: None,
        fallback_model: None,
        fallback_endpoint_url: None,
        fallback_api_key: None,
        fresh: Some(true),
        auto_approve_plan: Some(true),
        scheduled_task_id: Some(task.id.clone()),
    };

    let session_id = match harness_start_task(app.clone(), opts).await {
        Ok(session_id) => session_id,
        Err(e) => {
            // Record the failed start (outcome `failed`) before propagating,
            // so the row shows the attempt instead of silently staying due.
            let _ = record_outcome_best_effort(app, &task, now_ms, true);
            return Err(e);
        }
    };
    let initial_status = if session_id.starts_with("queued-") {
        "queued"
    } else {
        "running"
    };
    let updated = mark_triggered_in_db(
        app,
        &task,
        &session_id,
        initial_status,
        now_ms,
        Some(trigger_reason),
    )?;
    crate::event_bus::publish(
        crate::events::SCHEDULED_TASK_TRIGGERED,
        serde_json::json!({
            "task": updated,
            "session_id": session_id,
            "reason": trigger_reason,
        }),
    );
    publish_updated(&updated);
    Ok(updated)
}

pub async fn trigger_task(app: &AppHandle, id: &str) -> Result<ScheduledTask, String> {
    trigger_task_with_dry_run(app, id, None).await
}

/// Run a task now, optionally overriding its stored `dry_run` flag.
pub async fn trigger_task_with_dry_run(
    app: &AppHandle,
    id: &str,
    dry_run_override: Option<bool>,
) -> Result<ScheduledTask, String> {
    let task = {
        let conn = db_conn(app)?;
        load_by_id(&conn, id)?.ok_or_else(|| format!("Scheduled task '{id}' not found."))?
    };
    trigger_task_with_overrides_ext(app, task, None, None, "manual", dry_run_override, None).await
}

/// Trigger enabled `on_chat` rules matching a regular user chat prompt.
/// Runs asynchronously so sending a chat message never stalls.
pub fn trigger_on_chat_tasks(
    app: &AppHandle,
    dir: &str,
    prompt: &str,
    provider: Option<String>,
    model: Option<String>,
) -> usize {
    let resolved_dir = resolve_project_dir(app, dir);
    let Ok(tasks) = list_tasks(app, Some(&resolved_dir)) else {
        return 0;
    };
    let matched: Vec<ScheduledTask> = tasks
        .into_iter()
        .filter(|t| {
            t.enabled
                && t.trigger == "on_chat"
                && !matches!(t.last_status.as_deref(), Some("running" | "queued"))
                && matches_chat_prompt(t.chat_pattern.as_deref(), prompt)
        })
        .collect();
    let count = matched.len();
    for task in matched {
        // Chat events are not retryable, so a cap-blocked fire records
        // `skipped` instead of being silently dropped.
        let Some(permit) = AUTOMATION_RUN_LIMITER.try_acquire() else {
            tracing::warn!(
                "on_chat scheduled task {} skipped: concurrency cap reached",
                task.id
            );
            let _ = record_outcome_best_effort(
                app,
                &task,
                chrono::Utc::now().timestamp_millis(),
                false,
            );
            continue;
        };
        let app_clone = app.clone();
        let prov = provider.clone();
        let mod_name = model.clone();
        tauri::async_runtime::spawn(async move {
            let _permit = permit;
            if let Err(e) =
                trigger_task_with_overrides(&app_clone, task, prov, mod_name, "on_chat").await
            {
                tracing::warn!("on_chat scheduled task trigger failed: {}", e);
            }
        });
    }
    count
}

/// SQL guard for a run that is still in flight. Terminal outcomes, timeout
/// markers and cleared session ids are deliberately excluded so a late event
/// can never overwrite a settled row or hijack a newer fire.
const ACTIVE_RUN_STATUS_SQL: &str = "last_status IN ('running', 'queued', 'starting')";

fn load_by_session_id(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<ScheduledTask>, String> {
    let sql =
        format!("SELECT {SELECT_COLS} FROM scheduled_tasks WHERE last_session_id = ?1 LIMIT 1");
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map(params![session_id], row_to_task)
        .map_err(|e| e.to_string())?;
    match rows.next() {
        Some(Ok(task)) => Ok(Some(task)),
        Some(Err(e)) => Err(e.to_string()),
        None => Ok(None),
    }
}

/// Update `last_status` for the scheduled task tied to `session_id`.
///
/// Room-routed automations first record the room event id as
/// `last_session_id`; [`link_room_session`] replaces it with the real bot
/// session id as soon as the reply run starts. This function only updates a
/// task that has not already reached a terminal run status, so a late outcome
/// after timeout/cancel cannot rewrite the settled result.
pub fn record_session_outcome_in_conn(
    conn: &Connection,
    session_id: &str,
    status: &str,
    now_ms: i64,
) -> Result<Option<ScheduledTask>, String> {
    ensure_table(conn)?;
    let session_id = session_id.trim();
    let status = status.trim().to_ascii_lowercase();
    if session_id.is_empty() || status.is_empty() {
        return Ok(None);
    }
    let Some(task) = load_by_session_id(conn, session_id)? else {
        return Ok(None);
    };
    let changed = conn
        .execute(
            "UPDATE scheduled_tasks
                SET last_status = ?1, timeout_at_ms = NULL, updated_at_ms = ?2
              WHERE id = ?3
                AND last_session_id = ?4
                AND COALESCE(last_status, '') NOT IN (
                    'completed', 'failed', 'aborted', 'stopped', 'cancelled',
                    'canceled', 'interrupted', 'timeout'
                )",
            params![status, now_ms, task.id, session_id],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Ok(None);
    }
    load_by_id(conn, &task.id)
}

pub fn record_session_outcome(session_id: &str, status: &str) {
    let Some(app) = crate::agent::permission_store::app_handle() else {
        return;
    };
    let Ok(conn) = db_conn(&app) else {
        return;
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    if let Ok(Some(refreshed)) = record_session_outcome_in_conn(&conn, session_id, status, now_ms) {
        publish_updated(&refreshed);
    }
}

/// Link a room-routed run from the room event id recorded at fire time to the
/// real bot session id once `room_send_message` has started the member run.
/// Only the active fire that still points at `room_event_id` is updated, so a
/// stale room completion can never take over a newer run of the same task.
pub fn link_room_session_in_conn(
    conn: &Connection,
    room_event_id: &str,
    session_id: &str,
    now_ms: i64,
) -> Result<Option<ScheduledTask>, String> {
    ensure_table(conn)?;
    let event_id = room_event_id.trim();
    let session_id = session_id.trim();
    if event_id.is_empty() || session_id.is_empty() || event_id == session_id {
        return Ok(None);
    }
    let Some(task) = load_by_session_id(conn, event_id)? else {
        return Ok(None);
    };
    let changed = conn
        .execute(
            &format!(
                "UPDATE scheduled_tasks
                    SET last_session_id = ?1, updated_at_ms = ?2
                  WHERE id = ?3
                    AND last_session_id = ?4
                    AND {ACTIVE_RUN_STATUS_SQL}"
            ),
            params![session_id, now_ms, task.id, event_id],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Ok(None);
    }
    load_by_id(conn, &task.id)
}

pub fn link_room_session(room_event_id: &str, session_id: &str) {
    let Some(app) = crate::agent::permission_store::app_handle() else {
        return;
    };
    let Ok(conn) = db_conn(&app) else {
        return;
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    if let Ok(Some(refreshed)) = link_room_session_in_conn(&conn, room_event_id, session_id, now_ms)
    {
        publish_updated(&refreshed);
    }
}

/// Settle a room-routed scheduled task from the room reply lifecycle. Matches
/// either the real bot session id (after linking) or the original room event id
/// (start failure, or a completion that beat the link update). Only an active
/// run is settled: timeout/cancel/finished rows are left untouched, and a newer
/// fire with a different event/session id is never hijacked. A failure with no
/// real session clears the event id instead of leaving a non-session value in
/// `last_session_id`.
pub fn settle_room_reply_in_conn(
    conn: &Connection,
    room_event_id: &str,
    session_id: Option<&str>,
    status: &str,
    now_ms: i64,
) -> Result<Option<ScheduledTask>, String> {
    ensure_table(conn)?;
    let event_id = room_event_id.trim();
    let session_id = session_id.map(str::trim).filter(|value| !value.is_empty());
    let status = status.trim().to_ascii_lowercase();
    if event_id.is_empty() || status.is_empty() {
        return Ok(None);
    }
    let task_id: Option<String> = conn
        .query_row(
            &format!(
                "SELECT id FROM scheduled_tasks
                  WHERE (last_session_id = ?1 OR (?2 IS NOT NULL AND last_session_id = ?2))
                    AND {ACTIVE_RUN_STATUS_SQL}
                  LIMIT 1"
            ),
            params![event_id, session_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(task_id) = task_id else {
        return Ok(None);
    };
    let changed = conn
        .execute(
            &format!(
                "UPDATE scheduled_tasks
                    SET last_status = ?1,
                        last_session_id = ?2,
                        timeout_at_ms = NULL,
                        updated_at_ms = ?3
                  WHERE id = ?4
                    AND (last_session_id = ?5 OR (?6 IS NOT NULL AND last_session_id = ?6))
                    AND {ACTIVE_RUN_STATUS_SQL}"
            ),
            params![status, session_id, now_ms, &task_id, event_id, session_id],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Ok(None);
    }
    load_by_id(conn, &task_id)
}

pub fn settle_room_reply(room_event_id: &str, session_id: Option<&str>, status: &str) {
    let Some(app) = crate::agent::permission_store::app_handle() else {
        return;
    };
    let Ok(conn) = db_conn(&app) else {
        return;
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    if let Ok(Some(refreshed)) =
        settle_room_reply_in_conn(&conn, room_event_id, session_id, status, now_ms)
    {
        publish_updated(&refreshed);
    }
}

/// Link a newly promoted queued session id to its scheduled task when `start_next_pending`
/// starts a queued run with the real `session_id`.
pub fn update_promoted_session(queued_id: &str, real_session_id: &str) {
    let Some(app) = crate::agent::permission_store::app_handle() else {
        return;
    };
    let Ok(conn) = db_conn(&app) else {
        return;
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    let changed = conn
        .execute(
            "UPDATE scheduled_tasks
             SET last_session_id = ?1,
                 last_status = 'running',
                 timeout_at_ms = CASE
                     WHEN timeout_ms IS NOT NULL THEN ?2 + timeout_ms
                     ELSE NULL
                 END,
                 updated_at_ms = ?2
             WHERE last_session_id = ?3",
            params![real_session_id, now_ms, queued_id],
        )
        .unwrap_or(0);
    if changed > 0 {
        if let Ok(mut stmt) = conn.prepare(&format!(
            "SELECT {SELECT_COLS} FROM scheduled_tasks WHERE last_session_id = ?1 LIMIT 1"
        )) {
            if let Ok(task) = stmt.query_row(params![real_session_id], row_to_task) {
                publish_updated(&task);
            }
        }
    }
}

/// Bound an event/webhook payload to [`MAX_EVENT_PAYLOAD_BYTES`] at a UTF-8
/// character boundary. Empty/whitespace payloads return `None`.
pub fn bound_event_payload(payload: Option<&str>) -> Option<String> {
    let trimmed = payload?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut end = trimmed.len().min(MAX_EVENT_PAYLOAD_BYTES);
    while !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Some(trimmed[..end].to_string())
}

/// Append a bounded payload block to a task prompt (unchanged when empty).
pub fn append_payload_to_prompt(prompt: &str, payload: Option<&str>) -> String {
    match bound_event_payload(payload) {
        Some(payload) => format!("{}\n\nEvent payload:\n{payload}", prompt.trim_end()),
        None => prompt.to_string(),
    }
}

/// Match an event name against an `event_pattern`: `*` (or empty/absent)
/// matches every non-empty event; otherwise the pattern is a `|`-separated
/// list of case-insensitive substrings.
pub fn matches_event_pattern(pattern: Option<&str>, event: &str) -> bool {
    let event = event.trim();
    if event.is_empty() {
        return false;
    }
    let Some(pattern) = pattern.map(str::trim).filter(|p| !p.is_empty()) else {
        return true;
    };
    if pattern == "*" {
        return true;
    }
    let lower_event = event.to_ascii_lowercase();
    pattern
        .split('|')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .any(|token| token == "*" || lower_event.contains(&token.to_ascii_lowercase()))
}

/// Length-checked, byte-wise XOR comparison for webhook tokens.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Pure event routing: enabled `event` tasks whose pattern matches `event`,
/// optionally restricted to one project dir (already resolved by the caller).
pub fn select_event_tasks(
    tasks: &[ScheduledTask],
    event: &str,
    dir: Option<&str>,
) -> Vec<ScheduledTask> {
    let dir = dir.map(str::trim).filter(|d| !d.is_empty());
    tasks
        .iter()
        .filter(|t| {
            t.enabled
                && t.trigger == "event"
                && !matches!(t.last_status.as_deref(), Some("running" | "queued"))
                && dir.is_none_or(|d| t.dir == d)
                && matches_event_pattern(t.event_pattern.as_deref(), event)
        })
        .cloned()
        .collect()
}

/// Pure webhook routing: find the enabled `webhook` task whose stored token
/// matches `token` using a constant-time-ish comparison. Errors never include
/// the token.
pub fn select_webhook_task(tasks: &[ScheduledTask], token: &str) -> Result<ScheduledTask, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err("Webhook token is required.".to_string());
    }
    let mut disabled_match = false;
    for task in tasks.iter().filter(|t| t.trigger == "webhook") {
        let Some(stored) = task.webhook_token.as_deref() else {
            continue;
        };
        if constant_time_eq(stored.as_bytes(), token.as_bytes()) {
            if task.enabled {
                return Ok(task.clone());
            }
            disabled_match = true;
        }
    }
    if disabled_match {
        Err("Webhook task is disabled.".to_string())
    } else {
        Err("No enabled webhook task matches that token.".to_string())
    }
}

/// Start the background ticker checking due `interval` / `daily` / `at`
/// schedules. Only the holder of the `automation_leader_lease` leader lease
/// settles expiries and fires due tasks; at most
/// [`MAX_CONCURRENT_AUTOMATION_RUNS`] fires start concurrently, and a task
/// deferred by the cap stays due for the next tick.
pub fn init(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let lease_id = format!("automation-{}", uuid::Uuid::new_v4());
        let mut is_leader = false;
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(SCHEDULER_POLL_SECS));
        // Skip immediate burst on boot; check after the first poll interval.
        ticker.tick().await;
        while !crate::shutdown::is_shutting_down() {
            ticker.tick().await;
            if crate::shutdown::is_shutting_down() {
                break;
            }
            if !crate::aleph_auth::is_authenticated() {
                is_leader = false;
                continue;
            }
            let now_ms = chrono::Utc::now().timestamp_millis();
            // Leader gate: renew when leading, otherwise try to take over an
            // expired lease. A non-leader tick does nothing, so two app
            // instances sharing one global.db cannot double-fire.
            is_leader = match db_conn(&app) {
                Ok(conn) => {
                    if is_leader {
                        renew_automation_lease(
                            &conn,
                            &lease_id,
                            now_ms,
                            AUTOMATION_LEADER_LEASE_TTL_MS,
                        )
                        .unwrap_or(false)
                    } else {
                        try_acquire_automation_lease(
                            &conn,
                            &lease_id,
                            now_ms,
                            AUTOMATION_LEADER_LEASE_TTL_MS,
                        )
                        .unwrap_or(false)
                    }
                }
                Err(_) => false,
            };
            if !is_leader {
                continue;
            }
            // Expiry sweep first: an expired task settles `done`/`expired`
            // on this tick and is never selected as due below.
            if let Ok(conn) = db_conn(&app) {
                match settle_expired_tasks_in_conn(&conn, now_ms) {
                    Ok(settled) => {
                        for task in &settled {
                            publish_updated(task);
                        }
                    }
                    Err(e) => tracing::warn!("scheduled task expiry sweep failed: {}", e),
                }
            }
            // A claim whose process died is settled before anything is selected,
            // so a crash between start and outcome cannot fire the slot twice.
            if let Ok(conn) = db_conn(&app) {
                match reconcile_stale_start_claims_in_conn(&conn, now_ms) {
                    Ok(settled) => {
                        for task in &settled {
                            publish_updated(task);
                        }
                    }
                    Err(e) => tracing::warn!("scheduled task start-claim sweep failed: {}", e),
                }
            }
            // Runs past their durable deadline are settled `timeout` first, then
            // aborted. The row no longer names the session, so a late outcome
            // cannot overwrite the timeout marker.
            let timed_out = db_conn(&app)
                .ok()
                .and_then(|conn| settle_timed_out_in_conn(&conn, now_ms).ok())
                .unwrap_or_default();
            for (task, session_id) in timed_out {
                publish_updated(&task);
                tauri::async_runtime::spawn(async move {
                    if let Err(error) =
                        crate::agent::harness::harness_abort(session_id.clone()).await
                    {
                        tracing::debug!(
                            "scheduled task timeout: abort of {session_id} failed: {error}"
                        );
                    }
                });
            }
            let due: Vec<ScheduledTask> = match db_conn(&app) {
                Ok(conn) => {
                    let sql = format!(
                        "SELECT {SELECT_COLS} FROM scheduled_tasks
                         WHERE enabled = 1
                           AND trigger_kind IN ('interval', 'every', 'daily', 'at', 'cron')
                           AND next_run_at_ms IS NOT NULL
                           AND next_run_at_ms <= ?1"
                    );
                    match conn.prepare(&sql) {
                        Ok(mut stmt) => stmt
                            .query_map(params![now_ms], row_to_task)
                            .map(|rows| rows.filter_map(Result::ok).collect())
                            .unwrap_or_default(),
                        Err(_) => Vec::new(),
                    }
                }
                Err(_) => Vec::new(),
            };
            for task in due {
                if matches!(
                    task.last_status.as_deref(),
                    Some("running" | "queued" | "starting")
                ) {
                    continue;
                }
                // Server-checked wake gate: only a changed value wakes the
                // model. Every other decision consumes the slot without a run,
                // so the gate is not re-probed every 20 seconds.
                if let Some(kind) = task.watch_gate.as_deref() {
                    let state = crate::agent::wake_gate::GateState {
                        kind: kind.to_string(),
                        target: task.watch_target.clone().unwrap_or_default(),
                        last_value: task.watch_last_value.clone(),
                        wake_day: task.wake_day.clone(),
                        wakes_today: task.wakes_today,
                        budget_per_day: task.wake_budget_per_day,
                    };
                    let outcome = crate::agent::wake_gate::evaluate(
                        &state,
                        probe_watch_gate(&state.kind, &state.target, &task.dir),
                        now_ms,
                    );
                    let Ok(conn) = db_conn(&app) else {
                        continue;
                    };
                    if let Err(error) =
                        persist_gate_outcome_in_conn(&conn, &task.id, &outcome, now_ms)
                    {
                        tracing::warn!("scheduled task gate persist failed: {error}");
                    }
                    if outcome.decision != haru_runtime::wake_gate::GateDecision::Changed {
                        if let Err(error) = advance_slot_quietly_in_conn(&conn, &task, now_ms) {
                            tracing::warn!("scheduled task quiet advance failed: {error}");
                        }
                        continue;
                    }
                }
                // Missed-run policy: a recurring slot overdue past the grace
                // window under `skip` advances without firing and records a
                // skipped outcome/history; `catch_up` (or a one-shot) fires
                // once and is classified `late` by the fire-outcome path.
                if decide_missed_run_policy(
                    &task.trigger,
                    &task.missed_run_policy,
                    task.next_run_at_ms,
                    now_ms,
                ) == MissedRunDecision::Skip
                {
                    if let Ok(conn) = db_conn(&app) {
                        match record_missed_skip_in_conn(&conn, &task, now_ms) {
                            Ok(updated) => publish_updated(&updated),
                            Err(e) => tracing::warn!(
                                "scheduled task {} missed-skip failed: {}",
                                task.id,
                                e
                            ),
                        }
                    }
                    continue;
                }
                // Cap reached: leave the task due; the next tick retries it
                // (and records it `late` once it is >5 min past due).
                // One active run per bot: a second scheduled task for the same
                // bot waits for the next tick instead of overlapping its thread.
                // Room-routed fires are bounded by the room, not the bot.
                if task
                    .room_id
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    if let Some(bot_id) = task
                        .bot_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|bot| !bot.is_empty())
                    {
                        let busy = crate::agent::bots::tasks(&app, Some(bot_id))
                            .map(|rows| {
                                rows.iter()
                                    .any(|row| matches!(row.status.as_str(), "queued" | "running"))
                            })
                            .unwrap_or(false);
                        if busy {
                            continue;
                        }
                    }
                }
                let Some(permit) = AUTOMATION_RUN_LIMITER.try_acquire() else {
                    continue;
                };
                // Claim the slot durably before starting: the CAS fails if
                // another path (run-now, event, webhook) already took it.
                let claimed = db_conn(&app)
                    .ok()
                    .and_then(|conn| try_claim_due_in_conn(&conn, &task, now_ms).ok())
                    .unwrap_or(false);
                if !claimed {
                    continue;
                }
                let app_clone = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _permit = permit;
                    if let Err(e) =
                        trigger_task_with_overrides(&app_clone, task, None, None, "schedule").await
                    {
                        tracing::warn!("scheduled task tick failed: {}", e);
                    }
                });
            }
        }
        if is_leader {
            if let Ok(conn) = db_conn(&app) {
                let _ = release_automation_lease(&conn, &lease_id);
            }
        }
    });
}

// ── Tauri commands ───────────────────────────────────────────────────────────

#[tauri::command]
pub async fn scheduled_tasks_list(
    app_handle: AppHandle,
    dir: Option<String>,
) -> Result<Vec<ScheduledTask>, String> {
    list_tasks(&app_handle, dir.as_deref())
}

#[tauri::command]
pub async fn scheduled_tasks_create(
    app_handle: AppHandle,
    input: CreateScheduledTaskInput,
) -> Result<ScheduledTask, String> {
    create_task(&app_handle, input)
}

/// Create/edit with automation triggers (`at` / `every` / `daily`), expiry,
/// and timeout. Additive alongside `scheduled_tasks_create`, whose legacy
/// input shape is unchanged for existing callers.
#[tauri::command]
pub async fn scheduled_tasks_create_automation(
    app_handle: AppHandle,
    input: UpsertScheduledTaskInput,
) -> Result<ScheduledTask, String> {
    create_automation_task(&app_handle, input)
}

#[tauri::command]
pub async fn scheduled_tasks_toggle(
    app_handle: AppHandle,
    id: String,
    enabled: bool,
) -> Result<ScheduledTask, String> {
    toggle_task(&app_handle, &id, enabled)
}

#[tauri::command]
pub async fn scheduled_tasks_delete(app_handle: AppHandle, id: String) -> Result<bool, String> {
    delete_task(&app_handle, &id)
}

#[tauri::command]
pub async fn scheduled_tasks_run_now(
    app_handle: AppHandle,
    id: String,
    dry_run: Option<bool>,
) -> Result<ScheduledTask, String> {
    trigger_task_with_dry_run(&app_handle, &id, dry_run).await
}

/// Fire enabled `event` tasks whose `event_pattern` matches `event` (or `*`),
/// optionally restricted to one project dir. Firing uses the normal trigger
/// path with the bounded payload appended to the prompt, respects `dry_run`,
/// records history/outcomes, and never emits further event triggers.
#[tauri::command]
pub async fn scheduled_tasks_fire_event(
    app_handle: AppHandle,
    event: String,
    payload: Option<String>,
    dir: Option<String>,
) -> Result<Vec<ScheduledTask>, String> {
    let event = event.trim().to_string();
    if event.is_empty() {
        return Err("Event name cannot be empty.".to_string());
    }
    let resolved_dir = dir.as_deref().map(|d| resolve_project_dir(&app_handle, d));
    let tasks = {
        let conn = db_conn(&app_handle)?;
        list_tasks_in_conn(&conn, resolved_dir.as_deref())?
    };
    let matched = select_event_tasks(&tasks, &event, resolved_dir.as_deref());
    let mut fired = Vec::new();
    let mut first_error: Option<String> = None;
    for task in matched {
        let Some(permit) = AUTOMATION_RUN_LIMITER.try_acquire() else {
            tracing::warn!(
                "event scheduled task {} skipped: concurrency cap reached",
                task.id
            );
            let _ = record_outcome_best_effort(
                &app_handle,
                &task,
                chrono::Utc::now().timestamp_millis(),
                false,
            );
            continue;
        };
        let result = trigger_task_with_overrides_ext(
            &app_handle,
            task,
            None,
            None,
            "event",
            None,
            payload.clone(),
        )
        .await;
        drop(permit);
        match result {
            Ok(updated) => fired.push(updated),
            Err(e) => {
                tracing::warn!("event scheduled task trigger failed: {}", e);
                if first_error.is_none() {
                    first_error = Some(e);
                }
            }
        }
    }
    if fired.is_empty() {
        if let Some(err) = first_error {
            return Err(err);
        }
    }
    Ok(fired)
}

/// Fire the enabled `webhook` task matching `token`, appending the bounded
/// payload to its prompt. Errors never leak the token.
#[tauri::command]
pub async fn scheduled_tasks_webhook(
    app_handle: AppHandle,
    token: String,
    payload: Option<String>,
) -> Result<ScheduledTask, String> {
    let tasks = {
        let conn = db_conn(&app_handle)?;
        list_tasks_in_conn(&conn, None)?
    };
    let task = select_webhook_task(&tasks, &token)?;
    let Some(permit) = AUTOMATION_RUN_LIMITER.try_acquire() else {
        let now_ms = chrono::Utc::now().timestamp_millis();
        if let Ok(conn) = db_conn(&app_handle) {
            if let Ok(updated) = record_skipped_in_conn(&conn, &task, now_ms) {
                publish_updated(&updated);
                return Ok(updated);
            }
        }
        return Err("Automation concurrency limit reached.".to_string());
    };
    let result =
        trigger_task_with_overrides_ext(&app_handle, task, None, None, "webhook", None, payload)
            .await;
    drop(permit);
    result
}

/// Trigger history newest-first (optionally for one task), bounded to 200 rows.
#[tauri::command]
pub async fn scheduled_tasks_history(
    app_handle: AppHandle,
    task_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<ScheduledTaskRun>, String> {
    let conn = db_conn(&app_handle)?;
    list_task_runs_in_conn(&conn, task_id.as_deref(), limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next_run(
        trigger: &str,
        interval_minutes: u32,
        daily_time: Option<&str>,
        trigger_at_ms: Option<i64>,
        expires_at_ms: Option<i64>,
        enabled: bool,
        now_ms: i64,
    ) -> Option<i64> {
        compute_next_run_at_ms(
            trigger,
            interval_minutes,
            daily_time,
            trigger_at_ms,
            expires_at_ms,
            enabled,
            now_ms,
        )
    }

    #[test]
    fn compute_next_run_interval_and_disabled() {
        let now = 1_700_000_000_000i64;
        assert_eq!(
            next_run("interval", 15, None, None, None, true, now),
            Some(now + 15 * 60_000)
        );
        assert_eq!(
            next_run("every", 15, None, None, None, true, now),
            Some(now + 15 * 60_000)
        );
        assert_eq!(
            next_run("interval", 0, None, None, None, true, now),
            Some(now + 60_000)
        );
        assert_eq!(next_run("interval", 15, None, None, None, false, now), None);
        assert_eq!(next_run("on_chat", 15, None, None, None, true, now), None);
        assert_eq!(next_run("manual", 15, None, None, None, true, now), None);
    }

    #[test]
    fn compute_next_run_at_one_shot_and_expiry_cap() {
        let now = 1_700_000_000_000i64;
        // Future one-shot schedules at its instant; a past instant stays due
        // so the next tick fires it immediately (recorded late if stale).
        assert_eq!(
            next_run("at", 60, None, Some(now + 3_600_000), None, true, now),
            Some(now + 3_600_000)
        );
        assert_eq!(
            next_run("at", 60, None, Some(now - 3_600_000), None, true, now),
            Some(now - 3_600_000)
        );
        assert_eq!(next_run("at", 60, None, None, None, true, now), None);
        assert_eq!(
            next_run("at", 60, None, Some(now + 3_600_000), None, false, now),
            None
        );
        // A run at/after the expiry deadline collapses to unscheduled; the
        // sweep settles the task expired instead of firing it.
        assert_eq!(
            next_run("interval", 15, None, None, Some(now + 60_000), true, now),
            None
        );
        assert_eq!(
            next_run("interval", 15, None, None, Some(now - 1), true, now),
            None
        );
        assert!(is_expired_at(Some(now), now));
        assert!(!is_expired_at(Some(now + 1), now));
        assert!(!is_expired_at(None, now));
    }

    #[test]
    fn compute_next_run_daily_parses_hhmm() {
        let now = 1_700_000_000_000i64;
        let next = next_run("daily", 60, Some("09:30"), None, None, true, now).unwrap();
        assert!(next > now);
        assert!(next - now <= 86_400_000);
        assert_eq!(normalize_daily_time(Some("9:5")), None);
        assert_eq!(
            normalize_daily_time(Some("9:05")),
            Some("09:05".to_string())
        );
    }

    #[test]
    fn matches_chat_prompt_skips_slash_and_matches_patterns() {
        assert!(!matches_chat_prompt(None, "/schedule every 10m test"));
        assert!(!matches_chat_prompt(None, "   "));
        assert!(matches_chat_prompt(None, "fix auth login bug"));
        assert!(matches_chat_prompt(
            Some("auth|oauth"),
            "Fix Auth token refresh"
        ));
        assert!(!matches_chat_prompt(
            Some("auth|oauth"),
            "refactor css button"
        ));
    }

    #[test]
    fn roundtrip_sqlite_crud_in_memory() {
        let conn = Connection::open_in_memory().unwrap();
        let created = upsert_task_in_conn(
            &conn,
            CreateScheduledTaskInput {
                id: None,
                dir: "/tmp/proj".to_string(),
                name: Some("Lint watch".to_string()),
                prompt: "Run npm run lint".to_string(),
                trigger: Some("on_chat".to_string()),
                interval_minutes: Some(30),
                daily_time: None,
                chat_pattern: Some("css|ui".to_string()),
                enabled: Some(true),
                worktree: Some(false),
                provider: None,
                model: None,
                workflow_json: Some(
                    "{\"nodes\":[{\"id\":\"n1\",\"label\":\"Trigger\"}]}".to_string(),
                ),
                agent: None,
                bot_id: None,
                room_id: None,
            },
            1000,
        )
        .unwrap();
        assert_eq!(created.trigger, "on_chat");
        assert_eq!(created.trigger_kind, "on_chat");
        assert_eq!(created.chat_pattern.as_deref(), Some("css|ui"));
        assert_eq!(created.next_run_at_ms, None);

        let list = list_tasks_in_conn(&conn, Some("/tmp/proj")).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, created.id);
    }

    #[test]
    fn normalize_agent_maps_aliases_and_falls_back() {
        assert_eq!(normalize_agent(Some("PR")), "pr-review");
        assert_eq!(normalize_agent(Some("bug-hunter")), "bug-hunter");
        assert_eq!(normalize_agent(Some("code_review")), "code-review");
        assert_eq!(normalize_agent(Some("dragon")), "haru");
        assert_eq!(normalize_agent(None), "haru");
    }

    #[test]
    fn agent_prompt_prefix_only_for_specialists() {
        assert!(agent_prompt_prefix("haru").is_none());
        let reviewer = agent_prompt_prefix("pr-review").expect("reviewer prompt");
        assert!(reviewer.contains("pr-review"));
        assert!(reviewer.contains("APPROVE"));
        let hunter = agent_prompt_prefix("bug").expect("hunter prompt");
        assert!(hunter.contains("bug-hunter"));
        assert!(hunter.contains("regression test"));
    }

    #[test]
    fn roundtrip_persists_agent() {
        let conn = Connection::open_in_memory().unwrap();
        let created = upsert_task_in_conn(
            &conn,
            CreateScheduledTaskInput {
                id: None,
                dir: "/tmp/proj".to_string(),
                name: None,
                prompt: "Review the diff".to_string(),
                trigger: Some("manual".to_string()),
                interval_minutes: None,
                daily_time: None,
                chat_pattern: None,
                enabled: Some(true),
                worktree: None,
                provider: None,
                model: None,
                workflow_json: None,
                agent: Some("pr-review".to_string()),
                bot_id: None,
                room_id: None,
            },
            1000,
        )
        .unwrap();
        assert_eq!(created.agent, "pr-review");
        let list = list_tasks_in_conn(&conn, Some("/tmp/proj")).unwrap();
        assert_eq!(list[0].agent, "pr-review");
    }

    fn automation_input(trigger_kind: &str) -> UpsertScheduledTaskInput {
        UpsertScheduledTaskInput {
            id: None,
            dir: "/tmp/proj".to_string(),
            name: None,
            prompt: "Run the thing".to_string(),
            trigger: None,
            trigger_kind: Some(trigger_kind.to_string()),
            trigger_at_ms: None,
            interval_minutes: Some(15),
            daily_time: None,
            chat_pattern: None,
            expires_at_ms: None,
            timeout_ms: None,
            enabled: Some(true),
            worktree: None,
            provider: None,
            model: None,
            workflow_json: None,
            agent: None,
            bot_id: None,
            room_id: None,
            cron_expr: None,
            timezone: None,
            missed_run_policy: None,
            dry_run: None,
            event_pattern: None,
            webhook_token: None,
        }
    }

    #[test]
    fn normalize_trigger_and_kind_map_aleph_and_legacy_aliases() {
        assert_eq!(normalize_trigger(Some("every")), "interval");
        assert_eq!(normalize_trigger(Some(" EVERY ")), "interval");
        assert_eq!(normalize_trigger(Some("interval")), "interval");
        assert_eq!(normalize_trigger(Some("at")), "at");
        assert_eq!(normalize_trigger(Some("one-shot")), "at");
        assert_eq!(normalize_trigger(Some("daily")), "daily");
        assert_eq!(normalize_trigger(Some("once")), "manual");
        assert_eq!(normalize_trigger(Some("on-chat")), "on_chat");
        assert_eq!(normalize_trigger(None), "interval");
        assert_eq!(normalize_trigger_kind(Some("every")), "every");
        assert_eq!(normalize_trigger_kind(Some("interval")), "every");
        assert_eq!(normalize_trigger_kind(Some("at")), "at");
        assert_eq!(normalize_trigger_kind(Some("daily")), "daily");
        assert_eq!(normalize_trigger_kind(Some("manual")), "manual");
        assert_eq!(normalize_trigger(Some("cron")), "cron");
        assert_eq!(normalize_trigger(Some("cron_expr")), "cron");
        assert_eq!(normalize_trigger_kind(Some("cron")), "cron");
        assert_eq!(normalize_trigger(Some("event")), "event");
        assert_eq!(normalize_trigger_kind(Some("on-event")), "event");
        assert_eq!(normalize_trigger(Some("webhook")), "webhook");
        assert_eq!(normalize_trigger_kind(Some("web_hook")), "webhook");
        assert_eq!(normalize_task_status(None, true), "active");
        assert_eq!(normalize_task_status(None, false), "paused");
        assert_eq!(normalize_task_status(Some("done"), false), "done");
        assert_eq!(normalize_task_status(Some("active"), false), "paused");
    }

    #[test]
    fn legacy_rows_gain_derived_trigger_and_status() {
        // Simulate a pre-automation global.db: old column set, nullable
        // trigger_kind, one enabled row, one disabled row, one `every` row.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute(
            "CREATE TABLE scheduled_tasks (
               id TEXT PRIMARY KEY, dir TEXT NOT NULL, name TEXT NOT NULL,
               prompt TEXT NOT NULL, trigger_kind TEXT,
               interval_minutes INTEGER NOT NULL DEFAULT 60, daily_time TEXT,
               chat_pattern TEXT, enabled INTEGER NOT NULL DEFAULT 1,
               worktree INTEGER NOT NULL DEFAULT 0, provider TEXT, model TEXT,
               created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL,
               next_run_at_ms INTEGER, last_run_at_ms INTEGER, last_status TEXT,
               last_session_id TEXT, run_count INTEGER NOT NULL DEFAULT 0,
               workflow_json TEXT, agent TEXT
             )",
            [],
        )
        .unwrap();
        for (id, trigger, enabled) in [
            ("old-1", "interval", 1),
            ("old-2", "daily", 0),
            ("old-3", "every", 1),
            ("old-4", "", 0),
        ] {
            conn.execute(
                "INSERT INTO scheduled_tasks
                   (id, dir, name, prompt, trigger_kind, interval_minutes, enabled,
                    created_at_ms, updated_at_ms)
                 VALUES (?1, '/tmp/proj', 'Legacy', 'Do it', ?2, 30, ?3, 1000, 1000)",
                params![id, trigger, enabled],
            )
            .unwrap();
        }
        let list = list_tasks_in_conn(&conn, Some("/tmp/proj")).unwrap();
        assert_eq!(list.len(), 4);
        let by_id = |id: &str| list.iter().find(|t| t.id == id).unwrap().clone();
        assert_eq!(by_id("old-1").trigger, "interval");
        assert_eq!(by_id("old-1").trigger_kind, "every");
        assert_eq!(by_id("old-1").status, "active");
        assert_eq!(by_id("old-1").last_outcome, None);
        assert_eq!(by_id("old-1").bot_id, None);
        assert_eq!(by_id("old-2").trigger, "daily");
        assert_eq!(by_id("old-2").status, "paused");
        assert_eq!(by_id("old-2").enabled, false);
        // Aleph spelling stored by a newer writer reads back canonical.
        assert_eq!(by_id("old-3").trigger, "interval");
        // Empty trigger kind is backfilled to the legacy default.
        assert_eq!(by_id("old-4").trigger, "interval");
        assert_eq!(by_id("old-4").status, "paused");
    }

    #[test]
    fn upsert_every_and_at_persist_next_run_and_bounds() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let every = upsert_automation_task_in_conn(&conn, automation_input("every"), now).unwrap();
        assert_eq!(every.trigger, "interval");
        assert_eq!(every.next_run_at_ms, Some(now + 15 * 60_000));
        assert_eq!(every.status, "active");

        let mut at_input = automation_input("at");
        at_input.trigger_at_ms = Some(now + 3_600_000);
        at_input.expires_at_ms = Some(now + 7_200_000);
        at_input.timeout_ms = Some(60_000);
        let at = upsert_automation_task_in_conn(&conn, at_input, now).unwrap();
        assert_eq!(at.trigger, "at");
        assert_eq!(at.trigger_at_ms, Some(now + 3_600_000));
        assert_eq!(at.expires_at_ms, Some(now + 7_200_000));
        assert_eq!(at.timeout_ms, Some(60_000));
        assert_eq!(at.next_run_at_ms, Some(now + 3_600_000));

        // Editing without the bounds preserves them (and the one-shot time).
        let mut edit = automation_input("at");
        edit.id = Some(at.id.clone());
        edit.prompt = "Run the other thing".to_string();
        let edited = upsert_automation_task_in_conn(&conn, edit, now + 1_000).unwrap();
        assert_eq!(edited.trigger_at_ms, Some(now + 3_600_000));
        assert_eq!(edited.expires_at_ms, Some(now + 7_200_000));
        assert_eq!(edited.next_run_at_ms, Some(now + 3_600_000));
    }

    #[test]
    fn expiry_sweep_settles_done_with_expired_outcome() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let mut input = automation_input("every");
        input.expires_at_ms = Some(now + 60_000);
        // Next interval run lands past the deadline, so nothing is due.
        let task = upsert_automation_task_in_conn(&conn, input, now).unwrap();
        assert_eq!(task.next_run_at_ms, None);
        assert_eq!(task.status, "active");

        let settled = settle_expired_tasks_in_conn(&conn, now + 61_000).unwrap();
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].id, task.id);
        assert_eq!(settled[0].status, "done");
        assert_eq!(settled[0].enabled, false);
        assert_eq!(settled[0].next_run_at_ms, None);
        assert_eq!(settled[0].last_outcome.as_deref(), Some("expired"));
        assert_eq!(settled[0].last_status.as_deref(), Some("expired"));

        // Idempotent: a second sweep finds nothing left to settle.
        assert!(settle_expired_tasks_in_conn(&conn, now + 62_000)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn fire_outcome_late_vs_fired_and_at_settles_done() {
        assert_eq!(
            classify_fire_outcome(Some(1_000), 1_000 + 6 * 60_000),
            "late"
        );
        assert_eq!(
            classify_fire_outcome(Some(1_000), 1_000 + 4 * 60_000),
            "fired"
        );
        assert_eq!(classify_fire_outcome(None, 1_000), "fired");

        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let task = upsert_automation_task_in_conn(&conn, automation_input("every"), now).unwrap();
        // Fire 6 minutes after the due instant: late, rescheduled, still active.
        let fired_at = now + 15 * 60_000 + 6 * 60_000;
        let after =
            apply_fire_outcome_in_conn(&conn, &task, "sess-1", "running", fired_at).unwrap();
        assert_eq!(after.last_outcome.as_deref(), Some("late"));
        assert_eq!(after.last_status.as_deref(), Some("running"));
        assert_eq!(after.last_run_at_ms, Some(fired_at));
        assert_eq!(after.run_count, 1);
        assert_eq!(after.status, "active");
        assert_eq!(after.next_run_at_ms, Some(fired_at + 15 * 60_000));

        let mut at_input = automation_input("at");
        at_input.trigger_at_ms = Some(now + 3_600_000);
        let at = upsert_automation_task_in_conn(&conn, at_input, now).unwrap();
        let at_after =
            apply_fire_outcome_in_conn(&conn, &at, "sess-2", "running", now + 3_600_000).unwrap();
        assert_eq!(at_after.last_outcome.as_deref(), Some("fired"));
        assert_eq!(at_after.status, "done");
        assert_eq!(at_after.enabled, false);
        assert_eq!(at_after.next_run_at_ms, None);
        assert_eq!(at_after.run_count, 1);
    }

    #[test]
    fn failed_and_skipped_outcomes_keep_legacy_columns_in_sync() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let task = upsert_automation_task_in_conn(&conn, automation_input("every"), now).unwrap();

        let failed_at = now + 15 * 60_000;
        let failed = record_start_failure_in_conn(&conn, &task, failed_at).unwrap();
        assert_eq!(failed.last_outcome.as_deref(), Some("failed"));
        assert_eq!(failed.last_status.as_deref(), Some("failed"));
        assert_eq!(failed.last_run_at_ms, Some(failed_at));
        assert_eq!(failed.run_count, 0);
        assert_eq!(failed.next_run_at_ms, Some(failed_at + 15 * 60_000));

        // A disabled task suppressed at fire time records `skipped`.
        let mut disabled_input = automation_input("every");
        disabled_input.enabled = Some(false);
        let disabled = upsert_automation_task_in_conn(&conn, disabled_input, now).unwrap();
        assert_eq!(disabled.status, "paused");
        let skipped = record_skipped_in_conn(&conn, &disabled, now + 1_000).unwrap();
        assert_eq!(skipped.last_outcome.as_deref(), Some("skipped"));
        assert_eq!(skipped.status, "paused");
        assert_eq!(skipped.next_run_at_ms, None);
    }

    #[test]
    fn leader_lease_exclusivity_renewal_and_takeover() {
        let conn = Connection::open_in_memory().unwrap();
        let ttl = 90_000i64;
        let now = 1_700_000_000_000i64;
        assert!(try_acquire_automation_lease(&conn, "leader-a", now, ttl).unwrap());
        // A second acquirer is blocked while the lease is live.
        assert!(!try_acquire_automation_lease(&conn, "leader-b", now + 1_000, ttl).unwrap());
        // Renewal extends only for the owner id.
        assert!(!renew_automation_lease(&conn, "leader-b", now + 2_000, ttl).unwrap());
        assert!(renew_automation_lease(&conn, "leader-a", now + 2_000, ttl).unwrap());
        assert!(!try_acquire_automation_lease(&conn, "leader-b", now + 3_000, ttl).unwrap());
        // After the renewed expiry passes, takeover succeeds.
        let after = now + 2_000 + ttl + 1;
        assert!(try_acquire_automation_lease(&conn, "leader-b", after, ttl).unwrap());
        // The superseded leader can neither renew nor release the new row.
        assert!(!renew_automation_lease(&conn, "leader-a", after + 1, ttl).unwrap());
        assert!(!release_automation_lease(&conn, "leader-a").unwrap());
        assert!(release_automation_lease(&conn, "leader-b").unwrap());
        assert!(try_acquire_automation_lease(&conn, "leader-c", after + 2, ttl).unwrap());
    }

    #[test]
    fn roundtrip_persists_bot_id_across_create_upsert_and_list() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;

        let created = upsert_task_in_conn(
            &conn,
            CreateScheduledTaskInput {
                id: None,
                dir: "/tmp/proj".to_string(),
                name: Some("Crew sweep".to_string()),
                prompt: "Inspect the queue".to_string(),
                trigger: Some("every".to_string()),
                interval_minutes: Some(30),
                daily_time: None,
                chat_pattern: None,
                enabled: Some(true),
                worktree: None,
                provider: None,
                model: None,
                workflow_json: None,
                agent: None,
                bot_id: Some("  bot-scout  ".to_string()),
                room_id: None,
            },
            now,
        )
        .unwrap();
        assert_eq!(created.bot_id.as_deref(), Some("bot-scout"));
        assert_eq!(created.trigger, "interval");
        assert_eq!(created.trigger_kind, "every");

        let listed = list_tasks_in_conn(&conn, Some("/tmp/proj")).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].bot_id.as_deref(), Some("bot-scout"));

        // Editing without a bot_id preserves the stored binding.
        let mut edit = automation_input("every");
        edit.id = Some(created.id.clone());
        edit.prompt = "Inspect the queue again".to_string();
        let edited = upsert_automation_task_in_conn(&conn, edit, now + 1_000).unwrap();
        assert_eq!(edited.bot_id.as_deref(), Some("bot-scout"));

        // The automation path can bind (or rebind) a Crew member.
        let mut rebound = automation_input("daily");
        rebound.id = Some(created.id.clone());
        rebound.daily_time = Some("08:15".to_string());
        rebound.bot_id = Some("Crew-Reviewer".to_string());
        let updated = upsert_automation_task_in_conn(&conn, rebound, now + 2_000).unwrap();
        assert_eq!(updated.bot_id.as_deref(), Some("Crew-Reviewer"));
        assert_eq!(updated.trigger_kind, "daily");

        let mut auto = automation_input("at");
        auto.trigger_at_ms = Some(now + 3_600_000);
        auto.bot_id = Some("bot-ops".to_string());
        let auto_task = upsert_automation_task_in_conn(&conn, auto, now + 3_000).unwrap();
        assert_eq!(auto_task.bot_id.as_deref(), Some("bot-ops"));
        assert_eq!(auto_task.trigger_kind, "at");

        let all = list_tasks_in_conn(&conn, Some("/tmp/proj")).unwrap();
        assert_eq!(all.len(), 2);
        assert!(all
            .iter()
            .any(|t| t.bot_id.as_deref() == Some("Crew-Reviewer")));
        assert!(all.iter().any(|t| t.bot_id.as_deref() == Some("bot-ops")));
    }

    #[test]
    fn resolve_run_route_routes_only_non_empty_bot_ids() {
        assert_eq!(
            resolve_run_route(Some(" bot-1 ")),
            ScheduledRunRoute::Bot("bot-1".to_string())
        );
        assert_eq!(
            resolve_run_route(Some("Scout")),
            ScheduledRunRoute::Bot("Scout".to_string())
        );
        assert_eq!(resolve_run_route(None), ScheduledRunRoute::Harness);
        assert_eq!(resolve_run_route(Some("   ")), ScheduledRunRoute::Harness);
    }

    #[test]
    fn run_limiter_caps_at_max_and_releases_on_drop() {
        let limiter = RunLimiter::new(4);
        let mut permits = Vec::new();
        for _ in 0..4 {
            permits.push(limiter.try_acquire().expect("permit below cap"));
        }
        assert_eq!(limiter.running(), 4);
        assert!(limiter.try_acquire().is_none());
        drop(permits.pop().unwrap());
        assert_eq!(limiter.running(), 3);
        let _permit = limiter.try_acquire().expect("permit after release");
        assert_eq!(limiter.running(), 4);
    }

    #[test]
    fn cron_parser_handles_lists_ranges_steps_and_weekdays() {
        let schedule = parse_cron_expr("*/15 9-17 * * 1-5").unwrap();
        assert_eq!(schedule.minutes, vec![0, 15, 30, 45]);
        assert_eq!(schedule.hours, vec![9, 10, 11, 12, 13, 14, 15, 16, 17]);
        assert_eq!(schedule.days_of_week, vec![1, 2, 3, 4, 5]);
        // Weekday 7 maps onto Sunday (0), lists/ranges mix.
        let sunday = parse_cron_expr("0 0 * * 7").unwrap();
        assert_eq!(sunday.days_of_week, vec![0]);
        let mixed = parse_cron_expr("5,10-12,30/10 * * * 0,6-7").unwrap();
        assert_eq!(mixed.minutes, vec![5, 10, 11, 12, 30, 40, 50]);
        assert_eq!(mixed.days_of_week, vec![0, 6]);

        assert!(parse_cron_expr("0 0 * *").is_err());
        assert!(parse_cron_expr("60 * * * *").is_err());
        assert!(parse_cron_expr("* 24 * * *").is_err());
        assert!(parse_cron_expr("* * 0 * *").is_err());
        assert!(parse_cron_expr("* * * 13 *").is_err());
        assert!(parse_cron_expr("* * * * 8").is_err());
        assert!(parse_cron_expr("*/0 * * * *").is_err());
        assert!(parse_cron_expr("10-5 * * * *").is_err());
    }

    #[test]
    fn cron_matcher_dom_dow_semantics() {
        // 2026-12-16 is a Wednesday (weekday 3).
        let wed = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let both_restricted = parse_cron_expr("0 9 16 * 1").unwrap();
        assert!(both_restricted.matches_date(wed)); // dom matches
        let mon = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        assert!(both_restricted.matches_date(mon)); // dow matches
        let tue = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        assert!(!both_restricted.matches_date(tue));
        // With one wildcard both restricted fields must match (AND).
        let dom_only = parse_cron_expr("0 9 16 * *").unwrap();
        assert!(dom_only.matches_date(wed));
        assert!(!dom_only.matches_date(mon));
        let dow_only = parse_cron_expr("0 9 * * 3").unwrap();
        assert!(dow_only.matches_date(wed));
        assert!(!dow_only.matches_date(mon));
    }

    #[test]
    fn cron_next_run_respects_timezone_and_fixed_offset() {
        // 2026-12-16T10:07:30Z.
        let after = Utc
            .with_ymd_and_hms(2026, 12, 16, 10, 7, 30)
            .single()
            .unwrap()
            .timestamp_millis();
        let next_utc = compute_next_cron_run_ms("*/15 * * * *", Some("utc"), after).unwrap();
        assert_eq!(
            Utc.timestamp_millis_opt(next_utc).single().unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 16, 10, 15, 0)
                .single()
                .unwrap()
        );
        // +02:00 local 12:07:30 -> next quarter hour is 12:15 local = 10:15Z.
        let next_plus2 = compute_next_cron_run_ms("*/15 * * * *", Some("+02:00"), after).unwrap();
        assert_eq!(next_plus2, next_utc);
        // -05:30 local 04:37:30 -> next 04:45 local = 10:15Z.
        let next_minus530 =
            compute_next_cron_run_ms("*/15 * * * *", Some("-05:30"), after).unwrap();
        assert_eq!(next_minus530, next_utc);
        // 09:00 in +02:00 is 07:00Z.
        let nine_plus2 = compute_next_cron_run_ms("0 9 * * *", Some("+02:00"), after).unwrap();
        assert_eq!(
            Utc.timestamp_millis_opt(nine_plus2).single().unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 17, 7, 0, 0)
                .single()
                .unwrap()
        );
        // Strictly after: an exact slot rolls to the next one.
        let exact = Utc
            .with_ymd_and_hms(2026, 12, 16, 10, 15, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        let rolled = compute_next_cron_run_ms("*/15 * * * *", Some("utc"), exact).unwrap();
        assert_eq!(rolled, exact + 15 * 60_000);
        assert!(cron_matches("*/15 * * * *", Some("utc"), exact).unwrap());
        assert!(cron_matches("*/15 * * * *", Some("utc"), exact + 1).unwrap());
        assert!(!cron_matches("*/15 * * * *", Some("utc"), exact + 60_000).unwrap());
    }

    #[test]
    fn timezone_validation_accepts_local_utc_fixed_and_rejects_names() {
        assert_eq!(parse_timezone(None).unwrap(), ParsedTimezone::Local);
        assert_eq!(
            parse_timezone(Some("LOCAL")).unwrap(),
            ParsedTimezone::Local
        );
        assert_eq!(parse_timezone(Some("utc")).unwrap(), ParsedTimezone::Utc);
        assert_eq!(
            parse_timezone(Some("+02:00")).unwrap(),
            ParsedTimezone::Fixed(2 * 3600)
        );
        assert_eq!(
            parse_timezone(Some("-05:30")).unwrap(),
            ParsedTimezone::Fixed(-(5 * 3600 + 30 * 60))
        );
        assert_eq!(
            normalize_timezone(Some("+02")).unwrap().as_deref(),
            Some("+02:00")
        );
        assert!(parse_timezone(Some("America/New_York")).is_err());
        assert!(parse_timezone(Some("+25:00")).is_err());
        assert!(parse_timezone(Some("+02:60")).is_err());
        assert!(normalize_timezone(Some("Europe/Berlin")).is_err());
        assert!(compute_next_cron_run_ms("0 9 * * *", Some("Mars/Phobos"), 0).is_err());
    }

    #[test]
    fn missed_run_policy_skip_vs_catch_up() {
        let due = 1_700_000_000_000i64;
        // Within grace window: always fires.
        assert_eq!(
            decide_missed_run_policy("cron", "skip", Some(due), due + 30_000),
            MissedRunDecision::Fire
        );
        // Overdue past threshold: skip vs catch_up.
        assert_eq!(
            decide_missed_run_policy("cron", "skip", Some(due), due + 10 * 60_000),
            MissedRunDecision::Skip
        );
        assert_eq!(
            decide_missed_run_policy("cron", "catch_up", Some(due), due + 10 * 60_000),
            MissedRunDecision::Fire
        );
        // One-shot `at` never silently skips.
        assert_eq!(
            decide_missed_run_policy("at", "skip", Some(due), due + 10 * 60_000),
            MissedRunDecision::Fire
        );

        let conn = Connection::open_in_memory().unwrap();
        // 2026-12-16T10:07:30Z, hourly cron at minute 0.
        let now = Utc
            .with_ymd_and_hms(2026, 12, 16, 10, 7, 30)
            .single()
            .unwrap()
            .timestamp_millis();
        let mut skip_input = automation_input("cron");
        skip_input.cron_expr = Some("0 * * * *".to_string());
        skip_input.timezone = Some("utc".to_string());
        skip_input.missed_run_policy = Some("skip".to_string());
        let skip_task = upsert_automation_task_in_conn(&conn, skip_input, now).unwrap();
        let due_at = skip_task.next_run_at_ms.unwrap();
        assert_eq!(due_at, now + 52 * 60_000 + 30_000);
        // Pretend the app was offline and the slot is now 2h past due.
        let late_now = due_at + 2 * 3600_000;
        assert_eq!(
            decide_missed_run_policy(
                &skip_task.trigger,
                &skip_task.missed_run_policy,
                skip_task.next_run_at_ms,
                late_now
            ),
            MissedRunDecision::Skip
        );
        let skipped = record_missed_skip_in_conn(&conn, &skip_task, late_now).unwrap();
        assert_eq!(skipped.last_outcome.as_deref(), Some("skipped"));
        assert_eq!(skipped.run_count, 0);
        let expected_next = compute_next_cron_run_ms("0 * * * *", Some("utc"), late_now).unwrap();
        assert_eq!(skipped.next_run_at_ms, Some(expected_next));
        assert!(expected_next > late_now);
        let history = list_task_runs_in_conn(&conn, Some(&skip_task.id), None).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].outcome, "skipped");
        assert!(history[0].detail.as_deref().unwrap().contains("Missed"));

        // catch_up fires once and is classified `late` by the normal path.
        let mut catch_input = automation_input("cron");
        catch_input.cron_expr = Some("0 * * * *".to_string());
        catch_input.timezone = Some("utc".to_string());
        catch_input.missed_run_policy = Some("catch_up".to_string());
        let catch_task = upsert_automation_task_in_conn(&conn, catch_input, now).unwrap();
        assert_eq!(
            decide_missed_run_policy(
                &catch_task.trigger,
                &catch_task.missed_run_policy,
                catch_task.next_run_at_ms,
                late_now
            ),
            MissedRunDecision::Fire
        );
        let fired =
            apply_fire_outcome_in_conn(&conn, &catch_task, "sess-late", "running", late_now)
                .unwrap();
        assert_eq!(fired.last_outcome.as_deref(), Some("late"));
        assert_eq!(fired.run_count, 1);
        let expected_next = compute_next_cron_run_ms("0 * * * *", Some("utc"), late_now).unwrap();
        assert_eq!(fired.next_run_at_ms, Some(expected_next));
    }

    #[test]
    fn dry_run_records_outcome_history_and_does_not_increment_run_count() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let mut input = automation_input("every");
        input.dry_run = Some(true);
        let task = upsert_automation_task_in_conn(&conn, input, now).unwrap();
        assert!(task.dry_run);
        let fire_at = task.next_run_at_ms.unwrap();
        let after =
            apply_dry_run_with_reason_in_conn(&conn, &task, fire_at, Some("schedule")).unwrap();
        assert_eq!(after.last_outcome.as_deref(), Some("dry_run"));
        assert_eq!(after.last_status.as_deref(), Some("dry_run"));
        assert_eq!(after.last_session_id, None);
        assert_eq!(after.run_count, 0);
        assert_eq!(after.last_run_at_ms, Some(fire_at));
        assert_eq!(after.next_run_at_ms, Some(fire_at + 15 * 60_000));
        let history = list_task_runs_in_conn(&conn, Some(&task.id), None).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].outcome, "dry_run");
        assert!(history[0].dry_run);
        assert_eq!(history[0].session_id, None);
        assert!(history[0].detail.as_deref().unwrap().contains("Dry run"));

        // One-shot dry run still settles done.
        let mut at_input = automation_input("at");
        at_input.trigger_at_ms = Some(now + 60_000);
        at_input.dry_run = Some(true);
        let at_task = upsert_automation_task_in_conn(&conn, at_input, now).unwrap();
        let at_after = apply_dry_run_in_conn(&conn, &at_task, now + 60_000).unwrap();
        assert_eq!(at_after.status, "done");
        assert_eq!(at_after.enabled, false);
        assert_eq!(at_after.next_run_at_ms, None);
        assert_eq!(at_after.last_outcome.as_deref(), Some("dry_run"));
        assert_eq!(at_after.run_count, 0);
    }

    #[test]
    fn event_and_webhook_routing_helpers() {
        assert!(matches_event_pattern(Some("*"), "deploy.finished"));
        assert!(matches_event_pattern(None, "deploy.finished"));
        assert!(matches_event_pattern(Some("deploy"), "deploy.finished"));
        assert!(matches_event_pattern(Some("PR|deploy"), "nightly-DEPLOY"));
        assert!(!matches_event_pattern(Some("deploy"), "pr.opened"));
        assert!(!matches_event_pattern(Some("*"), "   "));

        // Payloads are appended only when non-empty and bounded to 8 KiB.
        assert_eq!(append_payload_to_prompt("Run it", None), "Run it");
        assert_eq!(append_payload_to_prompt("Run it", Some("  ")), "Run it");
        let with = append_payload_to_prompt("Run it", Some("{\"ok\":true}"));
        assert!(with.starts_with("Run it\n\nEvent payload:\n"));
        assert!(with.ends_with("{\"ok\":true}"));
        let huge = "x".repeat(MAX_EVENT_PAYLOAD_BYTES + 500);
        let bounded = bound_event_payload(Some(&huge)).unwrap();
        assert_eq!(bounded.len(), MAX_EVENT_PAYLOAD_BYTES);

        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let mut event_input = automation_input("event");
        event_input.event_pattern = Some("deploy".to_string());
        let event_task = upsert_automation_task_in_conn(&conn, event_input, now).unwrap();
        let mut wildcard_input = automation_input("event");
        wildcard_input.event_pattern = None; // defaults to "*"
        wildcard_input.dir = "/tmp/other".to_string();
        let wildcard = upsert_automation_task_in_conn(&conn, wildcard_input, now).unwrap();
        assert_eq!(wildcard.event_pattern.as_deref(), Some("*"));
        let mut disabled_input = automation_input("event");
        disabled_input.event_pattern = Some("*".to_string());
        disabled_input.enabled = Some(false);
        let _disabled = upsert_automation_task_in_conn(&conn, disabled_input, now).unwrap();

        let mut webhook_input = automation_input("webhook");
        webhook_input.webhook_token = Some("tok-abc-123".to_string());
        let webhook = upsert_automation_task_in_conn(&conn, webhook_input, now).unwrap();
        assert_eq!(webhook.webhook_token.as_deref(), Some("tok-abc-123"));

        let tasks = list_tasks_in_conn(&conn, None).unwrap();
        let matched = select_event_tasks(&tasks, "deploy.started", Some("/tmp/proj"));
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].id, event_task.id);
        let all_matched = select_event_tasks(&tasks, "deploy.started", None);
        assert_eq!(all_matched.len(), 2);
        assert!(all_matched.iter().any(|t| t.id == wildcard.id));
        assert!(select_event_tasks(&tasks, "pr.opened", Some("/tmp/proj")).is_empty());

        assert_eq!(
            select_webhook_task(&tasks, "tok-abc-123").unwrap().id,
            webhook.id
        );
        let err = select_webhook_task(&tasks, "wrong-token").unwrap_err();
        assert!(err.contains("No enabled webhook task"));
        assert!(!err.contains("tok-abc-123"));
        let empty_err = select_webhook_task(&tasks, "  ").unwrap_err();
        assert!(empty_err.contains("required"));

        // Disabled webhook task yields a clear disabled error.
        conn.execute(
            "UPDATE scheduled_tasks SET enabled = 0 WHERE id = ?1",
            params![webhook.id],
        )
        .unwrap();
        let tasks = list_tasks_in_conn(&conn, None).unwrap();
        let disabled_err = select_webhook_task(&tasks, "tok-abc-123").unwrap_err();
        assert!(disabled_err.contains("disabled"));
        assert!(!disabled_err.contains("tok-abc-123"));
        // Duplicate token rejected without leaking it.
        let mut dup = automation_input("webhook");
        dup.webhook_token = Some("tok-abc-123".to_string());
        let dup_err = upsert_automation_task_in_conn(&conn, dup, now).unwrap_err();
        assert!(dup_err.contains("already used"));
        assert!(!dup_err.contains("tok-abc-123"));
    }

    #[test]
    fn history_persists_newest_first_and_prunes_per_task() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let task = upsert_automation_task_in_conn(&conn, automation_input("every"), now).unwrap();
        let other = upsert_automation_task_in_conn(&conn, automation_input("every"), now).unwrap();
        for i in 0..3 {
            record_task_run_in_conn(
                &conn,
                &task.id,
                now + i,
                Some(now + i),
                if i == 2 { "dry_run" } else { "fired" },
                Some(&format!("run {i}")),
                Some("sess"),
                i == 2,
                now + i,
            )
            .unwrap();
        }
        let all = list_task_runs_in_conn(&conn, Some(&task.id), None).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].detail.as_deref(), Some("run 2"));
        assert!(all[0].dry_run);
        assert_eq!(all[2].detail.as_deref(), Some("run 0"));
        let limited = list_task_runs_in_conn(&conn, Some(&task.id), Some(2)).unwrap();
        assert_eq!(limited.len(), 2);
        let other_runs = list_task_runs_in_conn(&conn, Some(&other.id), None).unwrap();
        assert!(other_runs.is_empty());

        // Prune retention: inserting MAX + 5 rows keeps the newest MAX.
        for i in 0..(MAX_RUN_HISTORY_PER_TASK + 5) {
            record_task_run_in_conn(
                &conn,
                &other.id,
                now + i as i64,
                Some(now + i as i64),
                "fired",
                Some(&format!("bulk {i}")),
                None,
                false,
                now + i as i64,
            )
            .unwrap();
        }
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM scheduled_task_runs WHERE task_id = ?1",
                params![other.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count as usize, MAX_RUN_HISTORY_PER_TASK);
        let newest = list_task_runs_in_conn(&conn, Some(&other.id), Some(1)).unwrap();
        let expected_newest = format!("bulk {}", MAX_RUN_HISTORY_PER_TASK + 4);
        assert_eq!(newest[0].detail.as_deref(), Some(expected_newest.as_str()));
        // History query limit is bounded to 200.
        let capped = list_task_runs_in_conn(&conn, Some(&other.id), Some(9999)).unwrap();
        assert_eq!(capped.len(), MAX_HISTORY_QUERY_LIMIT);
    }

    #[test]
    fn upsert_persists_and_validates_new_automation_fields() {
        let conn = Connection::open_in_memory().unwrap();
        // 2026-12-16T10:07:30Z.
        let now = Utc
            .with_ymd_and_hms(2026, 12, 16, 10, 7, 30)
            .single()
            .unwrap()
            .timestamp_millis();
        let mut input = automation_input("cron");
        input.cron_expr = Some("30 6 * * 1-5".to_string());
        input.timezone = Some("+02:00".to_string());
        input.missed_run_policy = Some("catch_up".to_string());
        input.dry_run = Some(true);
        let task = upsert_automation_task_in_conn(&conn, input, now).unwrap();
        assert_eq!(task.trigger, "cron");
        assert_eq!(task.trigger_kind, "cron");
        assert_eq!(task.cron_expr.as_deref(), Some("30 6 * * 1-5"));
        assert_eq!(task.timezone.as_deref(), Some("+02:00"));
        assert_eq!(task.missed_run_policy, "catch_up");
        assert!(task.dry_run);
        // 06:30 local (+02:00) = 04:30Z on 2026-12-17.
        let expected = compute_next_cron_run_ms("30 6 * * 1-5", Some("+02:00"), now).unwrap();
        assert_eq!(task.next_run_at_ms, Some(expected));
        assert_eq!(
            Utc.timestamp_millis_opt(expected).single().unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 17, 4, 30, 0)
                .single()
                .unwrap()
        );

        // Edit without new fields preserves them.
        let mut edit = automation_input("cron");
        edit.id = Some(task.id.clone());
        edit.prompt = "Updated prompt".to_string();
        let edited = upsert_automation_task_in_conn(&conn, edit, now).unwrap();
        assert_eq!(edited.cron_expr.as_deref(), Some("30 6 * * 1-5"));
        assert_eq!(edited.timezone.as_deref(), Some("+02:00"));
        assert_eq!(edited.missed_run_policy, "catch_up");
        assert!(edited.dry_run);

        // Validation errors.
        let mut bad_cron = automation_input("cron");
        bad_cron.cron_expr = Some("not a cron".to_string());
        assert!(upsert_automation_task_in_conn(&conn, bad_cron, now).is_err());
        let mut missing_cron = automation_input("cron");
        missing_cron.cron_expr = None;
        assert!(upsert_automation_task_in_conn(&conn, missing_cron, now).is_err());
        let mut impossible = automation_input("cron");
        impossible.cron_expr = Some("0 0 31 2 *".to_string());
        assert!(upsert_automation_task_in_conn(&conn, impossible, now).is_err());
        let mut bad_tz = automation_input("cron");
        bad_tz.cron_expr = Some("0 9 * * *".to_string());
        bad_tz.timezone = Some("America/New_York".to_string());
        assert!(upsert_automation_task_in_conn(&conn, bad_tz, now).is_err());
        let mut bad_policy = automation_input("every");
        bad_policy.missed_run_policy = Some("explode".to_string());
        assert!(upsert_automation_task_in_conn(&conn, bad_policy, now).is_err());
        let mut missing_token = automation_input("webhook");
        missing_token.webhook_token = None;
        assert!(upsert_automation_task_in_conn(&conn, missing_token, now).is_err());

        // Legacy rows gain the additive defaults (skip / dry_run false / nulls).
        let legacy = upsert_automation_task_in_conn(&conn, automation_input("every"), now).unwrap();
        assert_eq!(legacy.missed_run_policy, "skip");
        assert!(!legacy.dry_run);
        assert_eq!(legacy.cron_expr, None);
        assert_eq!(legacy.timezone, None);
        assert_eq!(legacy.event_pattern, None);
        assert_eq!(legacy.webhook_token, None);
    }

    #[test]
    fn a_due_slot_has_one_durable_start_claim() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let task = upsert_automation_task_in_conn(&conn, automation_input("every"), now).unwrap();

        assert!(try_claim_due_in_conn(&conn, &task, now).unwrap());
        // The same slot cannot be claimed twice: the row is now `starting`.
        assert!(!try_claim_due_in_conn(&conn, &task, now).unwrap());
        let claimed = load_by_id(&conn, &task.id).unwrap().unwrap();
        assert_eq!(claimed.last_status.as_deref(), Some("starting"));

        // The normal fire outcome takes over the claim.
        let fired =
            apply_fire_outcome_in_conn(&conn, &claimed, "sess-1", "running", now + 1).unwrap();
        assert_eq!(fired.last_status.as_deref(), Some("running"));
        assert_eq!(fired.run_count, 1);
    }

    #[test]
    fn a_stale_start_claim_settles_interrupted_and_is_not_refired() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let task = upsert_automation_task_in_conn(&conn, automation_input("every"), now).unwrap();
        assert!(try_claim_due_in_conn(&conn, &task, now).unwrap());

        // Fresh claims are left alone.
        assert!(reconcile_stale_start_claims_in_conn(&conn, now + 1_000)
            .unwrap()
            .is_empty());

        let settled_at = now + START_CLAIM_STALE_MS + 1;
        let settled = reconcile_stale_start_claims_in_conn(&conn, settled_at).unwrap();
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].last_status.as_deref(), Some("interrupted"));
        assert_eq!(settled[0].last_outcome.as_deref(), Some("interrupted"));
        assert_ne!(settled[0].next_run_at_ms, task.next_run_at_ms);
        assert!(settled[0]
            .next_run_at_ms
            .is_some_and(|next| next > task.next_run_at_ms.unwrap()));

        // Idempotent: the row is no longer `starting`.
        assert!(reconcile_stale_start_claims_in_conn(&conn, settled_at + 1)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_run_past_its_deadline_settles_timeout_once() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let mut input = automation_input("every");
        input.timeout_ms = Some(60_000);
        let task = upsert_automation_task_in_conn(&conn, input, now).unwrap();
        let fired = apply_fire_outcome_in_conn(&conn, &task, "sess-1", "running", now).unwrap();
        assert_eq!(fired.timeout_at_ms, Some(now + 60_000));

        // Not yet due.
        assert!(settle_timed_out_in_conn(&conn, now + 59_999)
            .unwrap()
            .is_empty());

        let settled = settle_timed_out_in_conn(&conn, now + 60_000).unwrap();
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].0.last_status.as_deref(), Some("timeout"));
        assert_eq!(settled[0].0.last_outcome.as_deref(), Some("timeout"));
        assert_eq!(settled[0].0.last_session_id, None);
        assert_eq!(settled[0].0.timeout_at_ms, None);
        assert_eq!(settled[0].1, "sess-1");

        // Idempotent: nothing is left past its deadline.
        assert!(settle_timed_out_in_conn(&conn, now + 61_000)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn gate_config_persists_and_quiet_slots_advance() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let task = upsert_automation_task_in_conn(&conn, automation_input("every"), now).unwrap();
        let gated =
            set_gate_in_conn(&conn, &task.id, Some("file-hash"), Some("a.txt"), Some(2)).unwrap();
        assert_eq!(gated.watch_gate.as_deref(), Some("file-hash"));
        assert_eq!(gated.watch_target.as_deref(), Some("a.txt"));
        assert_eq!(gated.wake_budget_per_day, 2);

        let outcome = crate::agent::wake_gate::evaluate(
            &crate::agent::wake_gate::GateState {
                kind: "file-hash".to_string(),
                target: "a.txt".to_string(),
                last_value: None,
                wake_day: None,
                wakes_today: 0,
                budget_per_day: 2,
            },
            Ok("v1".to_string()),
            now,
        );
        assert_eq!(
            outcome.decision,
            haru_runtime::wake_gate::GateDecision::Baseline
        );
        persist_gate_outcome_in_conn(&conn, &task.id, &outcome, now).unwrap();
        let reloaded = load_by_id(&conn, &task.id).unwrap().unwrap();
        assert_eq!(reloaded.watch_last_value.as_deref(), Some("v1"));
        assert_eq!(reloaded.wakes_today, 0);

        // A quiet check runs at the due instant, so the next slot moves on.
        let due = reloaded
            .next_run_at_ms
            .expect("interval task has a next run");
        advance_slot_quietly_in_conn(&conn, &reloaded, due).unwrap();
        let advanced = load_by_id(&conn, &task.id).unwrap().unwrap();
        assert!(advanced.next_run_at_ms > reloaded.next_run_at_ms);

        // An unsupported gate is refused and leaves the row alone.
        assert!(set_gate_in_conn(&conn, &task.id, Some("shell"), Some("x"), None).is_err());
        assert_eq!(
            load_by_id(&conn, &task.id)
                .unwrap()
                .unwrap()
                .watch_gate
                .as_deref(),
            Some("file-hash")
        );

        // Re-saving the same gate keeps the observation; a new target resets it.
        set_gate_in_conn(&conn, &task.id, Some("file-hash"), Some("a.txt"), Some(3)).unwrap();
        assert_eq!(
            load_by_id(&conn, &task.id)
                .unwrap()
                .unwrap()
                .watch_last_value
                .as_deref(),
            Some("v1")
        );
        set_gate_in_conn(&conn, &task.id, Some("file-hash"), Some("b.txt"), None).unwrap();
        assert_eq!(
            load_by_id(&conn, &task.id)
                .unwrap()
                .unwrap()
                .watch_last_value,
            None
        );
    }

    fn room_task_input(room_id: &str, bot_id: &str) -> UpsertScheduledTaskInput {
        let mut input = automation_input("every");
        input.room_id = Some(room_id.to_string());
        input.bot_id = Some(bot_id.to_string());
        input
    }

    #[test]
    fn room_routed_fire_links_event_id_and_settles_on_real_session_outcome() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let task =
            upsert_automation_task_in_conn(&conn, room_task_input("room-1", "ember"), now).unwrap();
        let fired =
            apply_fire_outcome_in_conn(&conn, &task, "revt-user-1", "running", now).unwrap();
        assert_eq!(fired.last_session_id.as_deref(), Some("revt-user-1"));
        assert_eq!(fired.last_status.as_deref(), Some("running"));

        let linked = link_room_session_in_conn(&conn, "revt-user-1", "sess-real-1", now + 1)
            .unwrap()
            .expect("active room task links to the real session");
        assert_eq!(linked.last_session_id.as_deref(), Some("sess-real-1"));
        assert_eq!(linked.last_status.as_deref(), Some("running"));

        // The room event id is not a session: it must not settle anything.
        assert!(
            record_session_outcome_in_conn(&conn, "revt-user-1", "completed", now + 2)
                .unwrap()
                .is_none()
        );

        let settled = record_session_outcome_in_conn(&conn, "sess-real-1", "completed", now + 2)
            .unwrap()
            .expect("real session outcome settles the task");
        assert_eq!(settled.last_status.as_deref(), Some("completed"));
        assert_eq!(settled.last_session_id.as_deref(), Some("sess-real-1"));
        assert_eq!(settled.timeout_at_ms, None);

        // A duplicate/late outcome cannot rewrite an already terminal status.
        assert!(
            record_session_outcome_in_conn(&conn, "sess-real-1", "failed", now + 3)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            load_by_id(&conn, &task.id)
                .unwrap()
                .unwrap()
                .last_status
                .as_deref(),
            Some("completed")
        );
    }

    #[test]
    fn room_completion_race_before_link_settles_after_link() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let task =
            upsert_automation_task_in_conn(&conn, room_task_input("room-1", "ember"), now).unwrap();
        let fired =
            apply_fire_outcome_in_conn(&conn, &task, "revt-user-2", "running", now).unwrap();
        assert_eq!(fired.last_status.as_deref(), Some("running"));

        // The bot finishes before the link callback lands: the outcome finds no
        // session id yet.
        assert!(
            record_session_outcome_in_conn(&conn, "sess-real-2", "completed", now + 1)
                .unwrap()
                .is_none()
        );

        // Linking records the real session id, and the room completion fallback
        // still settles the active row instead of leaving it running forever.
        let linked = link_room_session_in_conn(&conn, "revt-user-2", "sess-real-2", now + 2)
            .unwrap()
            .expect("link still applies");
        assert_eq!(linked.last_status.as_deref(), Some("running"));
        let settled = settle_room_reply_in_conn(
            &conn,
            "revt-user-2",
            Some("sess-real-2"),
            "completed",
            now + 3,
        )
        .unwrap()
        .expect("room completion settles the linked run");
        assert_eq!(settled.last_status.as_deref(), Some("completed"));
        assert_eq!(settled.last_session_id.as_deref(), Some("sess-real-2"));
    }

    #[test]
    fn room_reply_failure_before_session_settles_failed_and_clears_event_id() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let task =
            upsert_automation_task_in_conn(&conn, room_task_input("room-1", "ember"), now).unwrap();
        apply_fire_outcome_in_conn(&conn, &task, "revt-user-3", "running", now).unwrap();

        let settled = settle_room_reply_in_conn(&conn, "revt-user-3", None, "failed", now + 1)
            .unwrap()
            .expect("start failure settles the room task");
        assert_eq!(settled.last_status.as_deref(), Some("failed"));
        assert_eq!(settled.last_session_id, None);
        assert_eq!(settled.timeout_at_ms, None);

        // A late link for the failed attempt cannot resurrect the task.
        assert!(
            link_room_session_in_conn(&conn, "revt-user-3", "sess-late", now + 2)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            load_by_id(&conn, &task.id)
                .unwrap()
                .unwrap()
                .last_status
                .as_deref(),
            Some("failed")
        );
    }

    #[test]
    fn stale_room_completion_cannot_hijack_a_newer_fire() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let task =
            upsert_automation_task_in_conn(&conn, room_task_input("room-1", "ember"), now).unwrap();
        apply_fire_outcome_in_conn(&conn, &task, "revt-old", "running", now).unwrap();
        let refired =
            apply_fire_outcome_in_conn(&conn, &task, "revt-new", "running", now + 10).unwrap();
        assert_eq!(refired.last_session_id.as_deref(), Some("revt-new"));
        assert_eq!(refired.run_count, 2);

        // Old link/completion callbacks target the old event/session ids only.
        assert!(
            link_room_session_in_conn(&conn, "revt-old", "sess-old", now + 11)
                .unwrap()
                .is_none()
        );
        assert!(settle_room_reply_in_conn(
            &conn,
            "revt-old",
            Some("sess-old"),
            "completed",
            now + 12
        )
        .unwrap()
        .is_none());
        let current = load_by_id(&conn, &task.id).unwrap().unwrap();
        assert_eq!(current.last_status.as_deref(), Some("running"));
        assert_eq!(current.last_session_id.as_deref(), Some("revt-new"));
    }

    #[test]
    fn room_timeout_aborts_real_session_and_late_completion_cannot_overwrite_it() {
        let conn = Connection::open_in_memory().unwrap();
        let now = 1_700_000_000_000i64;
        let mut input = room_task_input("room-1", "ember");
        input.timeout_ms = Some(60_000);
        let task = upsert_automation_task_in_conn(&conn, input, now).unwrap();
        apply_fire_outcome_in_conn(&conn, &task, "revt-user-4", "running", now).unwrap();
        link_room_session_in_conn(&conn, "revt-user-4", "sess-real-4", now + 1).unwrap();

        let settled = settle_timed_out_in_conn(&conn, now + 60_000).unwrap();
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].1, "sess-real-4");
        assert_eq!(settled[0].0.last_status.as_deref(), Some("timeout"));
        assert_eq!(settled[0].0.last_session_id, None);

        // A late room completion or session outcome must not overwrite timeout.
        assert!(settle_room_reply_in_conn(
            &conn,
            "revt-user-4",
            Some("sess-real-4"),
            "completed",
            now + 60_001
        )
        .unwrap()
        .is_none());
        assert!(
            record_session_outcome_in_conn(&conn, "sess-real-4", "completed", now + 60_002)
                .unwrap()
                .is_none()
        );
        let final_task = load_by_id(&conn, &task.id).unwrap().unwrap();
        assert_eq!(final_task.last_status.as_deref(), Some("timeout"));
        assert_eq!(final_task.last_outcome.as_deref(), Some("timeout"));
    }
}
