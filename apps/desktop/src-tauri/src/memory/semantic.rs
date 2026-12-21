use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::hash::Hasher;
use twox_hash::XxHash64;

/// Rows one semantic search ranks. Scoring runs in Rust per row, so this
/// bounds the work a single query can do regardless of how large the table
/// grows.
pub const SEMANTIC_SCAN_MAX: usize = 2_000;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct SemanticResult {
    pub id: String,
    pub content: String,
    pub content_type: String,
    pub source_id: Option<String>,
    pub similarity: f64,
    pub simhash_distance: u32,
    pub jaccard_similarity: f64,
    pub created_at: i64,
}

pub struct SimHash;

impl SimHash {
    pub fn compute_128(text: &str) -> (u64, u64) {
        let mut v = [0i32; 128];
        let words: Vec<&str> = text.split_whitespace().collect();

        for (idx, word) in words.iter().enumerate() {
            let weight = if idx < 10
                || word.starts_with("fn")
                || word.starts_with("pub")
                || word.starts_with("class")
                || word.starts_with("struct")
            {
                2.5f32
            } else {
                1.0f32
            };

            let mut h1 = XxHash64::with_seed(0);
            h1.write(word.as_bytes());
            let hash1 = h1.finish();

            let mut h2 = XxHash64::with_seed(42);
            h2.write(word.as_bytes());
            let hash2 = h2.finish();

            for (i, slot) in v.iter_mut().enumerate().take(64) {
                let bit = (hash1 >> i) & 1;
                if bit == 1 {
                    *slot += (1.0 * weight) as i32;
                } else {
                    *slot -= (1.0 * weight) as i32;
                }
            }
            for i in 0..64 {
                let bit = (hash2 >> i) & 1;
                if bit == 1 {
                    v[64 + i] += (1.0 * weight) as i32;
                } else {
                    v[64 + i] -= (1.0 * weight) as i32;
                }
            }
        }

        let mut high = 0u64;
        let mut low = 0u64;
        for (i, slot) in v.iter().enumerate().take(64) {
            if *slot > 0 {
                high |= 1u64 << i;
            }
        }
        for i in 0..64 {
            if v[64 + i] > 0 {
                low |= 1u64 << i;
            }
        }

        (high, low)
    }

    pub fn hamming_distance(a: (u64, u64), b: (u64, u64)) -> u32 {
        (a.0 ^ b.0).count_ones() + (a.1 ^ b.1).count_ones()
    }
}

pub struct MinHash;

impl MinHash {
    pub fn compute_signature(text: &str) -> Vec<u64> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut sig = vec![u64::MAX; 64];

        for word in words {
            for (i, slot) in sig.iter_mut().enumerate().take(64) {
                let mut h = XxHash64::with_seed(i as u64 * 10007);
                h.write(word.as_bytes());
                let val = h.finish();
                if val < *slot {
                    *slot = val;
                }
            }
        }
        sig
    }

    pub fn jaccard_similarity(sig_a: &[u64], sig_b: &[u64]) -> f64 {
        if sig_a.len() != sig_b.len() || sig_a.is_empty() {
            return 0.0;
        }
        let matches = sig_a
            .iter()
            .zip(sig_b.iter())
            .filter(|(a, b)| a == b)
            .count();
        matches as f64 / sig_a.len() as f64
    }
}

pub fn embed_weighted(text: &str, dims: usize) -> Vec<f32> {
    let mut vec = vec![0.0f32; dims];
    let lower = text.to_lowercase();
    let lines: Vec<&str> = lower.lines().collect();

    for (line_idx, line) in lines.iter().enumerate() {
        let pos_weight = if line_idx < 5
            || line.contains("fn ")
            || line.contains("class ")
            || line.contains("struct ")
            || line.contains("pub ")
            || line.contains("export ")
        {
            2.5f32
        } else {
            1.0f32
        };

        let words: Vec<&str> = line.split_whitespace().collect();
        for word in &words {
            let mut hasher = XxHash64::default();
            hasher.write(word.as_bytes());
            let idx = (hasher.finish() % dims as u64) as usize;
            vec[idx] += pos_weight;
        }
    }

    let norm: f32 = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for v in &mut vec {
            *v /= norm;
        }
    }
    vec
}

fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    dot as f64
}

#[tauri::command]
pub async fn index_semantic(
    app_handle: tauri::AppHandle,
    dir: String,
    content: String,
    content_type: String,
    source_id: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Utc::now().timestamp_millis();
        let embedding = embed_weighted(&content, 128);
        let blob: Vec<u8> = embedding.iter().flat_map(|f| f.to_le_bytes()).collect();

        conn.execute(
            "INSERT INTO semantic_embeddings (id, content, embedding, content_type, source_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, content, blob, content_type, source_id, now],
        ).map_err(|e| e.to_string())?;

        Ok(id)
    })
    .await
    .map_err(|e| format!("index_semantic join failed: {}", e))?
}

#[tauri::command]
pub async fn search_semantic(
    app_handle: tauri::AppHandle,
    dir: String,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<SemanticResult>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let query_embed = embed_weighted(&query, 128);
        let query_simhash = SimHash::compute_128(&query);
        let query_minhash = MinHash::compute_signature(&query);
        let lim = limit.unwrap_or(5);

        // Ranking is exact but the score is computed in Rust for every row, so the
        // candidate set is the newest slice of the table rather than all of it.
        // Without this, one search after months of indexing hashes the entire
        // table on the UI's blocking thread.
        let mut stmt = conn
            .prepare(
                "SELECT id, content, content_type, source_id, embedding, created_at
         FROM semantic_embeddings ORDER BY created_at DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let scan = SEMANTIC_SCAN_MAX as i64;

        let rows = stmt
            .query_map(params![scan], |row| {
                let id: String = row.get(0)?;
                let content: String = row.get(1)?;
                let content_type: String = row.get(2)?;
                let source_id: Option<String> = row.get(3)?;
                let blob: Vec<u8> = row.get(4)?;
                let created_at: i64 = row.get(5)?;
                // `chunks_exact`, not `chunks`: a truncated blob (a half-written row)
                // leaves a remainder shorter than 4 bytes, and indexing it panics.
                let emb: Vec<f32> = blob
                    .chunks_exact(4)
                    .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
                let sim = cosine_similarity(&query_embed, &emb);

                let target_simhash = SimHash::compute_128(&content);
                let dist = SimHash::hamming_distance(query_simhash, target_simhash);

                let target_minhash = MinHash::compute_signature(&content);
                let jaccard = MinHash::jaccard_similarity(&query_minhash, &target_minhash);

                Ok((
                    id,
                    content,
                    content_type,
                    source_id,
                    sim,
                    dist,
                    jaccard,
                    created_at,
                ))
            })
            .map_err(|e| e.to_string())?;

        let mut results: Vec<SemanticResult> = Vec::new();
        for r in rows {
            let (
                id,
                content,
                content_type,
                source_id,
                similarity,
                simhash_distance,
                jaccard_similarity,
                created_at,
            ) = r.map_err(|e| e.to_string())?;
            results.push(SemanticResult {
                id,
                content,
                content_type,
                source_id,
                similarity,
                simhash_distance,
                jaccard_similarity,
                created_at,
            });
        }
        results.sort_by(|a, b| {
            b.similarity
                .partial_cmp(&a.similarity)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results.truncate(lim);
        Ok(results)
    })
    .await
    .map_err(|e| format!("search_semantic join failed: {}", e))?
}
