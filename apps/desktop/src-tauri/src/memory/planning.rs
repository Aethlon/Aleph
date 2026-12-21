use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Plan {
    pub id: String,
    pub goal: String,
    pub task_type: String,
    pub steps: String,
    pub risk: Option<String>,
    pub verification: Option<String>,
    pub success_count: i64,
    pub failure_count: i64,
    pub last_used_at: Option<i64>,
    pub created_at: i64,
}

#[tauri::command]
pub async fn store_plan(
    app_handle: tauri::AppHandle,
    dir: String,
    goal: String,
    task_type: String,
    steps: String,
    risk: Option<String>,
    verification: Option<String>,
) -> Result<Plan, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Utc::now().timestamp_millis();
        conn.execute(
            "INSERT INTO plans (id, goal, task_type, steps, risk, verification, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, goal, task_type, steps, risk, verification, now],
        ).map_err(|e| e.to_string())?;
        Ok(Plan { id, goal, task_type, steps, risk, verification, success_count: 0, failure_count: 0, last_used_at: None, created_at: now })
    })
    .await
    .map_err(|e| format!("store_plan join failed: {}", e))?
}

/// Blocking core of [`find_similar_plans`].
pub fn find_similar_plans_sync(
    conn: &rusqlite::Connection,
    goal_text: &str,
    limit: usize,
) -> Result<Vec<Plan>, String> {
    let like = format!("%{}%", goal_text.to_lowercase());
    let lim = limit.clamp(1, 100) as i64;
    let mut stmt = conn.prepare(
        "SELECT id, goal, task_type, steps, risk, verification, success_count, failure_count, last_used_at, created_at FROM plans WHERE lower(goal) LIKE ?1 ORDER BY success_count DESC, last_used_at DESC LIMIT ?2"
    ).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![like, lim], |row| {
            Ok(Plan {
                id: row.get(0)?,
                goal: row.get(1)?,
                task_type: row.get(2)?,
                steps: row.get(3)?,
                risk: row.get(4)?,
                verification: row.get(5)?,
                success_count: row.get(6)?,
                failure_count: row.get(7)?,
                last_used_at: row.get(8)?,
                created_at: row.get(9)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut plans = Vec::new();
    for r in rows {
        plans.push(r.map_err(|e| e.to_string())?);
    }
    Ok(plans)
}

#[tauri::command]
pub async fn find_similar_plans(
    app_handle: tauri::AppHandle,
    dir: String,
    goal_text: String,
    limit: Option<usize>,
) -> Result<Vec<Plan>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        find_similar_plans_sync(&conn, &goal_text, limit.unwrap_or(5))
    })
    .await
    .map_err(|e| format!("find_similar_plans join failed: {}", e))?
}

/// Blocking core of [`list_plans`].
pub fn list_plans_sync(conn: &rusqlite::Connection, limit: usize) -> Result<Vec<Plan>, String> {
    let lim = limit.clamp(1, 200) as i64;
    let mut stmt = conn.prepare(
        "SELECT id, goal, task_type, steps, risk, verification, success_count, failure_count, last_used_at, created_at FROM plans ORDER BY last_used_at DESC, created_at DESC LIMIT ?1"
    ).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![lim], |row| {
            Ok(Plan {
                id: row.get(0)?,
                goal: row.get(1)?,
                task_type: row.get(2)?,
                steps: row.get(3)?,
                risk: row.get(4)?,
                verification: row.get(5)?,
                success_count: row.get(6)?,
                failure_count: row.get(7)?,
                last_used_at: row.get(8)?,
                created_at: row.get(9)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut plans = Vec::new();
    for r in rows {
        plans.push(r.map_err(|e| e.to_string())?);
    }
    Ok(plans)
}

#[tauri::command]
pub async fn list_plans(
    app_handle: tauri::AppHandle,
    dir: String,
    limit: Option<usize>,
) -> Result<Vec<Plan>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        list_plans_sync(&conn, limit.unwrap_or(50))
    })
    .await
    .map_err(|e| format!("list_plans join failed: {}", e))?
}

#[tauri::command]
pub async fn get_plan(
    app_handle: tauri::AppHandle,
    dir: String,
    plan_id: String,
) -> Result<Option<Plan>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let mut stmt = conn.prepare(
            "SELECT id, goal, task_type, steps, risk, verification, success_count, failure_count, last_used_at, created_at FROM plans WHERE id = ?1"
        ).map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![plan_id]).map_err(|e| e.to_string())?;
        if let Some(row) = rows.next().map_err(|e| e.to_string())? {
            Ok(Some(Plan {
                id: row.get(0).map_err(|e| e.to_string())?, goal: row.get(1).map_err(|e| e.to_string())?, task_type: row.get(2).map_err(|e| e.to_string())?, steps: row.get(3).map_err(|e| e.to_string())?,
                risk: row.get(4).map_err(|e| e.to_string())?, verification: row.get(5).map_err(|e| e.to_string())?, success_count: row.get(6).map_err(|e| e.to_string())?,
                failure_count: row.get(7).map_err(|e| e.to_string())?, last_used_at: row.get(8).map_err(|e| e.to_string())?, created_at: row.get(9).map_err(|e| e.to_string())?,
            }))
        } else { Ok(None) }
    })
    .await
    .map_err(|e| format!("get_plan join failed: {}", e))?
}

#[tauri::command]
pub async fn record_plan_outcome(
    app_handle: tauri::AppHandle,
    dir: String,
    plan_id: String,
    success: bool,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let now = chrono::Utc::now().timestamp_millis();
        if success {
            conn.execute("UPDATE plans SET success_count = success_count + 1, last_used_at = ?1 WHERE id = ?2", params![now, plan_id])
                .map_err(|e| e.to_string())?;
        } else {
            conn.execute("UPDATE plans SET failure_count = failure_count + 1, last_used_at = ?1 WHERE id = ?2", params![now, plan_id])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("record_plan_outcome join failed: {}", e))?
}

#[tauri::command]
pub async fn get_plan_count(app_handle: tauri::AppHandle, dir: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM plans", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        Ok(count as usize)
    })
    .await
    .map_err(|e| format!("get_plan_count join failed: {}", e))?
}
