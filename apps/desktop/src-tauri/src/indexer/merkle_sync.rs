use rusqlite::{params, Connection};
use std::collections::HashMap;
use std::hash::Hasher;
use std::path::Path;
use twox_hash::XxHash64;

pub struct MerkleSyncEngine;

impl MerkleSyncEngine {
    /// Computes directory merkle hash from child entry hashes.
    pub fn compute_directory_hash(entries: &[(&str, &str)]) -> String {
        let mut hasher = XxHash64::default();
        let mut sorted = entries.to_vec();
        sorted.sort_by_key(|(path, _)| *path);

        for (path, hash) in sorted {
            hasher.write(path.as_bytes());
            hasher.write(hash.as_bytes());
        }
        format!("{:016x}", hasher.finish())
    }

    /// Loads cached directory Merkle hashes from SQLite database.
    pub fn load_cached_hashes(conn: &Connection) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let mut stmt =
            match conn.prepare("SELECT dir_path, merkle_hash FROM directory_merkle_cache") {
                Ok(s) => s,
                Err(_) => return map,
            };

        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        });

        if let Ok(iter) = rows {
            for item in iter.flatten() {
                map.insert(item.0, item.1);
            }
        }
        map
    }

    /// Save or update a directory's Merkle hash in SQLite.
    pub fn update_cached_hash(
        conn: &Connection,
        dir_path: &str,
        merkle_hash: &str,
        file_count: usize,
    ) -> Result<(), String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        conn.execute(
            "INSERT INTO directory_merkle_cache (dir_path, merkle_hash, file_count, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(dir_path) DO UPDATE SET merkle_hash = excluded.merkle_hash, file_count = excluded.file_count, updated_at = excluded.updated_at",
            params![dir_path, merkle_hash, file_count as i64, now as i64],
        )
        .map_err(|e| e.to_string())?;

        Ok(())
    }

    /// Check if a directory subtree is unchanged.
    pub fn is_subtree_unchanged(
        cached: &HashMap<String, String>,
        dir_path: &Path,
        current_hash: &str,
    ) -> bool {
        let path_str = dir_path.to_string_lossy();
        if let Some(h) = cached.get(path_str.as_ref()) {
            return h == current_hash;
        }
        false
    }
}
