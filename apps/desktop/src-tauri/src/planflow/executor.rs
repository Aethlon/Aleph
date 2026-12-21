//! Planflow executor: runs a plan's steps as sequential shell commands in the
//! project dir. Each run is recorded under the project's planflow dir
//! (`runs/<run_id>.json`) and progress is emitted on the `planflow.*` and
//! `agent-stream:planflow_step` event namespaces. A lightweight, independent
//! runner - intentionally not wired into the swarm sub-agent machinery.

use serde::{Deserialize, Serialize};
use std::time::Instant;
use tauri::AppHandle;

use super::haru_dir_for_app;
use crate::event_bus::publish;

const DEFAULT_TIMEOUT_SECS: u64 = 600;

/// Executor entry point. All state is local; no session registry involved.
pub struct PlanflowExecutor;

/// One plan step as supplied by the caller.
#[derive(Debug, Clone, Deserialize)]
pub struct PlanStep {
    pub id: String,
    pub description: Option<String>,
    pub command: Option<String>,
    pub timeout_ms: Option<u64>,
}

/// Per-step outcome persisted in the run record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepResult {
    pub step_id: String,
    pub description: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub output: String,
    pub error: Option<String>,
}

/// Full execution record, written under
/// `{app_data}/projects/<hash>/planflow/runs/<run_id>.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub run_id: String,
    pub dir: String,
    pub on_error: String,
    pub started_at_ms: u64,
    pub ended_at_ms: Option<u64>,
    pub duration_ms: u64,
    pub steps_total: usize,
    pub steps_ok: usize,
    pub steps_failed: usize,
    pub steps_skipped: usize,
    pub steps: Vec<StepResult>,
}

impl PlanflowExecutor {
    /// Parse the plan, persist the run record, run each step in order, and
    /// return the run_id. `on_error` applies the plan-level policy on a failed
    /// step: "continue" keeps going, anything else (default "stop") halts the
    /// run. Best-effort everywhere - never panics.
    pub fn execute(
        app_handle: &AppHandle,
        dir: &str,
        plan_json: &str,
        on_error: Option<&str>,
    ) -> Result<String, String> {
        let steps = parse_plan(plan_json)?;
        let on_error = on_error.unwrap_or("stop").to_string();
        let run_id = uuid::Uuid::new_v4().to_string();
        let started_at_ms = chrono::Utc::now().timestamp_millis() as u64;
        let start = Instant::now();

        let mut record = RunRecord {
            run_id: run_id.clone(),
            dir: dir.to_string(),
            on_error: on_error.clone(),
            started_at_ms,
            ended_at_ms: None,
            duration_ms: 0,
            steps_total: steps.len(),
            steps_ok: 0,
            steps_failed: 0,
            steps_skipped: 0,
            steps: Vec::with_capacity(steps.len()),
        };

        let mut continue_after_error = false;
        for step in &steps {
            if continue_after_error {
                record.steps_skipped += 1;
                record.steps.push(StepResult {
                    step_id: step.id.clone(),
                    description: step.description.clone().unwrap_or_default(),
                    status: "skipped".to_string(),
                    exit_code: None,
                    duration_ms: 0,
                    output: String::new(),
                    error: Some("previous step failed (on_error=stop)".to_string()),
                });
                continue;
            }

            let result = run_step(dir, &run_id, step);
            match result.status.as_str() {
                "ok" => record.steps_ok += 1,
                "failed" => record.steps_failed += 1,
                _ => record.steps_skipped += 1,
            }
            let failed = result.status == "failed";
            record.steps.push(result);

            if failed && !continue_with_policy(&on_error) {
                continue_after_error = true;
            }
        }

        record.duration_ms = start.elapsed().as_millis() as u64;
        record.ended_at_ms = Some(chrono::Utc::now().timestamp_millis() as u64);
        write_record(app_handle, dir, &run_id, &record);

        publish(
            "planflow.run.finished",
            serde_json::json!({
                "run_id": run_id,
                "dir": dir,
                "on_error": on_error,
                "steps_total": record.steps_total,
                "steps_ok": record.steps_ok,
                "steps_failed": record.steps_failed,
                "steps_skipped": record.steps_skipped,
                "duration_ms": record.duration_ms,
            }),
        );

        Ok(record.run_id)
    }
}

fn run_step(dir: &str, run_id: &str, step: &PlanStep) -> StepResult {
    let description = step.description.clone().unwrap_or_default();
    let step_started_at = Instant::now();

    let Some(command) = step.command.clone().filter(|c| !c.trim().is_empty()) else {
        return StepResult {
            step_id: step.id.clone(),
            description,
            status: "skipped".to_string(),
            exit_code: None,
            duration_ms: 0,
            output: String::new(),
            error: Some("step has no command".to_string()),
        };
    };

    publish(
        "planflow.step.started",
        serde_json::json!({
            "run_id": run_id,
            "step_id": step.id,
            "description": description,
            "command": command,
        }),
    );
    publish(
        "agent-stream:planflow_step",
        serde_json::json!({
            "type": "planflow_step",
            "event": "started",
            "run_id": run_id,
            "step_id": step.id,
            "description": description,
            "command": command,
        }),
    );

    let timeout_secs = step
        .timeout_ms
        .map(|ms| (ms.max(1000) / 1000).max(1))
        .unwrap_or(DEFAULT_TIMEOUT_SECS);

    let result = tauri::async_runtime::block_on(crate::swarm::tools::run_command_captured(
        dir,
        &command,
        timeout_secs,
    ));

    let duration_ms = step_started_at.elapsed().as_millis() as u64;
    let step_result = match result {
        Ok(output) => {
            let exit_code = parse_exit_code(&output).unwrap_or(0);
            if exit_code == 0 {
                publish(
                    "planflow.step.finished",
                    serde_json::json!({
                        "run_id": run_id,
                        "step_id": step.id,
                        "exit_code": exit_code,
                        "duration_ms": duration_ms,
                        "output": output,
                    }),
                );
                publish(
                    "agent-stream:planflow_step",
                    serde_json::json!({
                        "type": "planflow_step",
                        "event": "finished",
                        "run_id": run_id,
                        "step_id": step.id,
                        "exit_code": exit_code,
                        "duration_ms": duration_ms,
                        "output": output,
                    }),
                );
                StepResult {
                    step_id: step.id.clone(),
                    description,
                    status: "ok".to_string(),
                    exit_code: Some(exit_code),
                    duration_ms,
                    output,
                    error: None,
                }
            } else {
                let error = format!("command exited with code {}", exit_code);
                emit_failed(
                    run_id,
                    step,
                    description.clone(),
                    duration_ms,
                    &output,
                    &error,
                    Some(exit_code),
                );
                StepResult {
                    step_id: step.id.clone(),
                    description,
                    status: "failed".to_string(),
                    exit_code: Some(exit_code),
                    duration_ms,
                    output,
                    error: Some(error),
                }
            }
        }
        Err(error) => {
            emit_failed(
                run_id,
                step,
                description.clone(),
                duration_ms,
                "",
                &error,
                None,
            );
            StepResult {
                step_id: step.id.clone(),
                description,
                status: "failed".to_string(),
                exit_code: None,
                duration_ms,
                output: String::new(),
                error: Some(error),
            }
        }
    };

    step_result
}

fn emit_failed(
    run_id: &str,
    step: &PlanStep,
    description: String,
    duration_ms: u64,
    output: &str,
    error: &str,
    exit_code: Option<i32>,
) {
    publish(
        "planflow.step.failed",
        serde_json::json!({
            "run_id": run_id,
            "step_id": step.id,
            "exit_code": exit_code,
            "duration_ms": duration_ms,
            "output": output,
            "error": error,
        }),
    );
    publish(
        "agent-stream:planflow_step",
        serde_json::json!({
            "type": "planflow_step",
            "event": "failed",
            "run_id": run_id,
            "step_id": step.id,
            "description": description,
            "exit_code": exit_code,
            "duration_ms": duration_ms,
            "output": output,
            "error": error,
        }),
    );
}

fn continue_with_policy(on_error: &str) -> bool {
    on_error.eq_ignore_ascii_case("continue")
}

/// Tolerant plan parse: steps may live at the top level or under `plan`.
fn parse_plan(plan_json: &str) -> Result<Vec<PlanStep>, String> {
    let root: serde_json::Value =
        serde_json::from_str(plan_json).map_err(|e| format!("invalid plan json: {}", e))?;
    let steps_value = root
        .get("steps")
        .or_else(|| root.get("plan").and_then(|p| p.get("steps")));
    let Some(steps) = steps_value.and_then(|s| s.as_array()) else {
        return Err("plan has no steps array".to_string());
    };
    steps
        .iter()
        .enumerate()
        .map(|(i, v)| {
            serde_json::from_value::<PlanStep>(v.clone())
                .map_err(|e| format!("step {} invalid: {}", i + 1, e))
        })
        .collect()
}

/// `run_captured_command` appends a trailing "Command exited with code N." line.
fn parse_exit_code(output: &str) -> Option<i32> {
    for line in output.lines().rev() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Command exited with code ") {
            return rest.trim_end_matches('.').parse::<i32>().ok();
        }
    }
    None
}

fn write_record(app_handle: &AppHandle, dir: &str, run_id: &str, record: &RunRecord) {
    let planflow = match haru_dir_for_app(app_handle, dir) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("planflow run record dir: {}", e);
            return;
        }
    };
    let runs = planflow.join("runs");
    if let Err(e) = std::fs::create_dir_all(&runs) {
        tracing::warn!("planflow runs dir: {}", e);
        return;
    }
    let json = match serde_json::to_string_pretty(record) {
        Ok(j) => j,
        Err(e) => {
            tracing::warn!("planflow run record serialize: {}", e);
            return;
        }
    };
    if let Err(e) = std::fs::write(runs.join(format!("{}.json", run_id)), json) {
        tracing::warn!("planflow run record write: {}", e);
    }
}
