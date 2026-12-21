use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostSummary {
    pub total_cost_usd: f64,
    pub total_tokens: usize,
    pub input_tokens: usize,
    pub output_tokens: usize,
    pub cached_tokens: usize,
    pub message_count: usize,
    pub avg_cost_per_message: f64,
    pub tool_calls_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetStatus {
    pub within_budget: bool,
    pub spent_usd: f64,
    pub remaining_usd: f64,
    pub spent_tokens: usize,
    pub remaining_tokens: usize,
    pub alert_triggered: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextUsageLogEntry {
    pub id: i64,
    pub session_id: Option<String>,
    pub message_index: Option<i64>,
    pub system_tokens: i64,
    pub dependency_map_tokens: i64,
    pub symbol_sig_tokens: i64,
    pub memory_tokens: i64,
    pub file_content_tokens: i64,
    pub conversation_tokens: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_tokens: i64,
    pub reasoning_tokens: i64,
    pub cost_usd: f64,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub retrieval_ms: i64,
    pub llm_ms: i64,
    pub total_ms: i64,
    pub tool_calls_count: i64,
    pub tool_calls_cost_usd: f64,
    pub answerability_score: f64,
    pub quality_score: f64,
    pub created_at: i64,
}

pub struct CostManager<'a> {
    conn: &'a Connection,
}

impl<'a> CostManager<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn record_usage(&self, entry: &ContextUsageLogEntry) -> Result<i64, String> {
        self.conn.execute(
            "INSERT INTO context_usage_log (
                session_id, message_index, system_tokens, dependency_map_tokens,
                symbol_sig_tokens, memory_tokens, file_content_tokens, conversation_tokens,
                input_tokens, output_tokens, cached_tokens, reasoning_tokens,
                cost_usd, model, provider, retrieval_ms, llm_ms, total_ms,
                tool_calls_count, tool_calls_cost_usd, answerability_score, quality_score,
                created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
            params![
                entry.session_id,
                entry.message_index,
                entry.system_tokens,
                entry.dependency_map_tokens,
                entry.symbol_sig_tokens,
                entry.memory_tokens,
                entry.file_content_tokens,
                entry.conversation_tokens,
                entry.input_tokens,
                entry.output_tokens,
                entry.cached_tokens,
                entry.reasoning_tokens,
                entry.cost_usd,
                entry.model,
                entry.provider,
                entry.retrieval_ms,
                entry.llm_ms,
                entry.total_ms,
                entry.tool_calls_count,
                entry.tool_calls_cost_usd,
                entry.answerability_score,
                entry.quality_score,
                entry.created_at,
            ],
        )
        .map_err(|e| format!("record_usage failed: {}", e))?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn check_budget(&self, scope: &str) -> Result<BudgetStatus, String> {
        let budget = self.get_budget(scope)?;

        let (max_cost, max_tokens, threshold) = match budget {
            Some(b) => b,
            None => {
                return Ok(BudgetStatus {
                    within_budget: true,
                    spent_usd: 0.0,
                    remaining_usd: f64::MAX,
                    spent_tokens: 0,
                    remaining_tokens: usize::MAX,
                    alert_triggered: false,
                });
            }
        };

        let mut stmt = self
            .conn
            .prepare(
                "SELECT COALESCE(SUM(cost_usd), 0), COALESCE(SUM(input_tokens + output_tokens), 0)
                 FROM context_usage_log",
            )
            .map_err(|e| format!("check_budget prepare: {}", e))?;

        let (spent_usd, spent_tokens): (f64, i64) = stmt
            .query_row([], |row| Ok((row.get::<_, f64>(0)?, row.get::<_, i64>(1)?)))
            .map_err(|e| format!("check_budget query: {}", e))?;

        let remaining_usd = (max_cost - spent_usd).max(0.0);
        let remaining_tokens = max_tokens
            .map(|m| (m as i64 - spent_tokens).max(0) as usize)
            .unwrap_or(usize::MAX);

        let within_budget = spent_usd < max_cost
            && max_tokens
                .map(|m| (spent_tokens as usize) < m)
                .unwrap_or(true);

        let alert_triggered = spent_usd >= max_cost * (threshold / 100.0) || !within_budget;

        Ok(BudgetStatus {
            within_budget,
            spent_usd,
            remaining_usd,
            spent_tokens: spent_tokens as usize,
            remaining_tokens,
            alert_triggered,
        })
    }

    pub fn get_session_summary(&self, session_id: &str) -> Result<CostSummary, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT
                    COALESCE(SUM(cost_usd), 0),
                    COALESCE(SUM(input_tokens + output_tokens), 0),
                    COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cached_tokens), 0),
                    COUNT(*),
                    COALESCE(SUM(tool_calls_count), 0)
                 FROM context_usage_log
                 WHERE session_id = ?1",
            )
            .map_err(|e| format!("get_session_summary prepare: {}", e))?;

        let row = stmt
            .query_row(params![session_id], |row| {
                Ok((
                    row.get::<_, f64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })
            .map_err(|e| format!("get_session_summary query: {}", e))?;

        let msg_count = row.5 as usize;
        Ok(CostSummary {
            total_cost_usd: row.0,
            total_tokens: row.1 as usize,
            input_tokens: row.2 as usize,
            output_tokens: row.3 as usize,
            cached_tokens: row.4 as usize,
            message_count: msg_count,
            avg_cost_per_message: if msg_count > 0 {
                row.0 / msg_count as f64
            } else {
                0.0
            },
            tool_calls_count: row.6 as usize,
        })
    }

    pub fn get_daily_summary(&self) -> Result<CostSummary, String> {
        let now = now_unix();
        let start_of_day = now - (now % 86400);

        let mut stmt = self
            .conn
            .prepare(
                "SELECT
                    COALESCE(SUM(cost_usd), 0),
                    COALESCE(SUM(input_tokens + output_tokens), 0),
                    COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cached_tokens), 0),
                    COUNT(*),
                    COALESCE(SUM(tool_calls_count), 0)
                 FROM context_usage_log
                 WHERE created_at >= ?1",
            )
            .map_err(|e| format!("get_daily_summary prepare: {}", e))?;

        let row = stmt
            .query_row(params![start_of_day], |row| {
                Ok((
                    row.get::<_, f64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })
            .map_err(|e| format!("get_daily_summary query: {}", e))?;

        let msg_count = row.5 as usize;
        Ok(CostSummary {
            total_cost_usd: row.0,
            total_tokens: row.1 as usize,
            input_tokens: row.2 as usize,
            output_tokens: row.3 as usize,
            cached_tokens: row.4 as usize,
            message_count: msg_count,
            avg_cost_per_message: if msg_count > 0 {
                row.0 / msg_count as f64
            } else {
                0.0
            },
            tool_calls_count: row.6 as usize,
        })
    }

    pub fn get_usage_history(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<ContextUsageLogEntry>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, session_id, message_index, system_tokens, dependency_map_tokens,
                        symbol_sig_tokens, memory_tokens, file_content_tokens, conversation_tokens,
                        input_tokens, output_tokens, cached_tokens, reasoning_tokens,
                        cost_usd, model, provider, retrieval_ms, llm_ms, total_ms,
                        tool_calls_count, tool_calls_cost_usd, answerability_score, quality_score,
                        created_at
                 FROM context_usage_log
                 ORDER BY id DESC
                 LIMIT ?1 OFFSET ?2",
            )
            .map_err(|e| format!("get_usage_history prepare: {}", e))?;

        let rows = stmt
            .query_map(params![limit as i64, offset as i64], |row| {
                Ok(ContextUsageLogEntry {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    message_index: row.get(2)?,
                    system_tokens: row.get(3)?,
                    dependency_map_tokens: row.get(4)?,
                    symbol_sig_tokens: row.get(5)?,
                    memory_tokens: row.get(6)?,
                    file_content_tokens: row.get(7)?,
                    conversation_tokens: row.get(8)?,
                    input_tokens: row.get(9)?,
                    output_tokens: row.get(10)?,
                    cached_tokens: row.get(11)?,
                    reasoning_tokens: row.get(12)?,
                    cost_usd: row.get(13)?,
                    model: row.get(14)?,
                    provider: row.get(15)?,
                    retrieval_ms: row.get(16)?,
                    llm_ms: row.get(17)?,
                    total_ms: row.get(18)?,
                    tool_calls_count: row.get(19)?,
                    tool_calls_cost_usd: row.get(20)?,
                    answerability_score: row.get(21)?,
                    quality_score: row.get(22)?,
                    created_at: row.get(23)?,
                })
            })
            .map_err(|e| format!("get_usage_history query: {}", e))?;

        let mut entries = Vec::new();
        for r in rows.flatten() {
            entries.push(r);
        }
        Ok(entries)
    }

    pub fn set_budget(
        &self,
        scope: &str,
        max_cost_usd: f64,
        max_tokens: Option<usize>,
        alert_threshold_pct: f64,
    ) -> Result<(), String> {
        let id = format!("budget_{}", scope);
        let now = now_unix();
        self.conn
            .execute(
                "INSERT OR REPLACE INTO cost_budgets (id, scope, max_cost_usd, max_tokens, alert_threshold_pct, created_at, active)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)",
                params![id, scope, max_cost_usd, max_tokens.map(|v| v as i64), alert_threshold_pct, now],
            )
            .map_err(|e| format!("set_budget failed: {}", e))?;
        Ok(())
    }

    pub fn get_budget(&self, scope: &str) -> Result<Option<(f64, Option<usize>, f64)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT max_cost_usd, max_tokens, alert_threshold_pct
                 FROM cost_budgets
                 WHERE scope = ?1 AND active = 1
                 ORDER BY created_at DESC LIMIT 1",
            )
            .map_err(|e| format!("get_budget prepare: {}", e))?;

        let result = stmt.query_row(params![scope], |row| {
            Ok((
                row.get::<_, f64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, f64>(2)?,
            ))
        });

        match result {
            Ok((cost, tokens, threshold)) => {
                Ok(Some((cost, tokens.map(|t| t as usize), threshold)))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(format!("get_budget failed: {}", e)),
        }
    }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[tauri::command]
pub async fn get_context_usage_log(
    app_handle: tauri::AppHandle,
    dir: String,
    session_id: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<Vec<ContextUsageLogEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _ = session_id;
        let conn = crate::db::get_db_connection(&app_handle, &dir)?;
        let mgr = CostManager::new(&conn);
        mgr.get_usage_history(limit.unwrap_or(50), offset.unwrap_or(0))
    })
    .await
    .map_err(|e| format!("get_context_usage_log join failed: {}", e))?
}

#[tauri::command]
pub async fn get_cost_summary(
    app_handle: tauri::AppHandle,
    dir: String,
    session_id: Option<String>,
) -> Result<CostSummary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::db::get_db_connection(&app_handle, &dir)?;
        let mgr = CostManager::new(&conn);
        if let Some(sid) = session_id {
            mgr.get_session_summary(&sid)
        } else {
            mgr.get_daily_summary()
        }
    })
    .await
    .map_err(|e| format!("get_cost_summary join failed: {}", e))?
}

#[tauri::command]
pub async fn get_budget_status(
    app_handle: tauri::AppHandle,
    dir: String,
    scope: String,
) -> Result<BudgetStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::db::get_db_connection(&app_handle, &dir)?;
        let mgr = CostManager::new(&conn);
        mgr.check_budget(&scope)
    })
    .await
    .map_err(|e| format!("get_budget_status join failed: {}", e))?
}

#[tauri::command]
pub async fn set_cost_budget(
    app_handle: tauri::AppHandle,
    dir: String,
    scope: String,
    max_cost_usd: f64,
    max_tokens: Option<usize>,
    alert_threshold_pct: Option<f64>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::db::get_db_connection(&app_handle, &dir)?;
        let mgr = CostManager::new(&conn);
        mgr.set_budget(
            &scope,
            max_cost_usd,
            max_tokens,
            alert_threshold_pct.unwrap_or(80.0),
        )
    })
    .await
    .map_err(|e| format!("set_cost_budget join failed: {}", e))?
}

#[tauri::command]
pub async fn get_cost_daily_summary(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<CostSummary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::db::get_db_connection(&app_handle, &dir)?;
        let mgr = CostManager::new(&conn);
        mgr.get_daily_summary()
    })
    .await
    .map_err(|e| format!("get_cost_daily_summary join failed: {}", e))?
}
