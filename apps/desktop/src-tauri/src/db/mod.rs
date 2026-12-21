use r2d2::Pool;
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::Connection;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::Manager;

use aes_gcm::{
    aead::{Aead, AeadCore, KeyInit, OsRng},
    Aes256Gcm, Key, Nonce,
};

pub mod chat;
pub mod migration;
pub mod schema;

pub use chat::*;
pub use schema::initialize_all_tables;

pub type DbPool = Pool<SqliteConnectionManager>;
pub type DbPooledConn = r2d2::PooledConnection<SqliteConnectionManager>;

static DB_POOLS: OnceLock<Mutex<HashMap<String, DbPool>>> = OnceLock::new();

const PROJECT_POOL_MAX: u32 = 12;
// The global DB backs provider credentials, memory and chat subsystems; a
// max_size of 3 starved `provider_list` behind the others under load.
const GLOBAL_POOL_MAX: u32 = 8;

/// Idle pooled connections are closed after this long.
///
/// Each connection holds a SQLite page cache (`cache_size`) and can touch
/// hundreds of MB of mapped file, so a pool that keeps idle connections keeps
/// that memory for projects nobody is using. Five minutes is long enough that
/// an active project never reconnects mid-task and short enough to matter.
const IDLE_CONNECTION_SECS: u64 = 300;

/// The pool key of the user-global database. It is never evicted.
const GLOBAL_POOL_KEY: &str = "__global__";

fn init_conn(conn: &Connection) -> Result<(), rusqlite::Error> {
    // `PRAGMA busy_timeout` returns the new value as a row, so `pragma_update`
    // (execute_batch) fails under rusqlite's `extra_check` feature with
    // ExecuteReturnedResults. Route it through query_row like journal_mode.
    //
    // Set the timeout FIRST and never let journal_mode abort the connection:
    // it can fail with SQLITE_BUSY when another connection is mid-transaction,
    // and returning early here used to leave the connection with a ZERO busy
    // timeout - i.e. instant SQLITE_BUSY for every contended write.
    conn.query_row("PRAGMA busy_timeout = 10000", [], |row| {
        row.get::<_, i64>(0)
    })?;
    // Switching journal mode is best effort: the mode is persistent in the
    // database header, so a losing race here costs nothing and the next
    // connection gets WAL. A hard failure must not disable the busy timeout.
    if let Err(e) = conn.query_row("PRAGMA journal_mode = WAL", [], |row| {
        row.get::<_, String>(0)
    }) {
        eprintln!("Warning: could not enable WAL journal mode: {}", e);
    }
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    // These PRAGMAs return their new value as a row. `pragma_update` is
    // `execute_batch`, and rusqlite's `extra_check` (enabled by
    // `bundled-full`, which this crate requests) refuses a statement that
    // returns rows. That is exactly the failure r2d2 used to report as
    // "Execute returned results" and it could leave a pool unable to open a
    // single connection. Route them through `query_row` and ignore the value.
    let _ = conn.query_row("PRAGMA cache_size = -65536", [], |row| row.get::<_, i64>(0));
    let _ = conn.query_row("PRAGMA temp_store = MEMORY", [], |row| row.get::<_, i64>(0));
    let _ = conn.query_row("PRAGMA mmap_size = 268435456", [], |row| {
        row.get::<_, i64>(0)
    });
    let _ = conn.query_row("PRAGMA wal_autocheckpoint = 1000", [], |row| {
        row.get::<_, i64>(0)
    });
    let _ = conn.query_row("PRAGMA journal_size_limit = 67108864", [], |row| {
        row.get::<_, i64>(0)
    });
    Ok(())
}

fn build_pool(db_path: &std::path::Path, max_size: u32) -> Result<DbPool, String> {
    let manager = SqliteConnectionManager::file(db_path).with_init(|conn| {
        init_conn(conn)?;
        Ok(())
    });
    Pool::builder()
        .max_size(max_size)
        // A pooled connection carries a 64 MB page cache and a 256 MB mmap
        // ceiling. Without an idle timeout r2d2 keeps every connection it ever
        // opened for the life of the process, so a project touched once keeps
        // its cache forever. Idle connections are returned to the OS.
        .idle_timeout(Some(Duration::from_secs(IDLE_CONNECTION_SECS)))
        .connection_timeout(Duration::from_secs(5))
        .build(manager)
        .map_err(|e| e.to_string())
}

fn get_or_create_pool(
    key: &str,
    db_path: PathBuf,
    max_size: u32,
    initialize: fn(&Connection) -> Result<(), String>,
) -> Result<DbPool, String> {
    let pools = DB_POOLS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = pools.lock().map_err(|e| e.to_string())?;
    if let Some(pool) = guard.get(key) {
        return Ok(pool.clone());
    }
    let pool = build_pool(&db_path, max_size)?;
    {
        let conn = pool.get().map_err(|e| e.to_string())?;
        initialize(&conn)?;
    }
    guard.insert(key.to_string(), pool.clone());
    Ok(pool)
}

pub fn hash_path(path: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    // Slashes are unified, repeated separators collapsed and the result
    // lowercased. Without the collapse, `C:\work` and `C:\\work` (a path a
    // caller can easily produce) open two databases for one checkout.
    let mut normalized = String::with_capacity(path.len());
    let mut last_slash = false;
    for ch in path.chars() {
        let ch = if ch == '\\' { '/' } else { ch };
        if ch == '/' {
            if last_slash {
                continue;
            }
            last_slash = true;
            normalized.push('/');
        } else {
            last_slash = false;
            normalized.extend(ch.to_lowercase());
        }
    }
    normalized.hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

/// Pool key for a project directory - mirrors the hashing used by
/// `get_db_connection` so callers can evict a poisoned pool by dir.
pub fn project_pool_key(dir: &str) -> String {
    hash_path(&crate::shell::strip_unc_prefix(PathBuf::from(dir)).to_string_lossy())
}

/// Drop a cached pool. Used by memory self-healing after quarantining a
/// corrupt DB file: pooled connections keep pointing at the old file handle,
/// so they must be discarded before the schema is rebuilt from scratch.
pub fn remove_pool(key: &str) {
    if let Some(pools) = DB_POOLS.get() {
        if let Ok(mut guard) = pools.lock() {
            guard.remove(key);
        }
    }
}

/// Drop every project pool whose key is not in `keep`, and report how many.
///
/// The user-global pool is never a candidate. Removing a pool only drops this
/// registry's handle: connections already checked out keep working and are
/// closed when they return, and the next access for that project builds a
/// fresh pool. That is what makes eviction safe on a project switch - no
/// caller can be handed a closed connection.
pub fn evict_project_pools_except(keep: &[String]) -> usize {
    let Some(pools) = DB_POOLS.get() else {
        return 0;
    };
    let Ok(mut guard) = pools.lock() else {
        return 0;
    };
    let mut evicted: Vec<DbPool> = Vec::new();
    guard.retain(|key, pool| {
        let keep_it = key == GLOBAL_POOL_KEY || keep.iter().any(|k| k == key);
        if !keep_it {
            evicted.push(pool.clone());
        }
        keep_it
    });
    let count = evicted.len();
    drop(guard);
    // Dropped outside the registry lock: closing SQLite connections can wait on
    // the database, and no other caller should queue behind that.
    drop(evicted);
    count
}

pub fn get_db_connection(app_handle: &tauri::AppHandle, dir: &str) -> Result<DbPooledConn, String> {
    let app_data = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    let clean_dir = crate::shell::strip_unc_prefix(PathBuf::from(dir));
    let dir_str = clean_dir.to_string_lossy().to_string();
    let project_hash = hash_path(&dir_str);

    let project_db_dir = app_data.join("projects").join(&project_hash);
    if !project_db_dir.exists() {
        fs::create_dir_all(&project_db_dir).map_err(|e| e.to_string())?;
        let info = serde_json::json!({
            "path": dir_str,
            "created_at": chrono::Utc::now().to_rfc3339()
        });
        if let Ok(info_str) = serde_json::to_string_pretty(&info) {
            let _ = fs::write(project_db_dir.join("project_info.json"), info_str);
        }
    }

    migration::migrate_to_unified(app_handle, dir)?;

    let db_path = project_db_dir.join("haru.db");
    let pool = get_or_create_pool(
        &project_hash,
        db_path,
        PROJECT_POOL_MAX,
        initialize_all_tables,
    )?;
    pool.get().map_err(|e| e.to_string())
}

/// Open a dedicated, non-pooled connection for long-running workers (e.g. the
/// indexer's parse threads). These hold transactions open for minutes and
/// must never starve the shared pool used by every Tauri command.
pub fn get_raw_connection(app_handle: &tauri::AppHandle, dir: &str) -> Result<Connection, String> {
    let db_path = get_db_path(app_handle, dir)?;
    let conn = Connection::open(&db_path).map_err(|e| e.to_string())?;
    init_conn(&conn).map_err(|e| e.to_string())?;
    initialize_all_tables(&conn)?;
    Ok(conn)
}

pub fn get_db_path(app_handle: &tauri::AppHandle, dir: &str) -> Result<PathBuf, String> {
    let app_data = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    let clean_dir = crate::shell::strip_unc_prefix(PathBuf::from(dir));
    let dir_str = clean_dir.to_string_lossy().to_string();
    let project_hash = hash_path(&dir_str);

    let project_db_dir = app_data.join("projects").join(&project_hash);
    if !project_db_dir.exists() {
        fs::create_dir_all(&project_db_dir).map_err(|e| e.to_string())?;
    }
    Ok(project_db_dir.join("haru.db"))
}

/// User-global database (cross-project state: shared memory, user preferences).
/// Lives outside the per-project `projects/<hash>` namespace.
pub fn get_global_db_connection(app_handle: &tauri::AppHandle) -> Result<DbPooledConn, String> {
    let app_data = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    let global_dir = app_data.join("global");
    if !global_dir.exists() {
        fs::create_dir_all(&global_dir).map_err(|e| e.to_string())?;
    }
    let db_path = global_dir.join("haru.db");
    let pool = get_or_create_pool(
        GLOBAL_POOL_KEY,
        db_path,
        GLOBAL_POOL_MAX,
        schema::initialize_global_tables,
    )?;
    pool.get().map_err(|e| e.to_string())
}

pub fn get_global_db_path(app_handle: &tauri::AppHandle) -> Result<PathBuf, String> {
    let app_data = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    Ok(app_data.join("global").join("haru.db"))
}

fn get_encryption_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(|| {
        if let Ok(env_key) = std::env::var("HARU_ENCRYPTION_KEY") {
            let bytes: Vec<u8> = (0..env_key.len())
                .step_by(2)
                .filter_map(|i| u8::from_str_radix(&env_key[i..i + 2], 16).ok())
                .collect();
            if bytes.len() == 32 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&bytes);
                return key;
            }
        }
        let key_path = dirs::home_dir()
            .or_else(dirs::data_dir)
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join(".haru")
            .join("encryption_key");

        if let Ok(key_hex) = std::fs::read_to_string(&key_path) {
            let key_hex = key_hex.trim();
            let bytes: Vec<u8> = (0..key_hex.len())
                .step_by(2)
                .filter_map(|i| u8::from_str_radix(&key_hex[i..i + 2], 16).ok())
                .collect();
            if bytes.len() == 32 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&bytes);
                return key;
            }
        }
        let key = Aes256Gcm::generate_key(OsRng);
        let key_bytes = key.as_slice();
        let mut result = [0u8; 32];
        result.copy_from_slice(key_bytes);
        if let Some(parent) = key_path.parent() {
            let _ = std::fs::create_dir_all(parent);
            let hex: String = key_bytes.iter().map(|b| format!("{:02x}", b)).collect();
            let _ = std::fs::write(&key_path, hex);
        }
        result
    })
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

fn from_hex(hex_str: &str) -> Result<Vec<u8>, String> {
    if !hex_str.len().is_multiple_of(2) {
        return Err("Invalid hex string length".to_string());
    }
    let mut bytes = Vec::with_capacity(hex_str.len() / 2);
    for i in (0..hex_str.len()).step_by(2) {
        let hex = &hex_str[i..i + 2];
        let byte = u8::from_str_radix(hex, 16).map_err(|e| e.to_string())?;
        bytes.push(byte);
    }
    Ok(bytes)
}

pub fn encrypt_content(text: &str) -> String {
    let key = Key::<Aes256Gcm>::from_slice(get_encryption_key());
    let cipher = Aes256Gcm::new(key);
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);

    let ciphertext = cipher
        .encrypt(&nonce, text.as_bytes())
        .unwrap_or_else(|_| Vec::new());

    let mut combined = nonce.to_vec();
    combined.extend_from_slice(&ciphertext);
    to_hex(&combined)
}

pub fn decrypt_content(hex_str: &str) -> Result<String, String> {
    let combined = match from_hex(hex_str) {
        Ok(bytes) => bytes,
        Err(_) => return Ok(hex_str.to_string()),
    };
    if combined.len() < 12 {
        return Ok(hex_str.to_string());
    }

    let (nonce_bytes, ciphertext) = combined.split_at(12);
    let nonce = Nonce::from_slice(nonce_bytes);

    let key = Key::<Aes256Gcm>::from_slice(get_encryption_key());
    let cipher = Aes256Gcm::new(key);

    match cipher.decrypt(nonce, ciphertext) {
        Ok(plaintext) => String::from_utf8(plaintext).map_err(|e| e.to_string()),
        Err(_) => Err("Decryption failed".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hash_path() {
        let p1 = "C:\\Users\\jenit\\Desktop\\BuildPublic\\nori";
        let p2 = "C:\\Users\\jenit\\Desktop\\BuildPublic\\nori\\";
        let h1 = hash_path(p1);
        let h2 = hash_path(p2);
        assert_eq!(h1.len(), 16);
        assert_ne!(h1, h2);

        let h1_again = hash_path(p1);
        assert_eq!(h1, h1_again);
    }

    #[test]
    fn duplicate_separators_hash_to_one_project() {
        assert_eq!(hash_path(r"C:\work\haru"), hash_path(r"C:\\work\\haru"));
        assert_eq!(hash_path("C:/WORK/HARU"), hash_path(r"c:\work\haru"));
    }

    #[test]
    fn test_encryption_decryption() {
        let plain = "Hello, world! This is a secret message.";
        let cipher = encrypt_content(plain);
        assert_ne!(plain, cipher);
        let decrypted = decrypt_content(&cipher).unwrap();
        assert_eq!(plain, decrypted);
    }
}
