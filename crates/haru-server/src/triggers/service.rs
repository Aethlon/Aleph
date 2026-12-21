//! Trigger service: CRUD plus the firing engine.
//!
//! The service is deliberately decoupled from `main.rs`'s `AppState` by two
//! traits, so the firing rules are unit-testable with in-memory fakes:
//! - [`AgentResolver`] — does this `agent_id` exist, what is it called, and
//!   is it enabled? ([`RosterAgentResolver`] backs it with the orchestrator
//!   roster; a future durable agent store can implement the same trait.)
//! - [`TaskCreator`] — create a task through the existing task path and
//!   report whether a previously created task is still active. The
//!   production adapter lives in [`super::http`] (`AppTaskCreator`) and
//!   reuses the `POST /v1/tasks` machinery (`TaskStore`, `run_task`).
//!
//! Firing invariants:
//! - Schedule slots are claimed through
//!   [`super::store::TriggerStore::claim_due`] (persisted) *before* any
//!   task is created, so a slot fires at most once across ticks, races and
//!   restarts. An overdue trigger fires once on the next tick (restart
//!   catch-up) and its `next_due_at_ms` jumps past `now` — never a storm.
//! - Webhook deliveries are recorded durably before firing (replay-safe).
//! - `skip`: a fire while the agent has an active task from this trigger
//!   is dropped (recorded). `queue`: it is held (bounded, persisted) and
//!   drained by [`TriggerService::tick`] once the agent frees up.
//! - Unknown/disabled agents and disabled triggers never create tasks.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use haru_runtime::wake_gate::{decide_gate, utc_day_key, GateDecision};
use serde::Serialize;
use serde_json::Value;

use super::definition::{
    validate_prompt_template, validate_task_kind, Concurrency, CreateTrigger, PendingFire,
    ScheduleSpec, TriggerDefinition, TriggerError, TriggerGate, TriggerKind, UpdateTrigger,
    MIN_WEBHOOK_SECRET_LEN,
};
use super::security::{hash_secret, verify_webhook_signature};
use super::store::TriggerStore;
use super::template::{render, TemplateCtx};

/// A resolved agent: enough for templating and firing decisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAgent {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

pub trait AgentResolver: Send + Sync {
    fn resolve(&self, agent_id: &str) -> Option<ResolvedAgent>;
}

/// Roster-backed resolver: agent ids are orchestrator role names
/// (`vanta`, `pip`, `byte`, …). Roster agents are always enabled.
pub struct RosterAgentResolver;

impl AgentResolver for RosterAgentResolver {
    fn resolve(&self, agent_id: &str) -> Option<ResolvedAgent> {
        let role = haru_orchestrator::AgentRole::parse(agent_id)?;
        let spec = haru_orchestrator::agent(role);
        Some(ResolvedAgent {
            id: role.as_str().to_string(),
            name: spec.name.to_string(),
            enabled: true,
        })
    }
}

/// Everything the existing task path needs to create one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTask {
    pub agent_id: String,
    pub agent_name: String,
    pub prompt: String,
    pub dir: String,
    pub task_kind: String,
    pub apply: bool,
    pub model: Option<String>,
}

pub trait TaskCreator: Send + Sync {
    /// Create the task and return its task id.
    fn create_task(&self, request: NewTask) -> Result<String, String>;
    /// True while a previously created task is queued/running.
    fn task_active(&self, task_id: &str) -> bool;
}

/// The result of one fire attempt.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FireOutcome {
    pub trigger_id: String,
    /// `fired` | `queued` | `skipped_busy` | `error`
    pub disposition: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl FireOutcome {
    fn fired(trigger_id: &str, task_id: String) -> Self {
        Self {
            trigger_id: trigger_id.to_string(),
            disposition: "fired".to_string(),
            task_id: Some(task_id),
            pending_count: None,
            error: None,
        }
    }

    fn queued(trigger_id: &str, pending_count: usize) -> Self {
        Self {
            trigger_id: trigger_id.to_string(),
            disposition: "queued".to_string(),
            task_id: None,
            pending_count: Some(pending_count),
            error: None,
        }
    }

    fn err(trigger_id: &str, error: TriggerError) -> Self {
        Self {
            trigger_id: trigger_id.to_string(),
            disposition: "error".to_string(),
            task_id: None,
            pending_count: None,
            error: Some(error.to_string()),
        }
    }
}

/// Webhook delivery inputs extracted from headers by the HTTP layer.
#[derive(Debug, Clone)]
pub struct WebhookRequest {
    pub signature: Option<String>,
    pub timestamp: Option<String>,
    pub delivery_id: Option<String>,
    pub presented_secret: Option<String>,
}

pub struct TriggerService {
    store: Arc<TriggerStore>,
    agents: Arc<dyn AgentResolver>,
    tasks: Arc<dyn TaskCreator>,
    /// Canonical roots a trigger `dir` must live under at creation time.
    /// Empty = any existing directory (legacy behaviour, matching tasks).
    allowed_dirs: Vec<PathBuf>,
}

/// Run a gate's server-side probe. Read-only and bounded; the gate is code,
/// never a command the model wrote.
fn probe_gate(gate: &TriggerGate, dir: &str) -> Result<String, String> {
    match gate.kind.as_str() {
        "branch-head" => {
            let output = crate::gitcmd::std_git(Path::new(dir))
                .args(["rev-parse", "--verify", gate.target.as_str()])
                .output()
                .map_err(|error| format!("git rev-parse: {error}"))?;
            if !output.status.success() {
                return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
            }
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        }
        "file-hash" => {
            let root = Path::new(dir)
                .canonicalize()
                .map_err(|error| format!("{dir}: {error}"))?;
            let candidate = root.join(gate.target.as_str());
            let canonical = candidate
                .canonicalize()
                .map_err(|error| format!("{}: {error}", candidate.display()))?;
            if !canonical.starts_with(&root) {
                return Err("gate target escapes the project directory".to_string());
            }
            let bytes = std::fs::read(&canonical).map_err(|error| error.to_string())?;
            Ok(super::security::sha256_hex(&bytes))
        }
        "pr-checks" => {
            let output = std::process::Command::new("gh")
                .current_dir(dir)
                .args(["pr", "checks", gate.target.as_str()])
                .output()
                .map_err(|error| format!("gh pr checks: {error}"))?;
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if stdout.is_empty() {
                return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
            }
            Ok(stdout)
        }
        other => Err(format!("unknown gate kind '{other}'")),
    }
}

impl TriggerService {
    pub fn new(
        store: Arc<TriggerStore>,
        agents: Arc<dyn AgentResolver>,
        tasks: Arc<dyn TaskCreator>,
    ) -> Self {
        Self {
            store,
            agents,
            tasks,
            allowed_dirs: Vec::new(),
        }
    }

    pub fn with_allowed_dirs(mut self, allowed_dirs: Vec<PathBuf>) -> Self {
        self.allowed_dirs = allowed_dirs;
        self
    }

    pub fn store(&self) -> Arc<TriggerStore> {
        self.store.clone()
    }

    // -- CRUD ---------------------------------------------------------------

    /// Create a trigger. Returns the definition and, when a webhook secret
    /// was generated server-side, the plaintext secret exactly once.
    pub fn create(
        &self,
        input: CreateTrigger,
        now_ms: i64,
    ) -> Result<(TriggerDefinition, Option<String>), TriggerError> {
        let agent_id = input.agent_id.trim().to_string();
        if agent_id.is_empty() {
            return Err(TriggerError::Invalid("agent_id is required".to_string()));
        }
        let agent = self
            .agents
            .resolve(&agent_id)
            .ok_or_else(|| TriggerError::AgentUnavailable(format!("unknown agent '{agent_id}'")))?;
        if !agent.enabled {
            return Err(TriggerError::AgentUnavailable(format!(
                "agent '{agent_id}' is disabled"
            )));
        }
        let prompt_template = input
            .prompt_template
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| TriggerError::Invalid("prompt_template is required".to_string()))?
            .to_string();
        validate_prompt_template(&prompt_template)?;
        let kind = match input.kind.as_deref() {
            Some(raw) if !raw.trim().is_empty() => TriggerKind::parse(raw).ok_or_else(|| {
                TriggerError::Invalid("kind must be webhook, schedule or manual".to_string())
            })?,
            _ => TriggerKind::Manual,
        };
        let dir_raw = input
            .dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| TriggerError::Invalid("dir is required".to_string()))?;
        let dir = self.validate_dir(dir_raw)?;
        let task_kind = validate_task_kind(input.task_kind.as_deref().unwrap_or("edit"))?;
        let enabled = input.enabled.unwrap_or(true);
        let gate = match input.gate {
            Some(gate) => {
                if kind != TriggerKind::Schedule {
                    return Err(TriggerError::Invalid(
                        "a wake gate requires a schedule trigger".to_string(),
                    ));
                }
                let gate = gate.normalized();
                gate.validate()?;
                Some(gate)
            }
            None => None,
        };

        let (secret_hash, generated_secret) = match kind {
            TriggerKind::Webhook => match input
                .secret
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(secret) => {
                    validate_webhook_secret(secret)?;
                    (Some(hash_secret(secret)), None)
                }
                None => match input
                    .webhook_secret_ref
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(reference) => {
                        let hex = reference.strip_prefix("sha256:").unwrap_or(reference);
                        match super::security::hex_decode(hex).filter(|bytes| bytes.len() == 32) {
                            Some(_) => (Some(hex.to_ascii_lowercase()), None),
                            None => {
                                return Err(TriggerError::Invalid(
                                    "webhook_secret_ref must be sha256:<64 hex chars>".to_string(),
                                ))
                            }
                        }
                    }
                    None => {
                        let secret = generate_secret();
                        let hash = hash_secret(&secret);
                        (Some(hash), Some(secret))
                    }
                },
            },
            _ => (None, None),
        };

        let (schedule, next_due_at_ms) = match kind {
            TriggerKind::Schedule => {
                let spec = match (&input.schedule, &input.schedule_cron) {
                    (Some(spec), _) => spec.clone(),
                    (None, Some(expr)) if !expr.trim().is_empty() => ScheduleSpec::Cron {
                        expr: expr.trim().to_string(),
                    },
                    _ => {
                        return Err(TriggerError::Invalid(
                            "schedule triggers require a schedule spec".to_string(),
                        ))
                    }
                };
                spec.validate().map_err(TriggerError::Invalid)?;
                let next = if enabled {
                    spec.next_after(now_ms)
                } else {
                    None
                };
                (Some(spec), next)
            }
            _ => (None, None),
        };

        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("trig-{}", uuid::Uuid::new_v4()));
        let name = input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(128).collect::<String>())
            .unwrap_or_else(|| {
                let derived: String = prompt_template
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                derived.chars().take(72).collect()
            });
        let definition = TriggerDefinition {
            id,
            name,
            agent_id: agent.id,
            kind,
            secret_hash,
            schedule,
            prompt_template,
            enabled,
            concurrency: input.concurrency.unwrap_or_default(),
            dir,
            task_kind,
            apply: input.apply.unwrap_or(false),
            model: input.model.clone(),
            gate,
            last_fired_at_ms: None,
            next_due_at_ms,
            claimed_due_at_ms: None,
            last_error: None,
            in_flight_task_ids: Vec::new(),
            fire_count: 0,
            skipped_count: 0,
            pending_fires: Vec::new(),
            recent_fires: Vec::new(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        let created = self.store.create(definition)?;
        Ok((created, generated_secret))
    }

    pub fn get(&self, id: &str) -> Result<TriggerDefinition, TriggerError> {
        self.store
            .get(id)
            .ok_or_else(|| TriggerError::NotFound(format!("trigger '{id}' not found")))
    }

    pub fn list(&self) -> Vec<TriggerDefinition> {
        self.store.list()
    }

    pub fn update(
        &self,
        id: &str,
        patch: UpdateTrigger,
        now_ms: i64,
    ) -> Result<(TriggerDefinition, Option<String>), TriggerError> {
        let existing = self.get(id)?;
        if let Some(raw) = patch.kind.as_deref().filter(|v| !v.trim().is_empty()) {
            let wanted = TriggerKind::parse(raw).ok_or_else(|| {
                TriggerError::Invalid("kind must be webhook, schedule or manual".to_string())
            })?;
            if wanted != existing.kind {
                return Err(TriggerError::Invalid(
                    "trigger kind cannot be changed after creation".to_string(),
                ));
            }
        }
        let mut generated_secret = None;
        self.store.update(id, |definition| {
            if let Some(agent_id) = patch
                .agent_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let agent = self.agents.resolve(agent_id).ok_or_else(|| {
                    TriggerError::AgentUnavailable(format!("unknown agent '{agent_id}'"))
                })?;
                if !agent.enabled {
                    return Err(TriggerError::AgentUnavailable(format!(
                        "agent '{agent_id}' is disabled"
                    )));
                }
                definition.agent_id = agent.id;
            }
            if let Some(template) = patch.prompt_template.as_deref() {
                validate_prompt_template(template)?;
                definition.prompt_template = template.trim().to_string();
            }
            if let Some(dir) = patch.dir.as_deref().filter(|s| !s.trim().is_empty()) {
                definition.dir = self.validate_dir(dir)?;
            }
            if let Some(task_kind) = patch.task_kind.as_deref() {
                definition.task_kind = validate_task_kind(task_kind)?;
            }
            if let Some(apply) = patch.apply {
                definition.apply = apply;
            }
            if let Some(concurrency) = patch.concurrency {
                definition.concurrency = concurrency;
            }
            if patch.model.is_some() {
                definition.model = patch.model.clone();
            }
            if patch.clear_gate {
                definition.gate = None;
            } else if let Some(gate) = patch.gate.clone() {
                if definition.kind != TriggerKind::Schedule {
                    return Err(TriggerError::Invalid(
                        "a wake gate requires a schedule trigger".to_string(),
                    ));
                }
                let gate = gate.normalized();
                gate.validate()?;
                let keep = definition
                    .gate
                    .as_ref()
                    .filter(|old| old.kind == gate.kind && old.target == gate.target);
                definition.gate = Some(match keep {
                    Some(old) => TriggerGate {
                        last_value: old.last_value.clone(),
                        last_checked_at_ms: old.last_checked_at_ms,
                        wakes_today: old.wakes_today,
                        wake_day: old.wake_day.clone(),
                        ..gate
                    },
                    None => gate,
                });
            }

            // Webhook secret rotation (new secret or generated anew).
            if definition.kind == TriggerKind::Webhook {
                if let Some(secret) = patch
                    .secret
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    validate_webhook_secret(secret)?;
                    definition.secret_hash = Some(hash_secret(secret));
                } else if patch.rotate_secret {
                    let secret = generate_secret();
                    definition.secret_hash = Some(hash_secret(&secret));
                    generated_secret = Some(secret);
                }
            }

            // Schedule changes re-anchor next_due from `now`.
            let mut reanchor = false;
            if definition.kind == TriggerKind::Schedule {
                if let Some(spec) = &patch.schedule {
                    spec.validate().map_err(TriggerError::Invalid)?;
                    definition.schedule = Some(spec.clone());
                    reanchor = true;
                }
            }
            let was_enabled = definition.enabled;
            if let Some(enabled) = patch.enabled {
                definition.enabled = enabled;
                if enabled && !was_enabled {
                    reanchor = true;
                }
                if !enabled {
                    definition.next_due_at_ms = None;
                }
            }
            if reanchor && definition.enabled {
                if let Some(spec) = definition.schedule.clone() {
                    definition.next_due_at_ms = spec.next_after(now_ms);
                }
            }
            definition.updated_at_ms = now_ms;
            Ok(())
        })?;
        Ok((self.get(id)?, generated_secret))
    }

    pub fn delete(&self, id: &str) -> Result<bool, TriggerError> {
        self.store.delete(id)
    }

    fn validate_dir(&self, dir: &str) -> Result<String, TriggerError> {
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            return Err(TriggerError::Invalid("dir is required".to_string()));
        }
        let canonical = Path::new(trimmed).canonicalize().map_err(|error| {
            TriggerError::Invalid(format!("dir is not a directory: {trimmed} ({error})"))
        })?;
        if !canonical.is_dir() {
            return Err(TriggerError::Invalid(format!(
                "dir is not a directory: {trimmed}"
            )));
        }
        if !crate::production::dir_within_allowed(&canonical, &self.allowed_dirs) {
            return Err(TriggerError::Invalid(
                "dir is outside the allowed directories".to_string(),
            ));
        }
        Ok(crate::display_path(&canonical))
    }

    // -- Wake gates -----------------------------------------------------------

    /// Probe the gate and persist the observation. A gate never wakes an agent
    /// on an error, on its first observation, or past its daily budget.
    fn evaluate_gate(&self, definition: &TriggerDefinition, now_ms: i64) -> GateDecision {
        let Some(gate) = definition.gate.clone() else {
            return GateDecision::NoGate;
        };
        let day = utc_day_key(now_ms);
        let wakes_today = if gate.wake_day.as_deref() == Some(day.as_str()) {
            gate.wakes_today
        } else {
            0
        };
        let budget = gate.wake_budget_per_day.max(1);
        let probe = probe_gate(&gate, &definition.dir);
        let decision = decide_gate(
            gate.last_value.as_deref(),
            probe.as_deref().ok(),
            wakes_today,
            budget,
        );
        let _ = self.store.update(&definition.id, |def| {
            let Some(stored) = def.gate.as_mut() else {
                return Ok(());
            };
            stored.last_checked_at_ms = Some(now_ms);
            stored.wake_day = Some(day.clone());
            match &probe {
                Ok(value) => {
                    // A budget-exhausted change is not consumed: the old value
                    // stays, so the first tick after the day resets reports it.
                    if matches!(decision, GateDecision::Baseline | GateDecision::Changed) {
                        stored.last_value = Some(value.clone());
                    }
                    stored.wakes_today = if decision == GateDecision::Changed {
                        wakes_today.saturating_add(1)
                    } else {
                        wakes_today
                    };
                }
                Err(error) => {
                    stored.wakes_today = wakes_today;
                    def.last_error = Some(format!("gate probe failed: {error}"));
                }
            }
            Ok(())
        });
        decision
    }

    // -- Firing ---------------------------------------------------------------

    /// Manual fire (API/UI/tests). Allowed for any trigger kind.
    pub fn fire_manual(
        &self,
        id: &str,
        payload: Value,
        now_ms: i64,
    ) -> Result<FireOutcome, TriggerError> {
        self.get(id)?;
        self.fire_loaded(id, "manual", &payload, now_ms)
    }

    /// Webhook fire. Verifies the HMAC signature and timestamp, records the
    /// delivery durably (replay protection), then fires. Signature checks
    /// run before any state checks so unauthenticated callers learn nothing
    /// about trigger state.
    pub fn fire_webhook(
        &self,
        id: &str,
        request: &WebhookRequest,
        body: &[u8],
        now_ms: i64,
    ) -> Result<FireOutcome, TriggerError> {
        let definition = self.get(id)?;
        if definition.kind != TriggerKind::Webhook {
            return Err(TriggerError::WrongKind(format!(
                "trigger '{id}' is not a webhook trigger"
            )));
        }
        let secret_hash = definition
            .secret_hash
            .clone()
            .ok_or_else(|| TriggerError::Store("webhook trigger has no secret".to_string()))?;
        let signature_fingerprint = verify_webhook_signature(
            &secret_hash,
            request.presented_secret.as_deref(),
            request.signature.as_deref(),
            request.timestamp.as_deref(),
            body,
            now_ms,
        )
        .map_err(|error| {
            // Never echo signature/secret material back.
            let _ = &secret_hash;
            TriggerError::BadSignature(error)
        })?;
        let delivery_id = request
            .delivery_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| TriggerError::Invalid("missing X-Haru-Delivery-Id header".to_string()))?
            .to_string();
        self.store
            .record_delivery(id, &delivery_id, &signature_fingerprint, now_ms)?;
        let payload = webhook_payload(body);
        self.fire_loaded(id, "webhook", &payload, now_ms)
    }

    /// One scheduler pass: drain queued fires for idle agents, then claim
    /// and fire every due schedule slot exactly once.
    pub fn tick(&self, now_ms: i64) -> Vec<FireOutcome> {
        self.tick_inner(now_ms, "schedule")
    }

    /// Restart catch-up: identical mechanics to a tick, with outcomes
    /// labelled `catch_up`. Overdue triggers fire once (their claim jumps
    /// `next_due_at_ms` past `now`); persisted queue entries drain too.
    pub fn catch_up(&self, now_ms: i64) -> Vec<FireOutcome> {
        self.tick_inner(now_ms, "catch_up")
    }

    fn tick_inner(&self, now_ms: i64, schedule_source: &str) -> Vec<FireOutcome> {
        let mut outcomes = Vec::new();
        // 1) Drain queued fires whose agent is now idle.
        for definition in self.store.list() {
            if definition.pending_fires.is_empty() {
                continue;
            }
            match self.drain_one(&definition, now_ms) {
                Ok(Some(outcome)) => outcomes.push(outcome),
                Ok(None) => {}
                Err(error) => outcomes.push(FireOutcome::err(&definition.id, error)),
            }
        }
        // 2) Fire due schedules via durable claims.
        for definition in self.store.list() {
            if definition.kind != TriggerKind::Schedule || !definition.enabled {
                continue;
            }
            let due = definition
                .next_due_at_ms
                .map(|next| next <= now_ms)
                .unwrap_or(false);
            if !due {
                continue;
            }
            // A gated trigger only wakes the agent when the observed value
            // actually changed. Every other decision consumes the slot without
            // a task, so the gate is not re-probed every few seconds.
            if definition.gate.is_some()
                && self.evaluate_gate(&definition, now_ms) != GateDecision::Changed
            {
                if let Err(error) = self.store.claim_due(&definition.id, now_ms) {
                    outcomes.push(FireOutcome::err(&definition.id, error));
                }
                continue;
            }
            match self.store.claim_due(&definition.id, now_ms) {
                Ok(Some(_claim)) => match self.fire_loaded(
                    &definition.id,
                    schedule_source,
                    &Value::Object(Default::default()),
                    now_ms,
                ) {
                    Ok(outcome) => outcomes.push(outcome),
                    Err(error) => outcomes.push(FireOutcome::err(&definition.id, error)),
                },
                Ok(None) => {}
                Err(error) => outcomes.push(FireOutcome::err(&definition.id, error)),
            }
        }
        outcomes
    }

    /// Drain a single queued fire for a trigger whose agent is idle.
    fn drain_one(
        &self,
        definition: &TriggerDefinition,
        now_ms: i64,
    ) -> Result<Option<FireOutcome>, TriggerError> {
        let Some(pending) = definition.pending_fires.first().cloned() else {
            return Ok(None);
        };
        let agent = match self.resolve_agent_or_record(definition, now_ms, &pending.source) {
            Ok(agent) => agent,
            Err(_) => {
                // Agent vanished between enqueue and drain: drop the fire
                // durably instead of wedging the queue behind it forever.
                self.store.remove_pending(&definition.id, &pending.id)?;
                return Ok(None);
            }
        };
        if self.agent_busy(definition) {
            return Ok(None);
        }
        let request = NewTask {
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            prompt: pending.prompt.clone(),
            dir: definition.dir.clone(),
            task_kind: definition.task_kind.clone(),
            apply: definition.apply,
            model: definition.model.clone(),
        };
        match self.tasks.create_task(request) {
            Ok(task_id) => {
                self.store.remove_pending(&definition.id, &pending.id)?;
                self.store.update(&definition.id, |def| {
                    def.record_fire(
                        now_ms,
                        &pending.source,
                        "fired",
                        Some(task_id.clone()),
                        None,
                    );
                    Ok(())
                })?;
                Ok(Some(FireOutcome::fired(&definition.id, task_id)))
            }
            Err(error) => {
                // Poison fire: drop it (recorded) so one bad payload/dir
                // cannot block the queue forever.
                self.store.remove_pending(&definition.id, &pending.id)?;
                self.record_outcome(
                    &definition.id,
                    &pending.source,
                    "task_error",
                    None,
                    Some(error.clone()),
                    now_ms,
                );
                Err(TriggerError::TaskCreate(error))
            }
        }
    }

    /// Core fire path shared by manual/webhook/schedule fires. The caller
    /// is responsible for durable preconditions (schedule claim, webhook
    /// delivery record); this function applies enabled/agent/concurrency
    /// policy and creates the task through the existing task path.
    fn fire_loaded(
        &self,
        id: &str,
        source: &str,
        payload: &Value,
        now_ms: i64,
    ) -> Result<FireOutcome, TriggerError> {
        let definition = self.get(id)?;
        if !definition.enabled {
            self.record_outcome(
                id,
                source,
                "disabled",
                None,
                Some("trigger is disabled".to_string()),
                now_ms,
            );
            return Err(TriggerError::Disabled(format!(
                "trigger '{id}' is disabled"
            )));
        }
        let agent = self.resolve_agent_or_record(&definition, now_ms, source)?;
        let busy = self.agent_busy(&definition);
        if busy {
            match definition.concurrency {
                Concurrency::Skip => {
                    self.record_outcome(id, source, "skipped_busy", None, None, now_ms);
                    return Ok(FireOutcome {
                        trigger_id: id.to_string(),
                        disposition: "skipped_busy".to_string(),
                        task_id: None,
                        pending_count: None,
                        error: None,
                    });
                }
                Concurrency::Queue => {
                    let prompt = self.render(&definition, &agent, payload, now_ms);
                    let pending = PendingFire {
                        id: format!("pend-{}", uuid::Uuid::new_v4()),
                        source: source.to_string(),
                        prompt,
                        enqueued_at_ms: now_ms,
                    };
                    return match self.store.enqueue_pending(id, pending) {
                        Ok(count) => {
                            self.record_outcome(id, source, "queued", None, None, now_ms);
                            Ok(FireOutcome::queued(id, count))
                        }
                        Err(error) => {
                            self.record_outcome(
                                id,
                                source,
                                "queue_full",
                                None,
                                Some(error.to_string()),
                                now_ms,
                            );
                            Err(error)
                        }
                    };
                }
            }
        }

        let prompt = self.render(&definition, &agent, payload, now_ms);
        let request = NewTask {
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            prompt,
            dir: definition.dir.clone(),
            task_kind: definition.task_kind.clone(),
            apply: definition.apply,
            model: definition.model.clone(),
        };
        match self.tasks.create_task(request) {
            Ok(task_id) => {
                self.store.update(id, |def| {
                    def.record_fire(now_ms, source, "fired", Some(task_id.clone()), None);
                    Ok(())
                })?;
                Ok(FireOutcome::fired(id, task_id))
            }
            Err(error) => {
                self.record_outcome(id, source, "task_error", None, Some(error.clone()), now_ms);
                Err(TriggerError::TaskCreate(error))
            }
        }
    }

    fn resolve_agent_or_record(
        &self,
        definition: &TriggerDefinition,
        now_ms: i64,
        source: &str,
    ) -> Result<ResolvedAgent, TriggerError> {
        let agent = self.agents.resolve(&definition.agent_id);
        match agent {
            Some(agent) if agent.enabled => Ok(agent),
            Some(_) => {
                let error = format!("agent '{}' is disabled", definition.agent_id);
                // UpdateTrigger path reuses this outside `record_fire`; for
                // fires we persist the audit outcome before failing.
                self.record_outcome(
                    &definition.id,
                    source,
                    "agent_unavailable",
                    None,
                    Some(error.clone()),
                    now_ms,
                );
                Err(TriggerError::AgentUnavailable(error))
            }
            None => {
                let error = format!("agent '{}' no longer exists", definition.agent_id);
                self.record_outcome(
                    &definition.id,
                    source,
                    "agent_unavailable",
                    None,
                    Some(error.clone()),
                    now_ms,
                );
                Err(TriggerError::AgentUnavailable(error))
            }
        }
    }

    /// Busy = any task this trigger created is still active. Terminal ids
    /// are pruned (persisted) opportunistically so the list stays bounded.
    fn agent_busy(&self, definition: &TriggerDefinition) -> bool {
        if definition.in_flight_task_ids.is_empty() {
            return false;
        }
        let active: Vec<String> = definition
            .in_flight_task_ids
            .iter()
            .filter(|task_id| self.tasks.task_active(task_id))
            .cloned()
            .collect();
        if active.len() != definition.in_flight_task_ids.len() {
            let _ = self.store.update(&definition.id, |def| {
                let keep: HashSet<&str> = active.iter().map(String::as_str).collect();
                def.in_flight_task_ids.retain(|t| keep.contains(t.as_str()));
                Ok(())
            });
        }
        !active.is_empty()
    }

    fn render(
        &self,
        definition: &TriggerDefinition,
        agent: &ResolvedAgent,
        payload: &Value,
        now_ms: i64,
    ) -> String {
        render(
            &definition.prompt_template,
            &TemplateCtx {
                agent_id: &agent.id,
                agent_name: &agent.name,
                trigger_id: &definition.id,
                kind: definition.kind.as_str(),
                timestamp_ms: now_ms,
                payload,
            },
        )
    }

    fn record_outcome(
        &self,
        id: &str,
        source: &str,
        outcome: &str,
        task_id: Option<String>,
        error: Option<String>,
        now_ms: i64,
    ) {
        let _ = self.store.update(id, |def| {
            def.record_fire(now_ms, source, outcome, task_id, error);
            Ok(())
        });
    }
}

/// Spawn the background scheduler: restart catch-up once immediately, then
/// a tick every 5s until `shutdown` flips. Registration is the parent
/// slice's one-line hunk in `main.rs` (see module docs there).
pub fn spawn_scheduler(
    service: Arc<TriggerService>,
    shutdown: Arc<AtomicBool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let caught_up = service.catch_up(crate::now_ms());
        if !caught_up.is_empty() {
            tracing::info!(
                count = caught_up.len(),
                "trigger catch-up fired overdue triggers"
            );
        }
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if shutdown.load(Ordering::SeqCst) {
                break;
            }
            let outcomes = service.tick(crate::now_ms());
            for outcome in &outcomes {
                if outcome.disposition == "error" {
                    tracing::warn!(
                        trigger_id = %outcome.trigger_id,
                        error = %outcome.error.as_deref().unwrap_or_default(),
                        "scheduled trigger fire failed"
                    );
                }
            }
        }
    })
}

fn validate_webhook_secret(secret: &str) -> Result<(), TriggerError> {
    if secret.chars().count() < MIN_WEBHOOK_SECRET_LEN {
        return Err(TriggerError::Invalid(format!(
            "webhook secret must be at least {MIN_WEBHOOK_SECRET_LEN} characters"
        )));
    }
    Ok(())
}

fn generate_secret() -> String {
    // 64 hex chars from two UUIDs; the plaintext is returned once and only
    // its SHA-256 hash is persisted.
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

fn webhook_payload(body: &[u8]) -> Value {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(_)) => serde_json::from_slice(body).unwrap_or(Value::Null),
        Ok(other) => serde_json::json!({ "value": other }),
        Err(_) => serde_json::json!({
            "raw": String::from_utf8_lossy(body).chars().take(2_000).collect::<String>()
        }),
    }
}

#[cfg(test)]
pub(crate) mod fakes {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;

    #[derive(Debug, Clone)]
    pub struct FakeAgents {
        pub inner: Arc<Mutex<HashMap<String, ResolvedAgent>>>,
    }

    impl FakeAgents {
        pub fn new(agents: Vec<ResolvedAgent>) -> Self {
            Self {
                inner: Arc::new(Mutex::new(
                    agents.into_iter().map(|a| (a.id.clone(), a)).collect(),
                )),
            }
        }

        pub fn with_agent(id: &str, name: &str, enabled: bool) -> Self {
            Self::new(vec![ResolvedAgent {
                id: id.to_string(),
                name: name.to_string(),
                enabled,
            }])
        }

        pub fn remove(&self, id: &str) {
            self.inner.lock().unwrap().remove(id);
        }

        pub fn set_enabled(&self, id: &str, enabled: bool) {
            if let Some(agent) = self.inner.lock().unwrap().get_mut(id) {
                agent.enabled = enabled;
            }
        }
    }

    impl AgentResolver for FakeAgents {
        fn resolve(&self, agent_id: &str) -> Option<ResolvedAgent> {
            self.inner.lock().unwrap().get(agent_id).cloned()
        }
    }

    #[derive(Debug, Clone, Default)]
    pub struct FakeTasks {
        pub created: Arc<Mutex<Vec<NewTask>>>,
        pub created_ids: Arc<Mutex<Vec<String>>>,
        pub active: Arc<Mutex<HashSet<String>>>,
        pub fail_next: Arc<Mutex<bool>>,
    }

    impl FakeTasks {
        pub fn finish(&self, task_id: &str) {
            self.active.lock().unwrap().remove(task_id);
        }

        pub fn last_prompt(&self) -> String {
            self.created
                .lock()
                .unwrap()
                .last()
                .map(|t| t.prompt.clone())
                .unwrap_or_default()
        }

        pub fn count(&self) -> usize {
            self.created.lock().unwrap().len()
        }
    }

    impl TaskCreator for FakeTasks {
        fn create_task(&self, request: NewTask) -> Result<String, String> {
            if std::mem::take(&mut *self.fail_next.lock().unwrap()) {
                return Err("task path unavailable".to_string());
            }
            let id = format!("task-{}", self.created_ids.lock().unwrap().len() + 1);
            self.created.lock().unwrap().push(request);
            self.created_ids.lock().unwrap().push(id.clone());
            self.active.lock().unwrap().insert(id.clone());
            Ok(id)
        }

        fn task_active(&self, task_id: &str) -> bool {
            self.active.lock().unwrap().contains(task_id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::triggers::security::{hash_secret, hex_decode, hmac_sha256_hex};
    use crate::triggers::store::TriggerStore;
    use fakes::{FakeAgents, FakeTasks};
    use serde_json::json;
    use std::path::PathBuf;

    fn temp_project(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("haru-triggers-svc-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn service(tag: &str) -> (PathBuf, TriggerService, FakeAgents, FakeTasks) {
        let dir = temp_project(tag);
        let agents = FakeAgents::with_agent("byte", "Byte", true);
        let tasks = FakeTasks::default();
        let svc = TriggerService::new(
            Arc::new(TriggerStore::new(&dir)),
            Arc::new(agents.clone()),
            Arc::new(tasks.clone()),
        );
        (dir, svc, agents, tasks)
    }

    fn manual_input(dir: &Path) -> CreateTrigger {
        CreateTrigger {
            id: None,
            name: None,
            agent_id: "byte".to_string(),
            kind: Some("manual".to_string()),
            secret: None,
            webhook_secret_ref: None,
            schedule: None,
            schedule_cron: None,
            prompt_template: Some("Hi {{agent_name}}: {{payload.msg}}".to_string()),
            enabled: Some(true),
            concurrency: None,
            dir: Some(dir.to_string_lossy().to_string()),
            task_kind: None,
            apply: None,
            model: None,
            gate: None,
        }
    }

    #[test]
    fn roster_resolver_knows_the_roster() {
        let resolver = RosterAgentResolver;
        let byte = resolver.resolve("byte").expect("byte");
        assert_eq!(byte.name, "Byte");
        assert!(byte.enabled);
        assert!(resolver.resolve("nobody").is_none());
    }

    #[test]
    fn create_validates_agent_secret_schedule_and_prompt() {
        let (dir, svc, _agents, _tasks) = service("validate");
        // Unknown agent.
        let mut input = manual_input(&dir);
        input.agent_id = "ghost".to_string();
        assert!(matches!(
            svc.create(input.clone(), 1_000),
            Err(TriggerError::AgentUnavailable(_))
        ));
        // Empty prompt.
        input = manual_input(&dir);
        input.prompt_template = Some("  ".to_string());
        assert!(svc.create(input, 1_000).is_err());
        // Webhook without a usable secret length.
        input = manual_input(&dir);
        input.kind = Some("webhook".into());
        input.secret = Some("short".into());
        assert!(svc.create(input.clone(), 1_000).is_err());
        // Webhook with a good secret: only the hash is stored.
        input.secret = Some("a-very-long-webhook-secret".into());
        let (def, generated) = svc.create(input, 1_000).unwrap();
        assert!(generated.is_none());
        assert_eq!(
            def.secret_hash.as_deref(),
            Some(hash_secret("a-very-long-webhook-secret").as_str())
        );
        // Schedule without a spec / with a bad cron.
        input = manual_input(&dir);
        input.kind = Some("schedule".into());
        assert!(svc.create(input.clone(), 1_000).is_err());
        input.schedule = Some(ScheduleSpec::Cron {
            expr: "bogus".into(),
        });
        assert!(svc.create(input.clone(), 1_000).is_err());
        input.schedule = Some(ScheduleSpec::Interval { every_ms: 60_000 });
        let (def, _) = svc.create(input, 1_000).unwrap();
        assert_eq!(def.next_due_at_ms, Some(61_000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_fire_renders_the_prompt_into_the_task() {
        let (dir, svc, _a, tasks) = service("manual");
        let (def, _) = svc.create(manual_input(&dir), 1_000).unwrap();
        let outcome = svc
            .fire_manual(&def.id, json!({"msg": "deploy"}), 2_000)
            .unwrap();
        assert_eq!(outcome.disposition, "fired");
        assert_eq!(tasks.count(), 1);
        assert_eq!(tasks.last_prompt(), "Hi Byte: deploy");
        let after = svc.get(&def.id).unwrap();
        assert_eq!(after.last_fired_at_ms, Some(2_000));
        assert_eq!(after.in_flight_task_ids.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_trigger_and_missing_agent_never_create_tasks() {
        let (dir, svc, agents, tasks) = service("disabled");
        let mut input = manual_input(&dir);
        input.enabled = Some(false);
        let (def, _) = svc.create(input, 1_000).unwrap();
        assert!(matches!(
            svc.fire_manual(&def.id, json!({}), 2_000),
            Err(TriggerError::Disabled(_))
        ));
        assert_eq!(tasks.count(), 0);

        // Agent deleted after creation: fire fails, no task, outcome audited.
        let (def2, _) = svc.create(manual_input(&dir), 1_000).unwrap();
        agents.remove("byte");
        assert!(matches!(
            svc.fire_manual(&def2.id, json!({}), 2_000),
            Err(TriggerError::AgentUnavailable(_))
        ));
        assert_eq!(tasks.count(), 0);
        let after = svc.get(&def2.id).unwrap();
        assert_eq!(
            after.recent_fires.last().unwrap().outcome,
            "agent_unavailable"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn webhook_headers(secret_hash: &str, ts: i64, delivery: &str, body: &[u8]) -> WebhookRequest {
        let key = hex_decode(secret_hash).unwrap();
        let mut msg = ts.to_string().into_bytes();
        msg.push(b'.');
        msg.extend_from_slice(body);
        WebhookRequest {
            signature: Some(format!("sha256={}", hmac_sha256_hex(&key, &msg))),
            timestamp: Some(ts.to_string()),
            delivery_id: Some(delivery.to_string()),
            presented_secret: None,
        }
    }

    #[test]
    fn webhook_accepts_valid_rejects_invalid_and_replays() {
        let (dir, svc, _a, tasks) = service("webhook");
        let mut input = manual_input(&dir);
        input.kind = Some("webhook".into());
        input.secret = Some("a-very-long-webhook-secret".into());
        input.prompt_template = Some("event {{payload.action}}".to_string());
        let (def, _) = svc.create(input, 1_000).unwrap();
        let hash = def.secret_hash.clone().unwrap();
        let now = 1_700_000_000_000i64;
        let body = br#"{"action":"opened"}"#;

        // Bad signature: no task.
        let mut bad = webhook_headers(&hash, now, "d-bad", body);
        bad.signature = Some(format!("sha256={}", "0".repeat(64)));
        assert!(matches!(
            svc.fire_webhook(&def.id, &bad, body, now),
            Err(TriggerError::BadSignature(_))
        ));
        assert_eq!(tasks.count(), 0);

        // Tampered body under a valid-looking signature: no task.
        let headers = webhook_headers(&hash, now, "d-1", body);
        assert!(matches!(
            svc.fire_webhook(&def.id, &headers, br#"{"action":"closed"}"#, now),
            Err(TriggerError::BadSignature(_))
        ));
        assert_eq!(tasks.count(), 0);

        // Valid fire.
        let outcome = svc.fire_webhook(&def.id, &headers, body, now).unwrap();
        assert_eq!(outcome.disposition, "fired");
        assert_eq!(tasks.count(), 1);
        assert_eq!(tasks.last_prompt(), "event opened");

        // Exact replay (same delivery + signature): rejected, no new task.
        assert!(matches!(
            svc.fire_webhook(&def.id, &headers, body, now),
            Err(TriggerError::Replay(_))
        ));
        assert_eq!(tasks.count(), 1);

        // New delivery id + fresh timestamp + valid signature: accepted.
        let later = now + 1_000;
        // (agent is busy with the first task; finish it so this can fire)
        let first_task = outcome.task_id.clone().unwrap();
        tasks.finish(&first_task);
        let headers2 = webhook_headers(&hash, later, "d-2", body);
        let outcome2 = svc.fire_webhook(&def.id, &headers2, body, later).unwrap();
        assert_eq!(outcome2.disposition, "fired");
        assert_eq!(tasks.count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn schedule_fires_exactly_once_per_slot() {
        let (dir, svc, _a, tasks) = service("once");
        let mut input = manual_input(&dir);
        input.kind = Some("schedule".into());
        input.schedule = Some(ScheduleSpec::Interval { every_ms: 60_000 });
        let (def, _) = svc.create(input, 0).unwrap();
        assert_eq!(def.next_due_at_ms, Some(60_000));

        // Before due: nothing.
        assert!(svc.tick(59_999).is_empty());
        // At due: one task. (Finish it immediately so later slots can fire.)
        let outcomes = svc.tick(60_000);
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].disposition, "fired");
        // Same instant again (double tick / racing scheduler): no refire.
        assert!(svc.tick(60_000).iter().all(|o| o.disposition != "fired"));
        assert_eq!(tasks.count(), 1);
        let after = svc.get(&def.id).unwrap();
        assert_eq!(after.next_due_at_ms, Some(120_000));
        assert_eq!(after.claimed_due_at_ms, Some(60_000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gate_decisions_cover_baseline_change_budget_and_errors() {
        assert_eq!(decide_gate(None, Some("a"), 0, 4), GateDecision::Baseline);
        assert_eq!(
            decide_gate(Some("a"), Some("a"), 0, 4),
            GateDecision::Unchanged
        );
        assert_eq!(
            decide_gate(Some("a"), Some("b"), 0, 4),
            GateDecision::Changed
        );
        assert_eq!(
            decide_gate(Some("a"), Some("b"), 4, 4),
            GateDecision::BudgetExhausted
        );
        assert_eq!(
            decide_gate(Some("a"), None, 0, 4),
            GateDecision::ProbeFailed
        );
    }

    #[test]
    fn a_gated_schedule_wakes_only_when_the_file_changes() {
        let (dir, svc, _agents, tasks) = service("gate");
        let watched = dir.join("watched.txt");
        std::fs::write(&watched, "one").unwrap();
        let mut input = manual_input(&dir);
        input.kind = Some("schedule".into());
        input.schedule = Some(ScheduleSpec::Interval { every_ms: 60_000 });
        input.gate = Some(TriggerGate {
            kind: "file-hash".into(),
            target: "watched.txt".into(),
            wake_budget_per_day: 4,
            ..Default::default()
        });
        let (def, _) = svc.create(input, 0).unwrap();

        // First due slot is a baseline: no task.
        assert!(svc.tick(60_000).is_empty());
        assert_eq!(tasks.count(), 0);
        assert!(svc.get(&def.id).unwrap().gate.unwrap().last_value.is_some());

        // Unchanged: still no task.
        assert!(svc.tick(120_000).is_empty());
        assert_eq!(tasks.count(), 0);

        // Changed: exactly one task, one wake counted.
        std::fs::write(&watched, "two").unwrap();
        let outcomes = svc.tick(180_000);
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].disposition, "fired");
        assert_eq!(tasks.count(), 1);
        assert_eq!(svc.get(&def.id).unwrap().gate.unwrap().wakes_today, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restart_catch_up_fires_overdue_once_not_a_storm() {
        let (dir, svc, agents, tasks) = service("catchup");
        let mut input = manual_input(&dir);
        input.kind = Some("schedule".into());
        input.schedule = Some(ScheduleSpec::Interval { every_ms: 60_000 });
        let (def, _) = svc.create(input, 0).unwrap();

        // Simulate a restart long after the slot: fresh service + store over
        // the same data dir, with the agent's task slate clean.
        let restarted = TriggerService::new(
            Arc::new(TriggerStore::new(&dir)),
            Arc::new(agents.clone()),
            Arc::new(tasks.clone()),
        );
        let outcomes = restarted.catch_up(600_000);
        let fired: Vec<_> = outcomes
            .iter()
            .filter(|o| o.trigger_id == def.id && o.disposition == "fired")
            .collect();
        assert_eq!(fired.len(), 1, "exactly one catch-up fire expected");
        assert_eq!(tasks.count(), 1);
        // Missed slots are collapsed: next due is the first slot after now.
        assert_eq!(
            restarted.get(&def.id).unwrap().next_due_at_ms,
            Some(660_000)
        );
        // A second catch-up at the same instant fires nothing new.
        let again = restarted.catch_up(600_000);
        assert!(again.iter().all(|o| o.disposition != "fired"));
        assert_eq!(tasks.count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skip_drops_while_busy_queue_holds_and_drains() {
        let (dir, svc, _a, tasks) = service("concurrency");

        // --- skip ---
        let mut skip_input = manual_input(&dir);
        skip_input.concurrency = None; // exercises the Skip default
        let (skip_def, _) = svc.create(skip_input, 0).unwrap();
        let first = svc
            .fire_manual(&skip_def.id, json!({"msg": "one"}), 1_000)
            .unwrap();
        assert_eq!(first.disposition, "fired");
        let skipped = svc
            .fire_manual(&skip_def.id, json!({"msg": "two"}), 2_000)
            .unwrap();
        assert_eq!(skipped.disposition, "skipped_busy");
        assert_eq!(tasks.count(), 1);

        // --- queue ---
        let mut queue_input = manual_input(&dir);
        queue_input.concurrency = Some(Concurrency::Queue);
        let (queue_def, _) = svc.create(queue_input, 0).unwrap();
        let q1 = svc
            .fire_manual(&queue_def.id, json!({"msg": "first"}), 1_000)
            .unwrap();
        assert_eq!(q1.disposition, "fired");
        let q2 = svc
            .fire_manual(&queue_def.id, json!({"msg": "second"}), 2_000)
            .unwrap();
        assert_eq!(q2.disposition, "queued");
        assert_eq!(q2.pending_count, Some(1));
        assert_eq!(tasks.count(), 2);
        // Persisted: survives a reopen.
        assert_eq!(svc.get(&queue_def.id).unwrap().pending_fires.len(), 1);

        // While busy a tick must not drain.
        assert!(svc
            .tick(3_000)
            .iter()
            .all(|o| !(o.trigger_id == queue_def.id && o.disposition == "fired")));
        assert_eq!(tasks.count(), 2);

        // Agent frees up: next tick drains exactly the held fire.
        tasks.finish(&q1.task_id.unwrap());
        let drained = svc.tick(4_000);
        assert!(drained
            .iter()
            .any(|o| o.trigger_id == queue_def.id && o.disposition == "fired"));
        assert_eq!(tasks.count(), 3);
        assert_eq!(tasks.last_prompt(), "Hi Byte: second");
        assert!(svc.get(&queue_def.id).unwrap().pending_fires.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn schedule_with_deleted_agent_consumes_the_slot_without_a_task() {
        let (dir, svc, agents, tasks) = service("deleted-agent");
        let mut input = manual_input(&dir);
        input.kind = Some("schedule".into());
        input.schedule = Some(ScheduleSpec::Interval { every_ms: 60_000 });
        let (def, _) = svc.create(input, 0).unwrap();
        agents.remove("byte");
        let outcomes = svc.tick(60_000);
        assert_eq!(tasks.count(), 0);
        assert!(outcomes.iter().any(|o| o.disposition == "error"));
        // Slot consumed (no retry storm at the same instant).
        let after = svc.get(&def.id).unwrap();
        assert_eq!(after.next_due_at_ms, Some(120_000));
        assert!(svc.tick(60_000).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_creation_failure_is_recorded_and_for_manual_fire_surfaced() {
        let (dir, svc, _a, tasks) = service("taskfail");
        let (def, _) = svc.create(manual_input(&dir), 0).unwrap();
        *tasks.fail_next.lock().unwrap() = true;
        assert!(matches!(
            svc.fire_manual(&def.id, json!({}), 1_000),
            Err(TriggerError::TaskCreate(_))
        ));
        let after = svc.get(&def.id).unwrap();
        assert_eq!(after.recent_fires.last().unwrap().outcome, "task_error");
        assert!(after.last_fired_at_ms.is_none());
        // The next attempt can succeed.
        let ok = svc.fire_manual(&def.id, json!({}), 2_000).unwrap();
        assert_eq!(ok.disposition, "fired");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persistence_round_trip_through_restart() {
        let (dir, svc, agents, tasks) = service("restart");
        let mut input = manual_input(&dir);
        input.kind = Some("schedule".into());
        input.schedule = Some(ScheduleSpec::Cron {
            expr: "0 9 * * *".into(),
        });
        input.prompt_template = Some("daily {{agent_name}}".into());
        let (def, _) = svc.create(input, 1_704_067_200_000).unwrap(); // 2024-01-01T00:00Z
        assert_eq!(def.next_due_at_ms, Some(1_704_099_600_000)); // 09:00Z

        let restarted = TriggerService::new(
            Arc::new(TriggerStore::new(&dir)),
            Arc::new(agents.clone()),
            Arc::new(tasks.clone()),
        );
        let loaded = restarted.get(&def.id).unwrap();
        assert_eq!(loaded, def);
        assert_eq!(restarted.list().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
