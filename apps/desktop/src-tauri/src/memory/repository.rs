use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct RepositoryStats {
    pub file_count: usize,
    pub symbol_count: usize,
    pub import_count: usize,
    pub reference_count: usize,
}

pub fn get_repository_stats(conn: &rusqlite::Connection) -> Result<RepositoryStats, String> {
    let file_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    let symbol_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM symbols", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    let import_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM imports", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    let reference_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM references_table", [], |row| {
            row.get(0)
        })
        .map_err(|e| e.to_string())?;
    Ok(RepositoryStats {
        file_count: file_count as usize,
        symbol_count: symbol_count as usize,
        import_count: import_count as usize,
        reference_count: reference_count as usize,
    })
}
