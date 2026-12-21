//! Trigger definitions, validation and schedule arithmetic.
//!
//! A [`TriggerDefinition`] is the durable record (persisted by
//! [`super::store::TriggerStore`]). Schedule specs come in two forms:
//! a fixed `interval` (`every_ms`) and a five-field `cron` expression in UTC
//! (`minute hour day-of-month month day-of-week`, day-of-week 0-7 with both
//! 0 and 7 meaning Sunday). Cron supports `*`, `*/n`, `a`, `a-b`, `a-b/n`
//! and comma lists. All fields must match (AND semantics, unlike classic
//! cron's day-of-month/day-of-week OR).

use chrono::{DateTime, Datelike, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};

pub const MIN_INTERVAL_MS: i64 = 1_000;
pub const MAX_INTERVAL_MS: i64 = 31 * 24 * 60 * 60 * 1_000;
pub const MAX_PROMPT_TEMPLATE_CHARS: usize = 10_000;
/// Fires held for a `queue`-policy trigger while its agent is busy.
pub const MAX_PENDING_FIRES: usize = 32;
/// Recent fire outcomes kept on the definition.
pub const MAX_RECENT_FIRES: usize = 20;
/// Minimum webhook secret length (mirrors the API-token floor).
pub const MIN_WEBHOOK_SECRET_LEN: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    Webhook,
    Schedule,
    Manual,
}

impl TriggerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TriggerKind::Webhook => "webhook",
            TriggerKind::Schedule => "schedule",
            TriggerKind::Manual => "manual",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "webhook" => Some(TriggerKind::Webhook),
            "schedule" | "scheduled" | "cron" | "interval" => Some(TriggerKind::Schedule),
            "manual" => Some(TriggerKind::Manual),
            _ => None,
        }
    }
}

impl Default for TriggerKind {
    fn default() -> Self {
        TriggerKind::Manual
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Concurrency {
    /// Drop a fire that arrives while the agent has an active task.
    Skip,
    /// Hold the fire (bounded) and run it when the agent frees up.
    Queue,
}

impl Concurrency {
    pub fn as_str(self) -> &'static str {
        match self {
            Concurrency::Skip => "skip",
            Concurrency::Queue => "queue",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "skip" => Some(Concurrency::Skip),
            "queue" | "queued" => Some(Concurrency::Queue),
            _ => None,
        }
    }
}

impl Default for Concurrency {
    fn default() -> Self {
        Concurrency::Skip
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScheduleSpec {
    Interval { every_ms: i64 },
    Cron { expr: String },
}

impl ScheduleSpec {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            ScheduleSpec::Interval { every_ms } => {
                if !(MIN_INTERVAL_MS..=MAX_INTERVAL_MS).contains(every_ms) {
                    return Err(format!(
                        "interval every_ms must be between {MIN_INTERVAL_MS} and {MAX_INTERVAL_MS}"
                    ));
                }
                Ok(())
            }
            ScheduleSpec::Cron { expr } => {
                let parsed = CronExpr::parse(expr)?;
                parse_ok_next(&parsed).ok_or_else(|| {
                    format!("cron expression '{expr}' has no occurrence in the next year")
                })?;
                Ok(())
            }
        }
    }

    /// First due time strictly after `from_ms`.
    pub fn next_after(&self, from_ms: i64) -> Option<i64> {
        match self {
            ScheduleSpec::Interval { every_ms } => Some(from_ms.saturating_add(*every_ms)),
            ScheduleSpec::Cron { expr } => CronExpr::parse(expr).ok()?.next_after(from_ms),
        }
    }

    /// First due time strictly after `now_ms` following the slot at
    /// `due_ms`. Missed intermediate slots are skipped, so a trigger that
    /// was overdue for a long stretch fires once and resumes in the future
    /// instead of storming every missed slot.
    pub fn advance_after_fire(&self, due_ms: i64, now_ms: i64) -> Option<i64> {
        match self {
            ScheduleSpec::Interval { every_ms } => {
                if now_ms < due_ms {
                    Some(due_ms.saturating_add(*every_ms))
                } else {
                    let steps = (now_ms - due_ms).div_euclid(*every_ms).saturating_add(1);
                    Some(due_ms.saturating_add(steps.saturating_mul(*every_ms)))
                }
            }
            ScheduleSpec::Cron { .. } => self.next_after(now_ms).or_else(|| {
                // Cron expressions with no occurrence in the search window
                // after `now` simply have no next due time.
                None
            }),
        }
    }
}

fn parse_ok_next(expr: &CronExpr) -> Option<i64> {
    // A fixed reference inside the searched window keeps validation stable
    // regardless of the wall clock: 2024-01-01T00:00:00Z.
    expr.next_after(1_704_067_200_000)
}

/// One queued fire held under the `queue` concurrency policy. The prompt is
/// rendered at enqueue time (timestamps describe the fire, not the drain).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingFire {
    pub id: String,
    pub source: String,
    pub prompt: String,
    pub enqueued_at_ms: i64,
}

/// Bounded audit ring of recent fire outcomes on a definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FireRecord {
    pub at_ms: i64,
    pub source: String,
    /// `fired` | `queued` | `skipped_busy` | `agent_unavailable` |
    /// `queue_full` | `task_error` | `disabled`
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A server-checked condition evaluated before a scheduled trigger wakes an
/// agent. The gate is code, never a command written by the model: the worst a
/// bad target can do is read a branch, a file under the trigger's own dir, or
/// the output of `gh pr checks`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerGate {
    /// `branch-head` | `file-hash` | `pr-checks`.
    pub kind: String,
    /// Branch name, dir-relative file, or PR selector.
    pub target: String,
    /// Last successfully observed value. The first observation is a baseline
    /// and never wakes the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_at_ms: Option<i64>,
    /// Wakes allowed per local day.
    #[serde(default = "default_wake_budget")]
    pub wake_budget_per_day: u32,
    #[serde(default)]
    pub wakes_today: u32,
    /// UTC day the wake counter belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_day: Option<String>,
}

fn default_wake_budget() -> u32 {
    4
}

impl TriggerGate {
    pub fn normalized(mut self) -> Self {
        self.kind = self.kind.trim().to_ascii_lowercase();
        self.target = self.target.trim().to_string();
        if self.wake_budget_per_day == 0 {
            self.wake_budget_per_day = default_wake_budget();
        }
        self
    }

    pub fn validate(&self) -> Result<(), TriggerError> {
        if !matches!(
            self.kind.as_str(),
            "branch-head" | "file-hash" | "pr-checks"
        ) {
            return Err(TriggerError::Invalid(
                "gate kind must be branch-head, file-hash or pr-checks".to_string(),
            ));
        }
        if self.target.is_empty() {
            return Err(TriggerError::Invalid("gate target is required".to_string()));
        }
        if self.wake_budget_per_day > 24 {
            return Err(TriggerError::Invalid(
                "gate wake budget must be 1..=24".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriggerDefinition {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub agent_id: String,
    pub kind: TriggerKind,
    /// `hex(SHA256(secret))` for webhook triggers; the plaintext secret is
    /// never stored. See [`super::security`] for the signing protocol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ScheduleSpec>,
    pub prompt_template: String,
    pub enabled: bool,
    #[serde(default)]
    pub concurrency: Concurrency,
    /// Project directory handed to the existing task path (`POST /v1/tasks`
    /// semantics: canonicalized and confined at fire time).
    pub dir: String,
    /// Existing task-path kind: `pr` | `bug` | `edit`.
    #[serde(default = "default_task_kind")]
    pub task_kind: String,
    #[serde(default)]
    pub apply: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional server-checked gate for schedule fires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<TriggerGate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fired_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due_at_ms: Option<i64>,
    /// Slot claimed by the most recent schedule claim (set when the claim
    /// is persisted, before the task is created).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_due_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Task ids created by this trigger that have not yet been observed
    /// terminal. Used for the skip/queue concurrency decision.
    #[serde(default)]
    pub in_flight_task_ids: Vec<String>,
    /// Lifetime counters (mirrors the protocol `TriggerSummary` fields).
    #[serde(default)]
    pub fire_count: u64,
    #[serde(default)]
    pub skipped_count: u64,
    #[serde(default)]
    pub pending_fires: Vec<PendingFire>,
    #[serde(default)]
    pub recent_fires: Vec<FireRecord>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

fn default_task_kind() -> String {
    "edit".to_string()
}

impl TriggerDefinition {
    pub fn record_fire(
        &mut self,
        at_ms: i64,
        source: &str,
        outcome: &str,
        task_id: Option<String>,
        error: Option<String>,
    ) {
        if let Some(task_id) = &task_id {
            if !self.in_flight_task_ids.iter().any(|id| id == task_id) {
                self.in_flight_task_ids.push(task_id.clone());
            }
        }
        if outcome == "fired" {
            self.last_fired_at_ms = Some(at_ms);
            self.last_error = None;
            self.fire_count = self.fire_count.saturating_add(1);
        } else if outcome == "skipped_busy" {
            self.skipped_count = self.skipped_count.saturating_add(1);
            if let Some(error) = &error {
                self.last_error = Some(error.clone());
            }
        } else if let Some(error) = &error {
            self.last_error = Some(error.clone());
        }
        self.recent_fires.push(FireRecord {
            at_ms,
            source: source.to_string(),
            outcome: outcome.to_string(),
            task_id,
            error,
        });
        let excess = self.recent_fires.len().saturating_sub(MAX_RECENT_FIRES);
        if excess > 0 {
            self.recent_fires.drain(..excess);
        }
        self.updated_at_ms = at_ms;
    }
}

/// Create input. The canonical field names are this slice's
/// (`agent_id`, `prompt_template`, `dir`, `schedule`); the
/// `haru-protocol` trigger vocabulary (`agent`, `prompt`, `project`,
/// `schedule_cron`, `webhook_secret_ref = "sha256:<hex>"`) is accepted as
/// aliases so protocol-shaped clients work unchanged.
#[derive(Debug, Clone, Deserialize)]
pub struct CreateTrigger {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(alias = "agent")]
    pub agent_id: String,
    #[serde(default)]
    pub kind: Option<String>,
    /// Webhook secret (plaintext, >= 16 chars). Hashed before storage; omit
    /// to have the server generate one (returned once in the response).
    #[serde(default)]
    pub secret: Option<String>,
    /// Pre-computed `sha256:<hex>` secret reference (protocol vocabulary).
    /// Used only when `secret` is absent; the hex part becomes the stored
    /// `secret_hash` (and the HMAC signing key per `security` docs).
    #[serde(default)]
    pub webhook_secret_ref: Option<String>,
    #[serde(default)]
    pub schedule: Option<ScheduleSpec>,
    /// Cron expression (protocol `schedule_cron`); used when `schedule`
    /// is absent.
    #[serde(default)]
    pub schedule_cron: Option<String>,
    #[serde(default, alias = "prompt")]
    pub prompt_template: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub concurrency: Option<Concurrency>,
    #[serde(default, alias = "project")]
    pub dir: Option<String>,
    #[serde(default)]
    pub task_kind: Option<String>,
    #[serde(default)]
    pub apply: Option<bool>,
    #[serde(default)]
    pub model: Option<String>,
    /// Server-checked wake gate (schedule triggers).
    #[serde(default)]
    pub gate: Option<TriggerGate>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateTrigger {
    #[serde(default)]
    pub agent_id: Option<String>,
    /// Changing `kind` is rejected; include it only if unchanged.
    #[serde(default)]
    pub kind: Option<String>,
    /// Rotate the webhook secret to this value (hashed before storage).
    #[serde(default)]
    pub secret: Option<String>,
    /// Generate a fresh webhook secret server-side; returned once.
    #[serde(default)]
    pub rotate_secret: bool,
    #[serde(default)]
    pub schedule: Option<ScheduleSpec>,
    #[serde(default)]
    pub prompt_template: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub concurrency: Option<Concurrency>,
    #[serde(default)]
    pub dir: Option<String>,
    #[serde(default)]
    pub task_kind: Option<String>,
    #[serde(default)]
    pub apply: Option<bool>,
    #[serde(default)]
    pub model: Option<String>,
    /// Replace the gate (keeps its counter when kind and target are unchanged).
    #[serde(default)]
    pub gate: Option<TriggerGate>,
    /// Remove the gate entirely.
    #[serde(default)]
    pub clear_gate: bool,
}

/// Errors surfaced by the trigger service/store, with HTTP mapping in
/// [`super::http`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerError {
    NotFound(String),
    Invalid(String),
    Duplicate(String),
    /// Agent id does not resolve, or resolves to a disabled agent.
    AgentUnavailable(String),
    Disabled(String),
    WrongKind(String),
    BadSignature(String),
    Replay(String),
    QueueFull(String),
    TaskCreate(String),
    Store(String),
}

impl std::fmt::Display for TriggerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TriggerError::NotFound(m)
            | TriggerError::Invalid(m)
            | TriggerError::Duplicate(m)
            | TriggerError::AgentUnavailable(m)
            | TriggerError::Disabled(m)
            | TriggerError::WrongKind(m)
            | TriggerError::BadSignature(m)
            | TriggerError::Replay(m)
            | TriggerError::QueueFull(m)
            | TriggerError::TaskCreate(m)
            | TriggerError::Store(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for TriggerError {}

impl From<String> for TriggerError {
    fn from(message: String) -> Self {
        TriggerError::Store(message)
    }
}

pub fn validate_prompt_template(template: &str) -> Result<(), TriggerError> {
    let trimmed = template.trim();
    if trimmed.is_empty() {
        return Err(TriggerError::Invalid(
            "prompt_template must not be empty".to_string(),
        ));
    }
    if template.chars().count() > MAX_PROMPT_TEMPLATE_CHARS {
        return Err(TriggerError::Invalid(format!(
            "prompt_template exceeds {MAX_PROMPT_TEMPLATE_CHARS} characters"
        )));
    }
    Ok(())
}

pub fn validate_task_kind(kind: &str) -> Result<String, TriggerError> {
    let normalized = kind.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "pr" | "bug" | "edit" => Ok(normalized),
        _ => Err(TriggerError::Invalid(
            "task_kind must be pr, bug or edit".to_string(),
        )),
    }
}

// ---------------------------------------------------------------------------
// Cron
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronExpr {
    minutes: [bool; 60],
    hours: [bool; 24],
    dom: [bool; 32],
    months: [bool; 13],
    dow: [bool; 7],
}

const MAX_CRON_SEARCH_MINUTES: i64 = 366 * 24 * 60;

impl CronExpr {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let fields: Vec<&str> = expr.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(format!(
                "cron expression '{expr}' must have 5 fields (minute hour day-of-month month day-of-week)"
            ));
        }
        Ok(Self {
            minutes: parse_cron_field(fields[0], 0, 59)?,
            hours: parse_cron_field(fields[1], 0, 23)?,
            dom: parse_cron_field(fields[2], 1, 31)?,
            months: parse_cron_field(fields[3], 1, 12)?,
            dow: {
                let dow: [bool; 8] = parse_cron_field(fields[4], 0, 7)?;
                // Both 0 and 7 mean Sunday.
                let sunday = dow[0] || dow[7];
                let mut normalized = [false; 7];
                normalized[..7].copy_from_slice(&dow[..7]);
                normalized[0] = sunday;
                normalized
            },
        })
    }

    fn matches(&self, dt: &DateTime<Utc>) -> bool {
        self.minutes[dt.minute() as usize]
            && self.hours[dt.hour() as usize]
            && self.dom[dt.day() as usize]
            && self.months[dt.month() as usize]
            && self.dow[dt.weekday().num_days_from_sunday() as usize]
    }

    /// First minute-aligned time strictly after `from_ms` matching this
    /// expression (searched up to ~1 year ahead), in UTC.
    pub fn next_after(&self, from_ms: i64) -> Option<i64> {
        let start = from_ms
            .div_euclid(60_000)
            .saturating_add(1)
            .saturating_mul(60_000);
        for step in 0..MAX_CRON_SEARCH_MINUTES {
            let candidate = start.saturating_add(step.saturating_mul(60_000));
            let dt = match Utc.timestamp_millis_opt(candidate) {
                chrono::LocalResult::Single(dt) => dt,
                chrono::LocalResult::Ambiguous(dt, _) => dt,
                chrono::LocalResult::None => continue,
            };
            if self.matches(&dt) {
                return Some(candidate);
            }
        }
        None
    }
}

fn parse_cron_field<const N: usize>(field: &str, min: u32, max: u32) -> Result<[bool; N], String> {
    let mut set = [false; N];
    if field.is_empty() {
        return Err("empty cron field".to_string());
    }
    for part in field.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(format!("cron field '{field}' contains an empty list item"));
        }
        let (range, step) = match part.split_once('/') {
            Some((range, step_raw)) => {
                let step: u32 = step_raw
                    .parse()
                    .map_err(|_| format!("invalid cron step in '{part}'"))?;
                if step == 0 {
                    return Err(format!("cron step must be positive in '{part}'"));
                }
                (range, step)
            }
            None => (part, 1),
        };
        let (lo, hi) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            let lo: u32 = a
                .parse()
                .map_err(|_| format!("invalid cron range start in '{part}'"))?;
            let hi: u32 = b
                .parse()
                .map_err(|_| format!("invalid cron range end in '{part}'"))?;
            (lo, hi)
        } else {
            let value: u32 = range
                .parse()
                .map_err(|_| format!("invalid cron value '{part}'"))?;
            (value, value)
        };
        if lo < min || hi > max || lo > hi {
            return Err(format!("cron value out of range {min}-{max} in '{part}'"));
        }
        let mut value = lo;
        while value <= hi {
            set[value as usize] = true;
            value += step;
        }
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(rfc3339: &str) -> i64 {
        DateTime::parse_from_rfc3339(rfc3339)
            .unwrap()
            .timestamp_millis()
    }

    fn rfc(ms_value: i64) -> String {
        Utc.timestamp_millis_opt(ms_value)
            .unwrap()
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    }

    #[test]
    fn interval_next_and_advance_skip_missed_slots() {
        let spec = ScheduleSpec::Interval { every_ms: 60_000 };
        assert_eq!(spec.next_after(0), Some(60_000));
        // Due at 0, server away until 600_000: one fire, next slot is the
        // first strictly in the future (660_000), not a catch-up storm.
        assert_eq!(spec.advance_after_fire(0, 600_000), Some(660_000));
        assert_eq!(spec.advance_after_fire(0, 59_999), Some(60_000));
        assert_eq!(spec.advance_after_fire(0, 60_000), Some(120_000));
        assert!(ScheduleSpec::Interval { every_ms: 0 }.validate().is_err());
        assert!(ScheduleSpec::Interval { every_ms: 500 }.validate().is_err());
        assert!(ScheduleSpec::Interval { every_ms: 60_000 }
            .validate()
            .is_ok());
    }

    #[test]
    fn cron_next_matches_steps_ranges_and_lists() {
        let every15 = CronExpr::parse("*/15 * * * *").unwrap();
        assert_eq!(
            rfc(every15.next_after(ms("2024-01-01T10:07:30Z")).unwrap()),
            "2024-01-01T10:15:00Z"
        );
        // Strictly after an exact match moves to the following slot.
        assert_eq!(
            rfc(every15.next_after(ms("2024-01-01T10:15:00Z")).unwrap()),
            "2024-01-01T10:30:00Z"
        );
        let weekday9 = CronExpr::parse("0 9 * * 1-5").unwrap();
        // 2024-01-01 is a Monday.
        assert_eq!(
            rfc(weekday9.next_after(ms("2024-01-01T08:00:00Z")).unwrap()),
            "2024-01-01T09:00:00Z"
        );
        // Friday 09:00 -> Monday 09:00.
        assert_eq!(
            rfc(weekday9.next_after(ms("2024-01-05T09:00:00Z")).unwrap()),
            "2024-01-08T09:00:00Z"
        );
        let list = CronExpr::parse("0,30 12 15 6 *").unwrap();
        assert_eq!(
            rfc(list.next_after(ms("2024-06-15T12:00:00Z")).unwrap()),
            "2024-06-15T12:30:00Z"
        );
    }

    #[test]
    fn cron_handles_sunday_aliases_and_leap_day() {
        let sunday7 = CronExpr::parse("0 0 * * 7").unwrap();
        let sunday0 = CronExpr::parse("0 0 * * 0").unwrap();
        // 2024-01-06 is a Saturday; next match is Sunday 2024-01-07.
        assert_eq!(
            sunday7.next_after(ms("2024-01-06T00:00:00Z")),
            sunday0.next_after(ms("2024-01-06T00:00:00Z"))
        );
        assert_eq!(
            rfc(sunday0.next_after(ms("2024-01-06T00:00:00Z")).unwrap()),
            "2024-01-07T00:00:00Z"
        );
        let leap = CronExpr::parse("0 0 29 2 *").unwrap();
        assert_eq!(
            rfc(leap.next_after(ms("2024-01-01T00:00:00Z")).unwrap()),
            "2024-02-29T00:00:00Z"
        );
    }

    #[test]
    fn cron_rejects_garbage() {
        for bad in [
            "* * * *",
            "* * * * * *",
            "61 * * * *",
            "*/0 * * * *",
            "5-2 * * * *",
            "a b c d e",
            "0 24 * * *",
            "",
        ] {
            assert!(CronExpr::parse(bad).is_err(), "expected rejection: {bad}");
        }
        assert!(ScheduleSpec::Cron {
            expr: "not cron".into()
        }
        .validate()
        .is_err());
        // Feb 31 never occurs.
        assert!(ScheduleSpec::Cron {
            expr: "0 0 31 2 *".into()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn cron_advance_after_fire_lands_in_the_future() {
        let spec = ScheduleSpec::Cron {
            expr: "0 9 * * *".into(),
        };
        let due = ms("2024-01-01T09:00:00Z");
        let now = ms("2024-01-10T12:00:00Z");
        let next = spec.advance_after_fire(due, now).unwrap();
        assert!(next > now);
        assert_eq!(rfc(next), "2024-01-11T09:00:00Z");
    }
}
