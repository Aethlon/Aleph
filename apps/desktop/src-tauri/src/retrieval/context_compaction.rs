/// Context Compaction — sliding context windows and token budget management.
///
/// Provides utilities that the orchestrator and retrieval pipeline use to:
/// - Count tokens (approximate: 1 token ≈ 4 chars for code, 1 token ≈ 5 for prose)
/// - Maintain a sliding window over conversation history
/// - Track and enforce a token budget for agent context
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

/// Approximate token counts per environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenEnv {
    /// Dense code context (higher char/token ratio).
    Code,
    /// Natural language / prose.
    Prose,
    /// Mixed (default).
    Mixed,
}

impl TokenEnv {
    fn chars_per_token(self) -> f64 {
        match self {
            TokenEnv::Code => 3.5,
            TokenEnv::Prose => 5.0,
            TokenEnv::Mixed => 4.0,
        }
    }
}

/// Estimate the number of tokens in a text string.
pub fn estimate_tokens(text: &str, env: TokenEnv) -> usize {
    if text.is_empty() {
        return 0;
    }
    let chars = text.len() as f64;
    (chars / env.chars_per_token()).ceil() as usize
}

/// A record of a single context entry with its token usage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextEntry {
    pub role: String,
    pub content: String,
    pub token_count: usize,
}

/// Manages a sliding window of context entries under a token budget.
#[derive(Debug, Clone)]
pub struct ContextWindow {
    pub entries: Vec<ContextEntry>,
    pub total_tokens: usize,
    pub max_tokens: usize,
    /// Whether to preserve system-level entries (e.g. instructions).
    pub preserve_system: bool,
}

impl ContextWindow {
    pub fn new(max_tokens: usize) -> Self {
        Self {
            entries: Vec::new(),
            total_tokens: 0,
            max_tokens,
            preserve_system: true,
        }
    }

    /// Push a new entry. If the budget is exceeded, older entries (excluding
    /// preserved roles) are dropped until the window fits.
    pub fn push(&mut self, role: &str, content: &str, env: TokenEnv) {
        let tokens = estimate_tokens(content, env);
        let entry = ContextEntry {
            role: role.to_string(),
            content: content.to_string(),
            token_count: tokens,
        };

        self.entries.push(entry);
        self.total_tokens += tokens;
        self.enforce_budget();
    }

    /// Remove enough old entries to fit within the token budget.
    fn enforce_budget(&mut self) {
        if self.total_tokens <= self.max_tokens {
            return;
        }

        let preserved_roles: &[&str] = if self.preserve_system {
            &["system", "instruction"]
        } else {
            &[]
        };

        // Drop from the front, skipping preserved roles.
        let mut keep: Vec<ContextEntry> = Vec::new();
        let mut running = 0usize;

        // First pass: collect preserved entries unconditionally.
        if self.preserve_system {
            for entry in &self.entries {
                if preserved_roles.contains(&entry.role.as_str()) {
                    running += entry.token_count;
                    keep.push(entry.clone());
                }
            }
        }

        // Second pass: add as many non-preserved entries as fit.
        for entry in &self.entries {
            if preserved_roles.contains(&entry.role.as_str()) {
                continue; // already added
            }
            if running + entry.token_count <= self.max_tokens {
                running += entry.token_count;
                keep.push(entry.clone());
            } else {
                // Summarise overflow entries instead of dropping them entirely.
                let summary = summarise_entry(entry);
                let summary_tokens = estimate_tokens(&summary, TokenEnv::Prose);
                if running + summary_tokens <= self.max_tokens {
                    running += summary_tokens;
                    keep.push(ContextEntry {
                        role: entry.role.clone(),
                        content: summary,
                        token_count: summary_tokens,
                    });
                }
                // If even the summary doesn't fit, it gets dropped.
            }
        }

        self.entries = keep;
        self.total_tokens = running;
    }

    /// Get a flat string representation for the agent prompt.
    pub fn format_prompt(&self) -> String {
        self.entries
            .iter()
            .map(|e| format!("<{}>\n{}\n</{}>", e.role, e.content, e.role))
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Serialise the window to a format suitable for LLM chat APIs.
    pub fn to_chat_messages(&self) -> Vec<serde_json::Value> {
        self.entries
            .iter()
            .map(|e| {
                serde_json::json!({
                    "role": e.role,
                    "content": e.content
                })
            })
            .collect()
    }
}

/// Replace very long entries with a short summary that preserves the key
/// information (role, intent, outcome).
fn summarise_entry(entry: &ContextEntry) -> String {
    if entry.content.len() <= 200 {
        return entry.content.clone();
    }

    // Keep first 80 chars and last 80 chars, joined by a truncation marker.
    let head: String = entry.content.chars().take(80).collect();
    let tail: String = {
        let chars: Vec<char> = entry.content.chars().collect();
        if chars.len() > 80 {
            chars[chars.len().saturating_sub(80)..].iter().collect()
        } else {
            String::new()
        }
    };

    let total_tokens_est = estimate_tokens(&entry.content, TokenEnv::Mixed);
    format!(
        "{} … [truncated, ~{} tokens] … {}",
        head.trim(),
        total_tokens_est,
        tail.trim()
    )
}

// ── Database-backed context history ────────────────────────────────────────────

/// Save a context entry to the persistent history table.
pub fn save_context_entry(
    conn: &Connection,
    role: &str,
    content: &str,
    step_index: usize,
    task_id: Option<&str>,
) -> Result<i64, String> {
    let tokens = estimate_tokens(content, TokenEnv::Mixed) as i64;
    let now = now_unix();
    conn.execute(
        "INSERT INTO context_history (role, content, token_count, step_index, task_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![role, content, tokens, step_index as i64, task_id, now],
    )
    .map_err(|e| format!("save_context_entry failed: {}", e))?;
    Ok(conn.last_insert_rowid())
}

/// Load recent context history as a `ContextWindow`, applying the token
/// budget and sliding window.
pub fn load_context_window(
    conn: &Connection,
    max_tokens: usize,
    task_id: Option<&str>,
) -> Result<ContextWindow, String> {
    let mut window = ContextWindow::new(max_tokens);

    let mut rows: Vec<(String, String, usize)> = Vec::new();

    if let Some(tid) = task_id {
        let mut s = conn
            .prepare(
                "SELECT role, content, token_count FROM context_history
                 WHERE task_id = ?1 ORDER BY id ASC",
            )
            .map_err(|e| format!("load_context_window prepare failed: {}", e))?;
        let mapped = s
            .query_map(params![tid], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)? as usize,
                ))
            })
            .map_err(|e| format!("load_context_window query failed: {}", e))?;
        for r in mapped {
            rows.push(r.map_err(|e| format!("load_context_window row failed: {}", e))?);
        }
    } else {
        let mut s = conn
            .prepare("SELECT role, content, token_count FROM context_history ORDER BY id ASC")
            .map_err(|e| format!("load_context_window prepare failed: {}", e))?;
        let mapped = s
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)? as usize,
                ))
            })
            .map_err(|e| format!("load_context_window query failed: {}", e))?;
        for r in mapped {
            rows.push(r.map_err(|e| format!("load_context_window row failed: {}", e))?);
        }
    }

    for (role, content, _tokens) in &rows {
        window.push(role, content, TokenEnv::Mixed);
    }

    Ok(window)
}

// ── Token budget tracking ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenBudget {
    pub used: usize,
    pub max: usize,
    pub reserved: usize,
}

impl TokenBudget {
    pub fn new(max: usize) -> Self {
        Self {
            used: 0,
            max,
            reserved: 0,
        }
    }

    pub fn remaining(&self) -> usize {
        self.max.saturating_sub(self.used + self.reserved)
    }

    pub fn can_consume(&self, tokens: usize) -> bool {
        self.remaining() >= tokens
    }

    pub fn consume(&mut self, tokens: usize) -> bool {
        if self.can_consume(tokens) {
            self.used += tokens;
            true
        } else {
            false
        }
    }

    pub fn reserve(&mut self, tokens: usize) -> bool {
        if self.can_consume(tokens) {
            self.reserved += tokens;
            true
        } else {
            false
        }
    }

    pub fn commit_reserved(&mut self) {
        self.used += self.reserved;
        self.reserved = 0;
    }

    pub fn release_reserved(&mut self) {
        self.reserved = 0;
    }

    pub fn reset(&mut self) {
        self.used = 0;
        self.reserved = 0;
    }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_estimate_tokens_code() {
        let code = "fn hello() -> String { \"world\".to_string() }";
        let tokens = estimate_tokens(code, TokenEnv::Code);
        assert!(tokens > 0);
        assert!(tokens <= code.len());
    }

    #[test]
    fn test_context_window_budget() {
        let mut window = ContextWindow::new(100);
        window.push("user", "short", TokenEnv::Prose);
        window.push("assistant", "also short", TokenEnv::Prose);
        assert!(window.total_tokens <= 100);
    }

    #[test]
    fn test_context_window_overflow() {
        let mut window = ContextWindow::new(20);
        // Push a large entry that exceeds the budget
        let long_text = "a".repeat(200);
        window.push("user", &long_text, TokenEnv::Code);
        assert!(window.total_tokens <= 20);
    }

    #[test]
    fn test_token_budget() {
        let mut budget = TokenBudget::new(100);
        assert_eq!(budget.remaining(), 100);
        assert!(budget.consume(30));
        assert_eq!(budget.remaining(), 70);
        assert!(!budget.consume(100));
        assert_eq!(budget.remaining(), 70);
    }

    #[test]
    fn test_token_budget_reserve() {
        let mut budget = TokenBudget::new(100);
        assert!(budget.reserve(40));
        assert_eq!(budget.remaining(), 60);
        budget.commit_reserved();
        assert_eq!(budget.remaining(), 60);
    }
}
