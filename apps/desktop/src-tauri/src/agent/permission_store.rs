//! Saved permission rules (user-persisted allow/deny) enforced against the
//! user-global DB (`permission_rules` table).
//!
//! Also hosts the process-wide app-handle registry: Tauri commands in this
//! module (and in `crate::provider_store`) have no `AppHandle` argument in
//! their public contract, so the harness registers the handle on session
//! start and DB access resolves through it.

use rusqlite::params;
use std::sync::OnceLock;
use tauri::AppHandle;

/// Effect of a persisted permission rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    Allow,
    Deny,
}

/// Outcome of matching a call against the saved rules, distinguishing "a rule
/// said allow" from "no rule matched". The tool gate needs the difference:
/// only an explicit `allow` rule may skip the interactive approval prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleEffect {
    Deny,
    Allow,
    None,
}

static GLOBAL_APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

/// Register the app handle used for global-DB access. Called by the harness
/// on session start; idempotent.
pub fn register_app_handle(app: AppHandle) {
    let _ = GLOBAL_APP_HANDLE.set(app);
}

/// The registered app handle, if any.
pub(crate) fn app_handle() -> Option<&'static AppHandle> {
    GLOBAL_APP_HANDLE.get()
}

/// Evaluate a tool call against the persisted rules.
///
/// All rules are read from the global DB; the last matching rule (by
/// insertion order = `created_at`) wins. A winning `deny` yields `Deny`,
/// anything else (including no rules or DB errors) yields `Allow`. Wildcard
/// matching is case-insensitive: `*` matches any run, `?` one character.
///
/// Prefer `evaluate_tool_rules` in new code: it distinguishes "allowed by a
/// rule" from "no rule matched" and reports read errors instead of treating
/// them as permission.
pub fn check_tool_permission(action: &str, resource: &str) -> PermissionDecision {
    match evaluate_tool_rules(action, resource) {
        Ok(RuleEffect::Deny) => PermissionDecision::Deny,
        _ => PermissionDecision::Allow,
    }
}

/// Evaluate a tool call against the persisted rules, surfacing read errors.
///
/// Same last-match-wins semantics as `check_tool_permission`, but a DB/handle
/// failure is returned as `Err` instead of being reported as "allowed": the
/// tool gate treats that as a denial (fail closed - a gate that fails open is
/// worse than no gate).
pub fn evaluate_tool_rules(action: &str, resource: &str) -> Result<RuleEffect, String> {
    let app = app_handle().ok_or_else(|| {
        "HARU app handle not initialized - cannot read permission rules".to_string()
    })?;
    let conn = crate::db::get_global_db_connection(app)?;
    let mut stmt = conn
        .prepare("SELECT action, resource, effect FROM permission_rules ORDER BY created_at ASC, rowid ASC")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;

    let mut last_effect: Option<String> = None;
    for row in rows.flatten() {
        let (rule_action, rule_resource, effect) = row;
        if crate::agent::permissions::wildcard_match(&rule_action, action)
            && crate::agent::permissions::wildcard_match(&rule_resource, resource)
        {
            last_effect = Some(effect);
        }
    }

    match last_effect.as_deref() {
        Some(effect) if effect.eq_ignore_ascii_case("deny") => Ok(RuleEffect::Deny),
        Some(effect) if effect.eq_ignore_ascii_case("allow") => Ok(RuleEffect::Allow),
        _ => Ok(RuleEffect::None),
    }
}

/// Tauri commands for managing saved permission rules.
pub mod commands {
    use super::*;

    fn db_conn() -> Result<crate::db::DbPooledConn, String> {
        let app = app_handle().ok_or_else(|| "HARU app handle not initialized".to_string())?;
        crate::db::get_global_db_connection(app)
    }

    /// Upsert a rule keyed by `(action, resource)`; `effect` is "allow"|"deny".
    #[tauri::command]
    pub async fn permission_save_rule(
        action: String,
        resource: String,
        effect: String,
    ) -> Result<serde_json::Value, String> {
        tauri::async_runtime::spawn_blocking(move || {
            let effect_norm = effect.trim().to_lowercase();
            if effect_norm != "allow" && effect_norm != "deny" {
                return Err(format!(
                    "effect must be 'allow' or 'deny', got '{}'",
                    effect
                ));
            }
            let id = format!("{}-{}", action, resource);
            let now = chrono::Utc::now().timestamp_millis();
            let conn = db_conn()?;
            conn.execute(
                "INSERT INTO permission_rules (id, action, resource, effect, scope, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'global', ?5)
                 ON CONFLICT(id) DO UPDATE SET effect = excluded.effect, created_at = excluded.created_at",
                params![id, action, resource, effect_norm, now],
            )
            .map_err(|e| e.to_string())?;
            Ok(serde_json::json!({
                "id": id,
                "action": action,
                "resource": resource,
                "effect": effect_norm,
                "created_at": now,
            }))
        })
        .await
        .map_err(|e| format!("permission_save_rule join failed: {}", e))?
    }

    /// List all saved rules, oldest first.
    #[tauri::command]
    pub async fn permission_list_rules() -> Result<Vec<serde_json::Value>, String> {
        tauri::async_runtime::spawn_blocking(move || {
            let conn = db_conn()?;
            let mut stmt = conn
                .prepare(
                    "SELECT id, action, resource, effect, created_at
                     FROM permission_rules ORDER BY created_at ASC, rowid ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(serde_json::json!({
                        "id": row.get::<_, String>(0)?,
                        "action": row.get::<_, String>(1)?,
                        "resource": row.get::<_, String>(2)?,
                        "effect": row.get::<_, String>(3)?,
                        "created_at": row.get::<_, i64>(4)?,
                    }))
                })
                .map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(|e| e.to_string())?);
            }
            Ok(out)
        })
        .await
        .map_err(|e| format!("permission_list_rules join failed: {}", e))?
    }

    /// Remove the rule for `(action, resource)`.
    #[tauri::command]
    pub async fn permission_remove_rule(action: String, resource: String) -> Result<(), String> {
        tauri::async_runtime::spawn_blocking(move || {
            let id = format!("{}-{}", action, resource);
            let conn = db_conn()?;
            conn.execute("DELETE FROM permission_rules WHERE id = ?1", params![id])
                .map_err(|e| e.to_string())?;
            Ok(())
        })
        .await
        .map_err(|e| format!("permission_remove_rule join failed: {}", e))?
    }
}
