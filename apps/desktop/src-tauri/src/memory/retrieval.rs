use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct UnifiedSearchResult {
    pub result_type: String,
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub score: f64,
    pub payload: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MemoryOverview {
    pub file_count: usize,
    pub symbol_count: usize,
    pub knowledge_count: usize,
    pub plan_count: usize,
    pub decision_count: usize,
    pub execution_count: usize,
    pub session_count: usize,
    pub recent_decisions: Vec<super::decision::Decision>,
    pub recent_plans: Vec<super::planning::Plan>,
}

#[tauri::command]
pub async fn get_memory_overview(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<MemoryOverview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mem_conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let knowledge_count: i64 = mem_conn
            .query_row("SELECT COUNT(*) FROM knowledge_facts", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        let plan_count: i64 = mem_conn
            .query_row("SELECT COUNT(*) FROM plans", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        let decision_count: i64 = mem_conn
            .query_row("SELECT COUNT(*) FROM decisions", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        let execution_count: i64 = mem_conn
            .query_row("SELECT COUNT(*) FROM execution_records", [], |row| {
                row.get(0)
            })
            .map_err(|e| e.to_string())?;
        let session_count: i64 = mem_conn
            .query_row("SELECT COUNT(*) FROM conversation_summaries", [], |row| {
                row.get(0)
            })
            .map_err(|e| e.to_string())?;

        let (file_count, symbol_count) =
            match crate::indexer::db::get_db_connection(&app_handle, &dir) {
                Ok(idx_conn) => {
                    let fc = idx_conn
                        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get::<_, i64>(0))
                        .unwrap_or(0);
                    let sc = idx_conn
                        .query_row("SELECT COUNT(*) FROM symbols", [], |row| {
                            row.get::<_, i64>(0)
                        })
                        .unwrap_or(0);
                    (fc as usize, sc as usize)
                }
                Err(_) => (0, 0),
            };

        // The sync cores run on this blocking thread directly. The previous
        // `Handle::current().block_on(...)` re-entered the async runtime from
        // inside `spawn_blocking` and waited on a second blocking task just to
        // run a query this thread could run itself.
        let recent_decisions =
            super::decision::get_decisions_sync(&mem_conn, 5).unwrap_or_default();
        let recent_plans = super::planning::list_plans_sync(&mem_conn, 5).unwrap_or_default();

        Ok(MemoryOverview {
            file_count,
            symbol_count,
            knowledge_count: knowledge_count as usize,
            plan_count: plan_count as usize,
            decision_count: decision_count as usize,
            execution_count: execution_count as usize,
            session_count: session_count as usize,
            recent_decisions,
            recent_plans,
        })
    })
    .await
    .map_err(|e| format!("get_memory_overview join failed: {}", e))?
}

#[tauri::command]
pub async fn search_all_memory(
    app_handle: tauri::AppHandle,
    dir: String,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<UnifiedSearchResult>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut results = Vec::new();
        // A unified search feeds one prompt/tool answer; the cap keeps a
        // caller-supplied limit from multiplying every source's scan.
        let lim = limit.unwrap_or(20).clamp(1, 100);

        // One connection for every memory-DB source, and the sync query cores
        // instead of re-entering the async runtime from this blocking thread.
        if let Ok(mem_conn) = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)
        {
            if let Ok(facts) = super::knowledge::search_by_query(&mem_conn, &query, lim) {
                for f in facts {
                    results.push(UnifiedSearchResult {
                        result_type: "knowledge".into(),
                        id: f.id.clone(),
                        title: f.key.clone(),
                        subtitle: f.value.clone(),
                        score: f.confidence,
                        payload: serde_json::to_value(&f).unwrap_or_default(),
                    });
                }
            }

            if let Ok(plans) = super::planning::find_similar_plans_sync(&mem_conn, &query, lim) {
                for p in plans {
                    results.push(UnifiedSearchResult {
                        result_type: "plan".into(),
                        id: p.id.clone(),
                        title: p.goal.clone(),
                        subtitle: p.task_type.clone(),
                        score: (p.success_count as f64) / ((p.success_count + p.failure_count).max(1) as f64),
                        payload: serde_json::to_value(&p).unwrap_or_default(),
                    });
                }
            }

            if let Ok(decs) = super::decision::get_decisions_sync(&mem_conn, lim) {
                let needle = query.to_lowercase();
                for d in decs {
                    if d.decision.to_lowercase().contains(&needle) || d.reason.to_lowercase().contains(&needle) {
                        results.push(UnifiedSearchResult {
                            result_type: "decision".into(),
                            id: d.id.clone(),
                            title: d.decision.clone(),
                            subtitle: d.reason.clone(),
                            score: d.confidence,
                            payload: serde_json::to_value(&d).unwrap_or_default(),
                        });
                    }
                }
            }
        }

        if let Ok(idx_conn) = crate::indexer::db::get_db_connection(&app_handle, &dir) {
            let like = format!("%{}%", query.to_lowercase());
            if let Ok(mut stmt) = idx_conn.prepare("SELECT s.id, s.name, s.kind, f.path FROM symbols s JOIN files f ON s.file_id = f.id WHERE lower(s.name) LIKE ?1 LIMIT ?2") {
                if let Ok(rows) = stmt.query_map(params![like, lim as i64], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?))
                }) {
                    for (id, name, kind, path) in rows.flatten() {
                        results.push(UnifiedSearchResult {
                            result_type: "symbol".into(),
                            id: id.to_string(),
                            title: name,
                            subtitle: format!("{} in {}", kind, path),
                            score: 0.8,
                            payload: serde_json::json!({ "kind": kind, "path": path }),
                        });
                    }
                }
            }
        }

        if let Ok(project_conn) = crate::db::get_db_connection(&app_handle, &dir) {
            let like = format!("%{}%", query.to_lowercase());

            if let Ok(mut stmt) = project_conn.prepare(
                "SELECT session_id, seq, payload FROM agent_events
                 WHERE kind = 'session.episode' AND lower(payload) LIKE ?1 ORDER BY id DESC LIMIT ?2",
            ) {
                if let Ok(rows) = stmt.query_map(params![like, lim as i64], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                }) {
                    for (session_id, seq, payload) in rows.flatten() {
                            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&payload) {
                                let goal = value
                                    .get("goal")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let files = value
                                    .get("files_changed")
                                    .and_then(|v| v.as_array())
                                    .map(|arr| {
                                        arr.iter()
                                            .filter_map(|f| {
                                                f.get("path").and_then(|p| p.as_str())
                                            })
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    })
                                    .unwrap_or_default();
                                let outcomes = value
                                    .get("outcomes")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let mut subtitle = outcomes;
                                if !files.is_empty() {
                                    if !subtitle.is_empty() {
                                        subtitle.push_str(" | ");
                                    }
                                    subtitle.push_str(&format!("files: {}", files));
                                }
                                results.push(UnifiedSearchResult {
                                    result_type: "episode".into(),
                                    id: format!("{}-{}", session_id, seq),
                                    title: goal,
                                    subtitle,
                                    score: 0.75,
                                    payload: value,
                                });
                            }
                        }
                }
            }

            if let Ok(mut stmt) = project_conn.prepare(
                "SELECT id, session_id, summary, key_topics FROM conversation_summaries
                 WHERE lower(summary) LIKE ?1 OR lower(COALESCE(key_topics, '')) LIKE ?1
                 ORDER BY compressed_at DESC LIMIT ?2",
            ) {
                if let Ok(rows) = stmt.query_map(params![like, lim as i64], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                }) {
                    for (id, session_id, summary, key_topics) in rows.flatten() {
                            let title = match key_topics.filter(|k| !k.trim().is_empty()) {
                                Some(k) => k,
                                None => {
                                    let t: String = summary.chars().take(60).collect();
                                    if t.trim().is_empty() {
                                        "summary".to_string()
                                    } else {
                                        t
                                    }
                                }
                            };
                            results.push(UnifiedSearchResult {
                                result_type: "summary".into(),
                                id,
                                title,
                                subtitle: summary.clone(),
                                score: 0.6,
                                payload: serde_json::json!({
                                    "session_id": session_id,
                                    "summary": summary,
                                }),
                            });
                        }
                }
            }
        }

        results.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        results.truncate(lim);
        Ok(results)
    })
    .await
    .map_err(|e| format!("search_all_memory join failed: {}", e))?
}
