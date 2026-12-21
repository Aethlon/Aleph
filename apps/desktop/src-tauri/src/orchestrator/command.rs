use crate::orchestrator::events::OrchestratorEmit;
use crate::orchestrator::execution_loop::{run_execution_loop, ExecutionLoopConfig};
use crate::retrieval::planner::ExecutionPlan;
use crate::validator::ValidationProfile;
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::AppHandle;
use tauri::Emitter;

static TASK_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Spawns the orchestrator execution loop in a background thread and returns
/// a `task_id` immediately. Progress events are emitted as Tauri events under
/// `orchestrator:<task_id>` so the frontend can listen for real-time updates.
#[tauri::command]
pub async fn run_orchestrated_plan(
    app_handle: AppHandle,
    sandbox_root: String,
    plan: ExecutionPlan,
    patch_content: Option<String>,
    custom_command: Option<String>,
) -> Result<u64, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let task_id = TASK_COUNTER.fetch_add(1, Ordering::SeqCst);

        let event_prefix = format!("orchestrator:{}", task_id);

        let config = ExecutionLoopConfig {
            sandbox_root,
            validation_profile: ValidationProfile::Build,
            max_retries: 3,
            patch_content,
            custom_command,
            app_handle: Some(app_handle.clone()),
        };

        std::thread::spawn(move || {
            let mut plan = plan;

            let app_for_error = app_handle.clone();
            let event_prefix_for_error = event_prefix.clone();

            let emit = move |event: OrchestratorEmit| {
                let payload = serde_json::to_value(&event).unwrap_or_default();
                let _ = app_handle.emit(&event_prefix, payload);
            };

            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_execution_loop(&mut plan, &config, emit)
            }));

            if let Ok(ref loop_result) = result {
                if let Ok(mem_conn) = crate::memory::schema::get_memory_db_connection(&app_for_error, &config.sandbox_root) {
                    let steps_json = serde_json::to_string(&plan.steps).unwrap_or_default();
                    let plan_id = uuid::Uuid::new_v4().to_string();
                    let now = chrono::Utc::now().timestamp_millis();
                    let plan_goal = format!("task: {}", plan.stop_condition);
                    let _ = mem_conn.execute(
                        "INSERT INTO plans (id, goal, task_type, steps, risk, verification, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        rusqlite::params![plan_id, plan_goal, "orchestrated", steps_json, "medium", "[]", now],
                    );

                    for record in &loop_result.step_records {
                        let exec_id = uuid::Uuid::new_v4().to_string();
                        let _ = mem_conn.execute(
                            "INSERT INTO execution_records (id, session_id, tool_name, duration_ms, success, error_message, input_summary, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                            rusqlite::params![
                                exec_id,
                                format!("task-{}", task_id),
                                format!("{:?}", record.step.kind),
                                0_i64,
                                if record.result.success { 1_i64 } else { 0_i64 },
                                record.result.error.as_deref(),
                                format!("{:?}", record.step),
                                now,
                            ],
                        );
                    }
                }
            }

            if let Err(panic) = result {
                let msg = panic.downcast_ref::<String>()
                    .map(|s| s.as_str())
                    .or_else(|| panic.downcast_ref::<&str>().copied())
                    .unwrap_or("unknown panic");
                let error_event = serde_json::json!({
                    "type": "FatalError",
                    "payload": { "message": format!("Orchestrator thread panicked: {}", msg) }
                });
                let _ = app_for_error.emit(&event_prefix_for_error, error_event);
            }
        });

        Ok(task_id)
    })
    .await
    .map_err(|e| format!("run_orchestrated_plan join failed: {}", e))?
}
