use crate::retrieval::context_compaction::{estimate_tokens, TokenBudget, TokenEnv};
use crate::retrieval::query_analysis::TaskType;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// Prefix of at most `max_chars` characters, cut only on a char boundary.
/// `s.len()` is bytes, so it must never be used as a slice index here.
fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextLayer {
    pub name: String,
    pub content: String,
    pub token_count: usize,
    pub priority: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssembledContext {
    pub layers: Vec<ContextLayer>,
    pub total_tokens: usize,
    pub budget: ContextBudget,
    pub stats: ContextStats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextBudget {
    pub system_tokens: usize,
    pub dependency_map_tokens: usize,
    pub symbol_sig_tokens: usize,
    pub memory_tokens: usize,
    pub file_content_tokens: usize,
    pub conversation_tokens: usize,
    pub total_budget: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextStats {
    pub symbols_found: usize,
    pub files_included: usize,
    pub dependencies_mapped: usize,
    pub memory_facts_included: usize,
    pub files_skipped_too_large: usize,
    pub compression_ratio: f64,
}

#[allow(clippy::too_many_arguments)]
pub fn assemble_smart_context(
    conn: &Connection,
    query: &str,
    task_type: &TaskType,
    seed_symbols: &[String],
    seed_files: &[String],
    active_file: Option<&str>,
    open_files: &[String],
    total_budget: usize,
    max_context_section_tokens: usize,
) -> Result<AssembledContext, String> {
    let mut budget = ContextBudget {
        system_tokens: 0,
        dependency_map_tokens: 0,
        symbol_sig_tokens: 0,
        memory_tokens: 0,
        file_content_tokens: 0,
        conversation_tokens: 0,
        total_budget,
    };

    let mut stats = ContextStats {
        symbols_found: 0,
        files_included: 0,
        dependencies_mapped: 0,
        memory_facts_included: 0,
        files_skipped_too_large: 0,
        compression_ratio: 1.0,
    };

    let mut layers: Vec<ContextLayer> = Vec::new();
    let mut token_budget = TokenBudget::new(total_budget);

    let system_content = format!(
        "Task: {} | Query: {}",
        task_type.as_str(),
        truncate_chars(query, 120)
    );
    let system_tokens = estimate_tokens(&system_content, TokenEnv::Prose).min(500);
    if token_budget.consume(system_tokens) {
        budget.system_tokens = system_tokens;
        layers.push(ContextLayer {
            name: "system".to_string(),
            content: system_content,
            token_count: system_tokens,
            priority: 100,
        });
    }

    let dep_map = generate_dependency_map(conn, seed_symbols).unwrap_or_default();
    let dep_tokens = estimate_tokens(&dep_map, TokenEnv::Code).min(200);
    if !dep_map.is_empty() && token_budget.consume(dep_tokens) {
        budget.dependency_map_tokens = dep_tokens;
        stats.dependencies_mapped = seed_symbols.len();
        layers.push(ContextLayer {
            name: "dependency_map".to_string(),
            content: dep_map,
            token_count: dep_tokens,
            priority: 90,
        });
    }

    let mut symbol_sigs = Vec::new();
    for sym_name in seed_symbols {
        if let Ok(Some(sig)) = generate_symbol_signature(conn, sym_name) {
            symbol_sigs.push(sig);
            stats.symbols_found += 1;
        }
    }
    if !symbol_sigs.is_empty() {
        let sig_text = symbol_sigs.join("\n");
        let sig_tokens = estimate_tokens(&sig_text, TokenEnv::Code).min(400);
        if token_budget.consume(sig_tokens) {
            budget.symbol_sig_tokens = sig_tokens;
            layers.push(ContextLayer {
                name: "symbol_signatures".to_string(),
                content: sig_text,
                token_count: sig_tokens,
                priority: 85,
            });
        }
    }

    let memory_content = build_memory_layer(conn, query, seed_symbols);
    let mem_tokens = estimate_tokens(&memory_content, TokenEnv::Prose).min(300);
    if !memory_content.is_empty() && token_budget.consume(mem_tokens) {
        budget.memory_tokens = mem_tokens;
        stats.memory_facts_included = memory_content.lines().count();
        layers.push(ContextLayer {
            name: "memory".to_string(),
            content: memory_content,
            token_count: mem_tokens,
            priority: 70,
        });
    }

    let file_budget = token_budget.remaining() / 2;
    let mut file_content = String::new();
    let mut used_file_tokens = 0usize;

    let mut file_order: Vec<String> = seed_files.to_vec();
    if let Some(af) = active_file {
        file_order.retain(|f| f != af);
        file_order.insert(0, af.to_string());
    }
    for f in open_files {
        if !file_order.contains(f) {
            file_order.push(f.clone());
        }
    }

    for file_path in &file_order {
        if used_file_tokens >= file_budget {
            break;
        }
        match summarize_file_for_context(conn, file_path, file_budget - used_file_tokens) {
            Ok(summary) => {
                let line_tokens = estimate_tokens(&summary, TokenEnv::Code);
                if used_file_tokens + line_tokens <= file_budget {
                    used_file_tokens += line_tokens;
                    file_content.push_str(&summary);
                    file_content.push('\n');
                    stats.files_included += 1;
                } else {
                    stats.files_skipped_too_large += 1;
                }
            }
            Err(_) => {
                stats.files_skipped_too_large += 1;
            }
        }
    }

    if !file_content.is_empty() {
        let total_file_tokens = estimate_tokens(&file_content, TokenEnv::Code);
        if token_budget.consume(total_file_tokens) {
            budget.file_content_tokens = total_file_tokens;
            layers.push(ContextLayer {
                name: "file_content".to_string(),
                content: file_content,
                token_count: total_file_tokens,
                priority: 60,
            });
        }
    }

    let remaining = token_budget.remaining();
    if remaining > 0 {
        let conv_content = format!("[{} tokens available for conversation context]", remaining);
        let conv_tokens = estimate_tokens(&conv_content, TokenEnv::Prose);
        if conv_tokens <= remaining {
            budget.conversation_tokens = conv_tokens;
            layers.push(ContextLayer {
                name: "conversation".to_string(),
                content: conv_content,
                token_count: conv_tokens,
                priority: 30,
            });
        }
    }

    enforce_section_budget(&mut layers, max_context_section_tokens);
    for layer in layers.iter_mut() {
        layer.token_count = crate::agent::compaction::estimate_tokens(&layer.content);
    }
    let section_tokens_of = |name: &str| -> usize {
        layers
            .iter()
            .find(|l| l.name == name)
            .map(|l| l.token_count)
            .unwrap_or(0)
    };
    budget.dependency_map_tokens = section_tokens_of("dependency_map");
    budget.symbol_sig_tokens = section_tokens_of("symbol_signatures");
    budget.memory_tokens = section_tokens_of("memory");
    budget.file_content_tokens = section_tokens_of("file_content");

    let total_tokens: usize = layers.iter().map(|l| l.token_count).sum();
    let raw_size: usize = layers.iter().map(|l| l.content.len()).sum();
    if total_tokens > 0 {
        stats.compression_ratio = raw_size as f64 / (total_tokens as f64 * 4.0);
    }

    Ok(AssembledContext {
        layers,
        total_tokens,
        budget,
        stats,
    })
}

pub fn generate_symbol_signature(
    conn: &Connection,
    symbol_name: &str,
) -> Result<Option<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT s.name, s.kind, s.line, s.end_line, f.path, s.container
             FROM symbols s JOIN files f ON s.file_id = f.id
             WHERE s.name = ?1 LIMIT 1",
        )
        .map_err(|e| format!("prepare failed: {}", e))?;

    let mut rows = stmt
        .query_map(rusqlite::params![symbol_name], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })
        .map_err(|e| format!("query failed: {}", e))?;

    match rows.next() {
        Some(Ok((name, kind, line, end_line, path, container))) => {
            let line_range = if end_line > line {
                format!("L{}-{}", line, end_line)
            } else {
                format!("L{}", line)
            };

            let container_str = container.map(|c| format!(" in {}", c)).unwrap_or_default();

            match kind.as_str() {
                "function" | "method" => {
                    let mut param_stmt = conn
                        .prepare(
                            "SELECT name FROM symbols
                             WHERE container = ?1 AND kind = 'parameter'
                             ORDER BY line LIMIT 10",
                        )
                        .map_err(|e| e.to_string())?;
                    let params: Vec<String> = param_stmt
                        .query_map(rusqlite::params![symbol_name], |row| {
                            row.get::<_, String>(0)
                        })
                        .map_err(|e| e.to_string())?
                        .filter_map(|r| r.ok())
                        .collect();
                    let param_str = if params.is_empty() {
                        String::new()
                    } else {
                        params.join(", ")
                    };
                    Ok(Some(format!(
                        "fn {}({}) [{} in {}{}]",
                        name, param_str, line_range, path, container_str
                    )))
                }
                "struct" => {
                    let mut field_stmt = conn
                        .prepare(
                            "SELECT name FROM symbols
                             WHERE container = ?1 AND kind = 'field'
                             ORDER BY line LIMIT 10",
                        )
                        .map_err(|e| e.to_string())?;
                    let fields: Vec<String> = field_stmt
                        .query_map(rusqlite::params![symbol_name], |row| {
                            row.get::<_, String>(0)
                        })
                        .map_err(|e| e.to_string())?
                        .filter_map(|r| r.ok())
                        .collect();
                    let field_str = if fields.is_empty() {
                        String::new()
                    } else {
                        format!(" fields: {}", fields.join(", "))
                    };
                    Ok(Some(format!(
                        "struct {} [{} in {}{}]{}",
                        name, line_range, path, container_str, field_str
                    )))
                }
                "impl" => {
                    let mut method_stmt = conn
                        .prepare(
                            "SELECT name FROM symbols
                             WHERE container = ?1 AND kind IN ('function', 'method')
                             ORDER BY line LIMIT 10",
                        )
                        .map_err(|e| e.to_string())?;
                    let methods: Vec<String> = method_stmt
                        .query_map(rusqlite::params![symbol_name], |row| {
                            row.get::<_, String>(0)
                        })
                        .map_err(|e| e.to_string())?
                        .filter_map(|r| r.ok())
                        .collect();
                    let method_str = if methods.is_empty() {
                        String::new()
                    } else {
                        format!(" methods: {}", methods.join(", "))
                    };
                    Ok(Some(format!(
                        "impl {} [{} in {}{}]{}",
                        name, line_range, path, container_str, method_str
                    )))
                }
                _ => Ok(Some(format!(
                    "{} {} [{} in {}{}]",
                    kind, name, line_range, path, container_str
                ))),
            }
        }
        _ => Ok(None),
    }
}

pub fn generate_dependency_map(
    conn: &Connection,
    symbol_names: &[String],
) -> Result<String, String> {
    if symbol_names.is_empty() {
        return Ok(String::new());
    }

    let mut output = Vec::new();
    let analyzer = crate::indexer::impact_analyzer::ImpactAnalyzer::new(conn);

    for sym_name in symbol_names {
        // [IMPACT] is computed on-demand from the live dependency graph
        // (on-demand reverse BFS, depth-capped) - not read from a precomputed
        // table that no production code path maintains.
        if let Ok(impact) = analyzer.get_impact(sym_name, None) {
            if !impact.transitive_impact.is_empty() || !impact.dependents.is_empty() {
                let entries: Vec<String> = impact
                    .transitive_impact
                    .iter()
                    .take(5)
                    .map(|f| format!("  {} (depth {})", f.path, f.depth))
                    .collect();
                let mut header = format!(
                    "[IMPACT] {} ? {} dependent(s), {} transitive file(s), risk {:.2}",
                    sym_name,
                    impact.dependents.len(),
                    impact.transitive_impact.len(),
                    impact.risk_score,
                );
                if impact.in_cycle {
                    header.push_str(" — cyclic dependency cluster");
                }
                output.push(header);
                output.extend(entries);
            }
        }

        let mut dep_stmt = conn
            .prepare(
                "SELECT target_s.name, sd.relation
                 FROM symbol_dependencies sd
                 JOIN symbols target_s ON sd.target_symbol_id = target_s.id
                 JOIN symbols source_s ON sd.source_symbol_id = source_s.id
                 WHERE source_s.name = ?1
                 LIMIT 5",
            )
            .map_err(|e| format!("prepare failed: {}", e))?;

        let deps: Vec<(String, String)> = dep_stmt
            .query_map(rusqlite::params![sym_name], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| format!("query failed: {}", e))?
            .filter_map(|r| r.ok())
            .collect();

        if !deps.is_empty() {
            let entries: Vec<String> = deps
                .iter()
                .map(|(target, rel)| format!("  {} ({})", target, rel))
                .collect();
            output.push(format!(
                "[DEPS] {} → {} dependencies:\n{}",
                sym_name,
                deps.len(),
                entries.join("\n")
            ));
        }
    }

    Ok(output.join("\n"))
}

pub fn summarize_file_for_context(
    conn: &Connection,
    file_path: &str,
    max_tokens: usize,
) -> Result<String, String> {
    let file_id: Option<i64> = {
        let mut stmt = conn
            .prepare("SELECT id, size FROM files WHERE path = ?1 LIMIT 1")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt
            .query_map(rusqlite::params![file_path], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| e.to_string())?;
        match rows.next() {
            Some(Ok((id, _size))) => Some(id),
            _ => None,
        }
    };

    let fid = match file_id {
        Some(id) => id,
        None => return Ok(format!("[FILE] {} (not indexed)", file_path)),
    };

    let mut summary_stmt = conn
        .prepare("SELECT content FROM summaries WHERE file_id = ?1 LIMIT 1")
        .map_err(|e| e.to_string())?;
    let summary_result =
        summary_stmt.query_row(rusqlite::params![fid], |row| row.get::<_, String>(0));

    if let Ok(summary) = summary_result {
        let tokens = estimate_tokens(&summary, TokenEnv::Mixed);
        if tokens <= max_tokens {
            return Ok(format!("[FILE] {} (summary)\n{}", file_path, summary));
        }
        let truncated: String = summary.chars().take(max_tokens * 3).collect();
        return Ok(format!(
            "[FILE] {} (truncated summary)\n{}",
            file_path, truncated
        ));
    }

    let mut sym_stmt = conn
        .prepare(
            "SELECT s.name, s.kind, s.line, s.end_line
             FROM symbols s WHERE s.file_id = ?1
             ORDER BY s.line LIMIT 15",
        )
        .map_err(|e| e.to_string())?;

    let symbols: Vec<(String, String, i64, i64)> = sym_stmt
        .query_map(rusqlite::params![fid], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect();

    if symbols.is_empty() {
        return Ok(format!("[FILE] {} (no symbols indexed)", file_path));
    }

    let mut lines = Vec::new();
    lines.push(format!("[FILE] {} ({} symbols)", file_path, symbols.len()));
    for (name, kind, line, end_line) in &symbols {
        let range = if end_line > line {
            format!("L{}-{}", line, end_line)
        } else {
            format!("L{}", line)
        };
        lines.push(format!("  {} {} [{}]", kind, name, range));
    }

    let result = lines.join("\n");
    let tokens = estimate_tokens(&result, TokenEnv::Code);
    if tokens <= max_tokens {
        Ok(result)
    } else {
        let truncated: String = result.chars().take(max_tokens * 3).collect();
        Ok(truncated)
    }
}

fn build_memory_layer(conn: &Connection, query: &str, seed_symbols: &[String]) -> String {
    let mut parts = Vec::new();

    // `knowledge_facts.value` is sealed at rest, so the old
    // `lower(value) LIKE ?1` matched nothing and silently emptied this layer.
    // `search_by_query` keeps key-then-value matching working without plaintext.
    if let Ok(facts) = crate::memory::knowledge::search_by_query(conn, query, 3) {
        for fact in facts {
            parts.push(format!(
                "[FACT] {} = {} (conf: {:.2})",
                fact.key, fact.value, fact.confidence
            ));
        }
    }

    if let Ok(mut stmt) = conn.prepare(
        "SELECT decision, reason FROM decisions
         ORDER BY created_at DESC LIMIT 2",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }) {
            for r in rows.flatten() {
                parts.push(format!("[DECISION] {} — {}", r.0, r.1));
            }
        }
    }

    for sym in seed_symbols.iter().take(2) {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT goal, steps FROM plans
             WHERE lower(goal) LIKE ?1
             ORDER BY success_count DESC LIMIT 1",
        ) {
            let like = format!("%{}%", sym.to_lowercase());
            if let Ok(rows) = stmt.query_map(rusqlite::params![like], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            }) {
                for r in rows.flatten() {
                    parts.push(format!("[PLAN] {} → {}", r.0, r.1));
                }
            }
        }
    }

    parts.join("\n")
}

/// Compression budget for context *sections* (dependency maps, memory,
/// knowledge) - not the chat history. Serialized section payload is measured
/// with the harness token estimator (4 chars/token) and the lowest-priority
/// sections are dropped until it fits `max_tokens`; the single surviving
/// section is hard-clipped when it alone exceeds the budget. System and
/// conversation layers are structural and never dropped.
fn enforce_section_budget(layers: &mut Vec<ContextLayer>, max_tokens: usize) {
    loop {
        let sections: Vec<usize> = layers
            .iter()
            .enumerate()
            .filter(|(_, l)| l.name != "system" && l.name != "conversation")
            .map(|(i, _)| i)
            .collect();
        if sections.is_empty() {
            return;
        }
        let section_text = sections
            .iter()
            .map(|&i| layers[i].content.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if crate::agent::compaction::estimate_tokens(&section_text) <= max_tokens {
            return;
        }
        let lowest = sections
            .iter()
            .min_by_key(|&&i| layers[i].priority)
            .copied()
            .unwrap();
        if sections.len() > 1 {
            layers.remove(lowest);
        } else {
            let budget_chars = max_tokens.saturating_mul(4);
            let content: String = layers[lowest].content.chars().take(budget_chars).collect();
            layers[lowest].content = content;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::truncate_chars;

    /// `&query[..120]` split `é` and panicked. A multi-byte character at the
    /// cut must be excluded whole, and the result must stay at the char limit.
    #[test]
    fn truncate_chars_never_splits_a_multi_byte_character() {
        let query = format!("{}é{}", "a".repeat(119), "b".repeat(5));
        assert!(query.len() > 120, "the old byte-length guard would slice");
        let cut = truncate_chars(&query, 120);
        assert_eq!(cut.chars().count(), 120);
        assert!(cut.ends_with('é'), "the boundary character is kept whole");
        assert!(query.is_char_boundary(cut.len()));
    }

    #[test]
    fn truncate_chars_keeps_short_strings_whole() {
        assert_eq!(truncate_chars("hello é", 120), "hello é");
    }
}
