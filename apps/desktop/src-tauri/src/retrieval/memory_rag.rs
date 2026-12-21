/// Memory Layer — RAG over persistent key-value facts (`pilot_memory`).
///
/// Each memory entry is split into chunks and indexed with extracted terms
/// for fast local semantic search. This avoids needing an external embedding
/// API for the common case while remaining extensible to vector search later.
///
/// # Confidentiality of the derived index
///
/// `memory_embeddings` is a *derived* copy of `pilot_memory`, but it was
/// originally written in plaintext: the same user-supplied value that
/// `pilot_memory` holds as AES-256-GCM ciphertext was also sitting here,
/// unencrypted, and `terms` leaked the vocabulary of the value on top of that.
/// Anything that could read the database file — a backup, a sync folder, a
/// stolen laptop — read the secret even though the design said it was
/// encrypted.
///
/// So both derived columns are sealed on the way in and opened on the way out.
/// The search cost is unchanged in kind: it already scanned the whole table and
/// already decrypted every `pilot_memory` row on the parallel path
/// (`db::chat::search_memory`), so this adds no new failure mode.
///
/// `source_hash` is deliberately left in the clear. It is a one-way hash used to
/// detect a stale index, and it is recomputed from plaintext the caller already
/// holds. It does reveal that two values are equal, which is a real but much
/// smaller exposure than the plaintext itself.
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryFact {
    pub key: String,
    pub value: String,
    pub chunk_index: usize,
    pub relevance: f64,
}

/// Seal a derived string for storage.
///
/// Named `seal` rather than reused inline so that every derived column goes
/// through one function, and so the read side has exactly one counterpart.
fn seal(plain: &str) -> String {
    crate::db::encrypt_content(plain)
}

/// Open a derived string, tolerating rows written before it was sealed.
///
/// The fallback is what makes this safe to ship on an existing database: a row
/// from before the fix is still plaintext, and `decrypt_content` passes
/// non-ciphertext through unchanged. Failing closed here instead would make every
/// pre-existing memory unreadable the moment the upgrade landed.
///
/// Non-ASCII input is returned unchanged without touching the decryptor:
/// `encrypt_content` always emits ASCII hex, so anything else is legacy
/// plaintext by construction, and the hex decoder slices the string by byte
/// index - a multibyte plaintext of even byte length used to panic there.
fn open(stored: &str) -> String {
    if !stored.is_ascii() {
        return stored.to_string();
    }
    crate::db::decrypt_content(stored).unwrap_or_else(|_| stored.to_string())
}

/// Candidate chunks one search reads before ranking.
///
/// The index grows with every memory write, so decrypting the whole table on
/// every query made search cost unbounded in the size of the store. The scan
/// instead reads the most recently updated chunks (`ORDER BY updated_at DESC`)
/// and stops as soon as `limit` matching chunks have been collected. Two
/// consequences, both deliberate:
///
/// * a chunk older than this window - or past the `limit`-th match in recency
///   order - is not searched. Re-saving the memory refreshes `updated_at` and
///   brings it back.
/// * a store smaller than the window with fewer than `limit` matches produces
///   exactly the old full-scan ranking, which is the normal case.
const SEARCH_CANDIDATE_WINDOW: usize = 500;

/// Re-index a memory entry: split its value into chunks and store extracted
/// terms for later search. Call this after `save_memory_item` or on startup.
pub fn index_memory_entry(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    // Remove old chunks for this key
    delete_memory_entry(conn, key)?;

    let now = now_unix();
    let chunks = chunk_text(value, 256);
    let hash = source_hash(value);

    if chunks.is_empty() {
        conn.execute(
            "INSERT INTO memory_embeddings (key, chunk_index, chunk_text, terms, source_hash, updated_at)
             VALUES (?1, 0, '', '', ?2, ?3)",
            params![key, hash, now],
        )
        .map_err(|e| format!("index_memory_entry insert failed: {}", e))?;
        return Ok(());
    }

    for (i, chunk) in chunks.iter().enumerate() {
        let terms = extract_terms(chunk);
        conn.execute(
            "INSERT INTO memory_embeddings (key, chunk_index, chunk_text, terms, source_hash, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![key, i as i64, seal(chunk), seal(&terms), hash, now],
        )
        .map_err(|e| format!("index_memory_entry insert failed: {}", e))?;
    }

    Ok(())
}

/// Drop every indexed chunk for a key. The exact inverse of
/// [`index_memory_entry`], and the only way to reach the table by key — the
/// rows have no other identity. Used when the source record is deleted and the
/// chunks would otherwise stay searchable.
pub fn delete_memory_entry(conn: &Connection, key: &str) -> Result<(), String> {
    conn.execute("DELETE FROM memory_embeddings WHERE key = ?1", params![key])
        .map_err(|e| format!("delete_memory_entry failed: {}", e))?;
    Ok(())
}

/// Re-index all memory entries in the database (called on startup).
/// Entries whose stored index hash already matches the decrypted source are
/// skipped, so repeated runs only repair rows that are stale or polluted.
pub fn reindex_all_memory(conn: &Connection) -> Result<usize, String> {
    let mut stmt = conn
        .prepare("SELECT key, value FROM pilot_memory")
        .map_err(|e| format!("reindex_all_memory prepare failed: {}", e))?;

    let rows: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| format!("reindex_all_memory query failed: {}", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("reindex_all_memory collect failed: {}", e))?;

    let mut count = 0;
    for (key, value) in &rows {
        let plaintext = crate::db::decrypt_content(value).unwrap_or_else(|_| value.clone());
        if stored_hash_matches(conn, key, &plaintext) {
            continue;
        }
        index_memory_entry(conn, key, &plaintext)?;
        count += 1;
    }

    Ok(count)
}

/// Search memory facts by relevance to a query string using TF-IDF-like
/// term overlap scoring.
pub fn search_memory_rag(
    conn: &Connection,
    query: &str,
    limit: usize,
) -> Result<Vec<MemoryFact>, String> {
    let query_terms: Vec<String> = extract_terms(query)
        .split_whitespace()
        .map(|s| s.to_lowercase())
        .filter(|s| s.len() >= 2)
        .collect();

    if query_terms.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }

    // Bounded candidate window (see SEARCH_CANDIDATE_WINDOW): newest chunks
    // first, never the whole table.
    let mut stmt = conn
        .prepare(
            "SELECT key, chunk_index, chunk_text, terms
             FROM memory_embeddings
             ORDER BY updated_at DESC
             LIMIT ?1",
        )
        .map_err(|e| format!("search_memory_rag prepare failed: {}", e))?;

    let mut rows = stmt
        .query(params![SEARCH_CANDIDATE_WINDOW as i64])
        .map_err(|e| format!("search_memory_rag query failed: {}", e))?;

    // Score chunks in recency order and stop after `limit` matches.
    let mut scored: Vec<(MemoryFact, f64)> = Vec::new();

    while let Some(row) = rows
        .next()
        .map_err(|e| format!("search_memory_rag row failed: {}", e))?
    {
        let key: String = row.get(0).map_err(|e| e.to_string())?;
        let chunk_idx: i64 = row.get(1).map_err(|e| e.to_string())?;
        let chunk_text: String = row.get(2).map_err(|e| e.to_string())?;
        let terms: String = row.get(3).map_err(|e| e.to_string())?;

        // Opened before scoring: both columns are sealed, and matching ciphertext
        // would score every row as containing every term.
        let chunk_text = open(&chunk_text);
        let terms = open(&terms);

        let chunk_terms: Vec<String> = terms.split_whitespace().map(|s| s.to_lowercase()).collect();

        // TF-IDF-like: count matched unique query terms in chunk
        let lower_chunk = chunk_text.to_lowercase();
        let matches: usize = query_terms
            .iter()
            .filter(|qt| lower_chunk.contains(qt.as_str()))
            .count();

        let also_matches: usize = chunk_terms
            .iter()
            .filter(|ct| query_terms.contains(ct))
            .count();

        // Combined score: direct text matches + term index matches
        let score = (matches as f64) * 2.0 + (also_matches as f64);

        if score > 0.0 {
            // Normalise by query length for better comparison across queries
            let normalised = score / (query_terms.len() as f64).max(1.0);
            scored.push((
                MemoryFact {
                    key,
                    value: chunk_text,
                    chunk_index: chunk_idx as usize,
                    relevance: normalised,
                },
                normalised,
            ));
            if scored.len() >= limit {
                break;
            }
        }
    }

    // Sort the collected matches by relevance descending.
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    Ok(scored.into_iter().map(|(f, _)| f).collect())
}

/// Collect relevant memory into a compact context string for the agent prompt.
pub fn format_memory_context(conn: &Connection, query: &str) -> Result<String, String> {
    let facts = search_memory_rag(conn, query, 5)?;
    if facts.is_empty() {
        return Ok(String::new());
    }

    let mut lines: Vec<String> = Vec::new();
    for fact in &facts {
        lines.push(format!("- {}: {}", fact.key, fact.value));
    }

    Ok(format!("--- Project Memory ---\n{}\n---", lines.join("\n")))
}

// ── Local helpers ──────────────────────────────────────────────────────────────

/// Split text into chunks of at most `max_chars` characters, respecting word
/// boundaries where possible.
fn chunk_text(text: &str, max_chars: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();

    while start < bytes.len() {
        if start + max_chars >= bytes.len() {
            chunks.push(text[start..].to_string());
            break;
        }

        // Find a good break point near the chunk boundary
        let end = find_break(text, start, max_chars);
        chunks.push(text[start..end].to_string());
        start = end;
    }

    chunks
}

/// Find a word boundary near `start + max_chars` to avoid splitting words.
fn find_break(text: &str, start: usize, max_chars: usize) -> usize {
    let mut end = (start + max_chars).min(text.len());
    // `max_chars` is a byte budget, but a slice may only end on a UTF-8
    // boundary. Without this clamp an em dash or emoji at the boundary panics
    // the worker and kills the session.
    while end > start && !text.is_char_boundary(end) {
        end -= 1;
    }
    if end >= text.len() {
        return text.len();
    }

    // Look backwards for a space or newline
    let lookback = text[..end].rfind([' ', '\n', '\r']);
    if let Some(pos) = lookback {
        if pos > start {
            return pos + 1;
        }
    }

    end
}

/// Extract significant terms from text (words of 3+ alphanumeric chars,
/// lowercased, deduplicated).
fn extract_terms(text: &str) -> String {
    let mut seen = std::collections::HashSet::new();
    for term in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3)
    {
        seen.insert(term.to_lowercase());
    }
    let mut unique: Vec<String> = seen.into_iter().collect();
    unique.sort();
    unique.join(" ")
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn source_hash(text: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

fn stored_hash_matches(conn: &Connection, key: &str, plaintext: &str) -> bool {
    let expected = source_hash(plaintext);
    conn.query_row(
        "SELECT source_hash FROM memory_embeddings WHERE key = ?1 LIMIT 1",
        params![key],
        |row| row.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
    .is_some_and(|stored| stored == expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chunk_text_small() {
        let chunks = chunk_text("hello world", 256);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0], "hello world");
    }

    #[test]
    fn test_chunk_text_split() {
        let text = "a".repeat(300);
        let chunks = chunk_text(&text, 256);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].len(), 256);
        assert_eq!(chunks[1].len(), 44);
    }

    #[test]
    fn test_extract_terms() {
        let terms = extract_terms("Hello World this is a test function");
        assert!(terms.contains("hello"));
        assert!(terms.contains("world"));
        assert!(terms.contains("test"));
        assert!(terms.contains("function"));
        // "a" and "is" should be excluded (len < 3)
        let term_list: Vec<&str> = terms.split_whitespace().collect();
        assert!(!term_list.contains(&"a"));
        assert!(!term_list.contains(&"is"));
    }

    #[test]
    fn test_find_break() {
        let text = "hello world example text";
        let break_at = find_break(text, 0, 12);
        assert_eq!(break_at, 12); // "hello world" ends at 11, break at 12
        assert_eq!(&text[..break_at], "hello world ");
    }

    #[test]
    fn a_multibyte_character_at_the_byte_boundary_does_not_panic() {
        let text = format!("{}—{}", "a".repeat(511), "b".repeat(40));
        let chunks = chunk_text(&text, 512);
        assert_eq!(chunks.concat(), text);
    }

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory db");
        crate::db::schema::initialize_all_tables(&conn).expect("init schema");
        conn
    }

    fn insert_encrypted_memory(conn: &Connection, key: &str, plaintext: &str) {
        let encrypted = crate::db::encrypt_content(plaintext);
        conn.execute(
            "INSERT INTO pilot_memory (key, value, updated_at) VALUES (?1, ?2, ?3)",
            params![key, encrypted, 1i64],
        )
        .expect("insert pilot_memory");
    }

    fn insert_index_row(
        conn: &Connection,
        key: &str,
        chunk_index: usize,
        text: &str,
        terms: &str,
        updated_at: i64,
    ) {
        conn.execute(
            "INSERT INTO memory_embeddings
                (key, chunk_index, chunk_text, terms, source_hash, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'x', ?5)",
            params![key, chunk_index as i64, seal(text), seal(terms), updated_at],
        )
        .expect("insert memory_embeddings row");
    }

    #[test]
    fn test_reindex_encrypted_source_does_not_store_the_value_in_the_clear() {
        // The confidentiality property, asserted directly. Before this fix the
        // derived index held the plaintext, so a copy of the database file
        // disclosed every memory value the app had encrypted.
        let conn = test_conn();
        let plaintext = "the project uses tokio async runtime and rusqlite persistence";
        let encrypted = crate::db::encrypt_content(plaintext);
        conn.execute(
            "INSERT INTO pilot_memory (key, value, updated_at) VALUES (?1, ?2, ?3)",
            params!["async_stack", encrypted, 1i64],
        )
        .expect("insert pilot_memory");

        let count = reindex_all_memory(&conn).expect("reindex");
        assert_eq!(count, 1);

        let stored: String = conn
            .query_row(
                "SELECT chunk_text FROM memory_embeddings WHERE key = 'async_stack'",
                [],
                |row| row.get(0),
            )
            .expect("query chunk");
        assert_ne!(
            stored, plaintext,
            "the value must not sit in the table in the clear"
        );
        assert!(
            !stored.contains("tokio"),
            "no fragment of the value may survive: {stored}"
        );

        // And it still reads back as plaintext, which is the point of sealing.
        assert_eq!(open(&stored), plaintext);

        let stored_hash: String = conn
            .query_row(
                "SELECT source_hash FROM memory_embeddings WHERE key = 'async_stack'",
                [],
                |row| row.get(0),
            )
            .expect("query hash");
        assert_eq!(stored_hash, source_hash(plaintext));
    }

    #[test]
    fn the_term_index_is_sealed_too() {
        // `terms` is derived from the value, so leaving it in the clear would
        // still disclose the vocabulary of the secret — the words, even if not
        // the sentences.
        let conn = test_conn();
        index_memory_entry(
            &conn,
            "secret",
            "the deploy token is hunter2 and rotates weekly",
        )
        .expect("index");
        let (chunk, terms): (String, String) = conn
            .query_row(
                "SELECT chunk_text, terms FROM memory_embeddings WHERE key = 'secret' LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("query");
        assert!(!terms.contains("hunter2"), "terms leaked: {terms}");
        assert!(!terms.contains("rotates"), "terms leaked: {terms}");
        assert!(open(&terms).contains("rotates"), "but it still reads back");
        assert!(!chunk.contains("hunter2"));
    }

    #[test]
    fn a_row_written_before_the_fix_is_still_readable() {
        // The migration property. Failing closed would make every pre-existing
        // memory unreadable the moment the upgrade landed.
        let conn = test_conn();
        let plaintext = "legacy plaintext row written before sealing";
        conn.execute(
            "INSERT INTO memory_embeddings (key, chunk_index, chunk_text, terms, source_hash, updated_at)
             VALUES ('legacy', 0, ?1, ?2, 'x', 1)",
            params![plaintext, plaintext],
        )
        .expect("insert legacy row");

        let found = search_memory_rag(&conn, "legacy", 5).expect("search");
        assert_eq!(found.len(), 1, "a pre-fix row must still be searchable");
        assert_eq!(found[0].value, plaintext);
    }

    #[test]
    fn sealing_does_not_break_the_search_itself() {
        // The round trip: sealed on write, opened on read, scored as before.
        let conn = test_conn();
        index_memory_entry(&conn, "runtime", "the project uses tokio and rusqlite").expect("index");
        let found = search_memory_rag(&conn, "tokio", 5).expect("search");
        assert_eq!(found.len(), 1, "a term in the value must still match");
        assert_eq!(found[0].key, "runtime");
        assert!(found[0].value.contains("tokio"));
        assert!(search_memory_rag(&conn, "kubernetes", 5)
            .expect("search")
            .is_empty());
    }

    #[test]
    fn test_reindex_repairs_polluted_rows_once() {
        let conn = test_conn();
        let plaintext = "api tokens live in environment variables only";
        let encrypted = crate::db::encrypt_content(plaintext);
        conn.execute(
            "INSERT INTO pilot_memory (key, value, updated_at) VALUES (?1, ?2, ?3)",
            params!["secrets", encrypted.clone(), 1i64],
        )
        .expect("insert pilot_memory");

        conn.execute(
            "INSERT INTO memory_embeddings (key, chunk_index, chunk_text, terms, updated_at)
             VALUES ('secrets', 0, ?1, '', 1)",
            params![encrypted],
        )
        .expect("insert polluted row");

        let first = reindex_all_memory(&conn).expect("first reindex");
        assert_eq!(first, 1);

        let stored: String = conn
            .query_row(
                "SELECT chunk_text FROM memory_embeddings WHERE key = 'secrets' AND chunk_index = 0",
                [],
                |row| row.get(0),
            )
            .expect("query chunk");
        // The row was holding the *encrypted source* rather than the value, which
        // is the bug this reindex path exists to repair.
        assert_ne!(
            stored, encrypted,
            "the encrypted blob must not be indexed as content"
        );
        assert_eq!(open(&stored), plaintext);

        let stored_hash: String = conn
            .query_row(
                "SELECT source_hash FROM memory_embeddings WHERE key = 'secrets' AND chunk_index = 0",
                [],
                |row| row.get(0),
            )
            .expect("query hash");
        assert_eq!(stored_hash, source_hash(plaintext));

        let second = reindex_all_memory(&conn).expect("second reindex");
        assert_eq!(second, 0);
    }

    #[test]
    fn test_reindex_skips_when_hash_matches() {
        let conn = test_conn();
        let plaintext = "deployment target is linux with systemd units";
        insert_encrypted_memory(&conn, "deploy", plaintext);

        let first = reindex_all_memory(&conn).expect("first reindex");
        assert_eq!(first, 1);

        let rows_before: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memory_embeddings WHERE key = 'deploy'",
                [],
                |row| row.get(0),
            )
            .expect("count rows");

        let second = reindex_all_memory(&conn).expect("second reindex");
        assert_eq!(second, 0);

        let rows_after: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memory_embeddings WHERE key = 'deploy'",
                [],
                |row| row.get(0),
            )
            .expect("count rows");
        assert_eq!(rows_after, rows_before);
    }

    #[test]
    fn search_only_reads_the_candidate_window() {
        let conn = test_conn();
        // The one matching chunk is the oldest row, then the window fills with
        // newer unrelated chunks.
        insert_index_row(&conn, "needle", 0, "the needle value", "needle value", 0);
        for i in 0..SEARCH_CANDIDATE_WINDOW {
            insert_index_row(
                &conn,
                &format!("filler-{i}"),
                0,
                "unrelated filler text",
                "unrelated filler text",
                (i + 1) as i64,
            );
        }

        assert!(
            search_memory_rag(&conn, "needle", 5)
                .expect("search")
                .is_empty(),
            "a chunk older than the window is not searched"
        );

        // Re-saving refreshes updated_at, which is the documented way back in.
        conn.execute(
            "UPDATE memory_embeddings SET updated_at = ?2 WHERE key = ?1",
            params!["needle", (SEARCH_CANDIDATE_WINDOW + 10) as i64],
        )
        .expect("refresh updated_at");
        assert_eq!(
            search_memory_rag(&conn, "needle", 5).expect("search").len(),
            1,
            "a re-saved chunk is back inside the window"
        );
    }

    #[test]
    fn search_stops_after_limit_matches() {
        let conn = test_conn();
        // Newest first: the oldest row is the strongest match, but the scan
        // stops once `limit` matches are collected.
        insert_index_row(&conn, "newest-weak", 0, "alpha", "alpha", 30);
        insert_index_row(&conn, "middle", 0, "alpha beta", "alpha beta", 20);
        insert_index_row(
            &conn,
            "oldest-strong",
            0,
            "alpha beta gamma",
            "alpha beta gamma",
            10,
        );

        let found = search_memory_rag(&conn, "alpha beta gamma", 2).expect("search");
        let keys: Vec<&str> = found.iter().map(|fact| fact.key.as_str()).collect();
        assert_eq!(
            keys,
            vec!["middle", "newest-weak"],
            "only the first `limit` matches in recency order are ranked"
        );
    }

    #[test]
    fn a_truncated_or_non_hex_blob_is_read_as_plaintext_not_a_panic() {
        let conn = test_conn();
        // Even-length multibyte plaintext used to reach the hex decoder's byte
        // slicing and panic on a non-char-boundary. It is legacy plaintext, not
        // ciphertext (ciphertext is always ASCII hex).
        insert_index_row(&conn, "legacy-multibyte", 0, "日本 tokio", "日本 tokio", 1);
        // A truncated ciphertext: short hex payload, decrypted as-is.
        conn.execute(
            "INSERT INTO memory_embeddings
                (key, chunk_index, chunk_text, terms, updated_at)
             VALUES ('truncated', 0, 'abcdef', 'tokio', 1)",
            [],
        )
        .expect("insert truncated row");

        let found = search_memory_rag(&conn, "tokio", 5).expect("search must not panic");
        assert!(
            found.iter().any(|fact| fact.key == "legacy-multibyte"),
            "a legacy row stays searchable: {found:?}"
        );
    }
}
