use crate::retrieval::memory_rag;
use serde_json::json;
use tauri::Emitter;

use super::{decrypt_content, encrypt_content, get_db_connection};

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn save_chat_message(
    app_handle: tauri::AppHandle,
    dir: String,
    role: String,
    content: String,
    command: Option<String>,
    status: Option<String>,
    activities: Option<String>,
    session_id: Option<String>,
) -> Result<i64, String> {
    let conn = get_db_connection(&app_handle, &dir)?;
    let encrypted = encrypt_content(&content);
    let timestamp = chrono::Utc::now().timestamp_millis();

    conn.execute(
        "INSERT INTO chat_history (role, content, command, status, timestamp, activities, session_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![role, encrypted, command, status, timestamp, activities, session_id],
    ).map_err(|e| e.to_string())?;

    let row_id = conn.last_insert_rowid();
    Ok(row_id)
}

#[derive(Clone)]
struct UpdateChatMessageArgs {
    app_handle: tauri::AppHandle,
    dir: String,
    id: i64,
    status: String,
    output: Option<String>,
    exit_code: Option<i32>,
    activities: Option<String>,
    content: Option<String>,
}

fn update_chat_message_impl(args: UpdateChatMessageArgs) -> Result<(), String> {
    let conn = get_db_connection(&args.app_handle, &args.dir)?;
    let encrypted_output = args.output.map(|o| encrypt_content(&o));
    let encrypted_content = args.content.map(|c| encrypt_content(&c));

    if let Some(acts) = args.activities {
        if let Some(ref enc_content) = encrypted_content {
            conn.execute(
                "UPDATE chat_history SET status = ?1, output = ?2, exit_code = ?3, activities = ?4, content = ?5 WHERE id = ?6",
                rusqlite::params![args.status, encrypted_output, args.exit_code, acts, enc_content, args.id],
            ).map_err(|e| e.to_string())?;
        } else {
            conn.execute(
                "UPDATE chat_history SET status = ?1, output = ?2, exit_code = ?3, activities = ?4 WHERE id = ?5",
                rusqlite::params![args.status, encrypted_output, args.exit_code, acts, args.id],
            ).map_err(|e| e.to_string())?;
        }
    } else {
        if let Some(ref enc_content) = encrypted_content {
            conn.execute(
                "UPDATE chat_history SET status = ?1, output = ?2, exit_code = ?3, content = ?4 WHERE id = ?5",
                rusqlite::params![args.status, encrypted_output, args.exit_code, enc_content, args.id],
            ).map_err(|e| e.to_string())?;
        } else {
            conn.execute(
                "UPDATE chat_history SET status = ?1, output = ?2, exit_code = ?3 WHERE id = ?4",
                rusqlite::params![args.status, encrypted_output, args.exit_code, args.id],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    Ok(())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn update_chat_message(
    app_handle: tauri::AppHandle,
    dir: String,
    id: i64,
    status: String,
    output: Option<String>,
    exit_code: Option<i32>,
    activities: Option<String>,
    content: Option<String>,
) -> Result<(), String> {
    update_chat_message_impl(UpdateChatMessageArgs {
        app_handle,
        dir,
        id,
        status,
        output,
        exit_code,
        activities,
        content,
    })
}

#[tauri::command]
pub async fn get_chat_history(
    app_handle: tauri::AppHandle,
    dir: String,
    session_id: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
    let conn = get_db_connection(&app_handle, &dir)?;
    let mut stmt = conn.prepare(
        "SELECT id, role, content, command, status, timestamp, output, exit_code, activities FROM chat_history WHERE session_id IS ?1 ORDER BY id ASC"
    ).map_err(|e| e.to_string())?;

    let rows = stmt.query_map([session_id], |row| {
        let id: i64 = row.get(0)?;
        let role: String = row.get(1)?;
        let content_encrypted: String = row.get(2)?;
        let command: Option<String> = row.get(3)?;
        let status: Option<String> = row.get(4)?;
        let timestamp: i64 = row.get(5)?;
        let output_encrypted: Option<String> = row.get(6).unwrap_or(None);
        let exit_code: Option<i32> = row.get(7).unwrap_or(None);
        let activities: Option<String> = row.get(8).unwrap_or(None);
        Ok((id, role, content_encrypted, command, status, timestamp, output_encrypted, exit_code, activities))
    }).map_err(|e| e.to_string())?;

    let mut history = Vec::new();
    for (id, role, content_encrypted, command, status, timestamp, output_encrypted, exit_code, activities) in rows.flatten() {
        let content = match decrypt_content(&content_encrypted) {
            Ok(c) => c,
            Err(_) => {
                if content_encrypted.len() >= 24 && content_encrypted.chars().all(|c| c.is_ascii_hexdigit()) {
                    continue;
                }
                content_encrypted.clone()
            }
        };
        let output = output_encrypted.and_then(|enc| decrypt_content(&enc).ok());
        history.push(json!({
            "id": id,
            "role": role,
            "content": content,
            "command": command,
            "status": status,
            "timestamp": timestamp,
            "output": output,
            "exit_code": exit_code,
            "activities": activities
        }));
    }

    Ok(history)
    })
    .await
    .map_err(|e| format!("get_chat_history join failed: {}", e))?
}

/// Persist one memory item across the three tables every memory reader looks
/// at, in one transaction on one connection:
///
///   1. `pilot_memory` — the encrypted record `memory_search` reads back,
///   2. `memory_embeddings` — the derived RAG chunks, reindexed from (1),
///   3. `knowledge_facts` — the copy the Knowledge view and the knowledge
///      retrieval path list.
///
/// One connection, not two. The memory schema and the project schema are the
/// same database file (`memory::schema` delegates to `db`), so the old second
/// `get_memory_db_connection` checkout came from the same pool. Under load
/// every save held one connection while waiting for a second one: with the
/// pool exhausted, each caller waited out the five-second checkout timeout for
/// a connection only it could release. One transaction also makes the three
/// copies atomic, so a partial failure can no longer leave them disagreeing.
///
/// Values are sealed on write (see `retrieval::memory_rag` and
/// `memory::knowledge`); `key` stays plaintext because it is the identifier
/// every table joins on.
pub fn write_memory_item(
    conn: &rusqlite::Connection,
    key: &str,
    value: &str,
    confidence: f64,
    source: Option<&str>,
    now: i64,
) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT OR REPLACE INTO pilot_memory (key, value, updated_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![key, encrypt_content(value), now],
    )
    .map_err(|e| e.to_string())?;
    memory_rag::index_memory_entry(&tx, key, value)?;
    crate::memory::knowledge::upsert_fact(&tx, key, value, confidence, source, None, now)?;
    tx.commit().map_err(|e| e.to_string())
}

/// Remove one memory item from every table [`write_memory_item`] wrote it to.
/// Dropping only `pilot_memory` used to leave the derived index and the
/// Knowledge copy searchable after the user asked for the item to be gone.
pub fn delete_memory_item_everywhere(conn: &rusqlite::Connection, key: &str) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM pilot_memory WHERE key = ?1",
        rusqlite::params![key],
    )
    .map_err(|e| e.to_string())?;
    memory_rag::delete_memory_entry(&tx, key)?;
    tx.execute(
        "DELETE FROM knowledge_facts WHERE key = ?1",
        rusqlite::params![key],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// Core of the `save_memory_item` tool/command, without the Tauri handle so the
/// write path is testable and reusable by the memory subsystem.
///
/// Keys under the reserved `preference:` namespace are a typed record, not an
/// opaque blob: they are validated, merged by kind + scope and canonicalised by
/// [`crate::memory::preferences::apply_kv_write`] before anything is stored.
pub fn save_memory_item_in(
    conn: &rusqlite::Connection,
    dir: &str,
    key: &str,
    value: &str,
) -> Result<(), String> {
    let now = chrono::Utc::now().timestamp_millis();
    if crate::memory::preferences::is_preference_key(key) {
        crate::memory::preferences::apply_kv_write(conn, dir, key, value, now)?;
        return Ok(());
    }
    write_memory_item(conn, key, value, 1.0, Some("agent"), now)
}

#[tauri::command]
pub fn save_memory_item(
    app_handle: tauri::AppHandle,
    dir: String,
    key: String,
    value: String,
) -> Result<(), String> {
    let conn = get_db_connection(&app_handle, &dir)?;
    save_memory_item_in(&conn, &dir, &key, &value)
}

/// Ceiling on the key/value dump the Knowledge view reads. Complete for any
/// realistic store; a pathological one is truncated (loudly) instead of being
/// loaded into RAM in full.
pub const MEMORY_DUMP_MAX: usize = 10_000;

/// Core of `get_all_memory`, ordered newest first and bounded.
pub fn get_all_memory_in(
    conn: &rusqlite::Connection,
) -> Result<std::collections::HashMap<String, String>, String> {
    let total: i64 = conn
        .query_row("SELECT COUNT(*) FROM pilot_memory", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if total as usize > MEMORY_DUMP_MAX {
        tracing::warn!(
            total,
            cap = MEMORY_DUMP_MAX,
            "pilot_memory dump truncated at the cap"
        );
    }
    let mut stmt = conn
        .prepare("SELECT key, value FROM pilot_memory ORDER BY updated_at DESC LIMIT ?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([MEMORY_DUMP_MAX as i64], |row| {
            let key: String = row.get(0)?;
            let value_encrypted: String = row.get(1)?;
            Ok((key, value_encrypted))
        })
        .map_err(|e| e.to_string())?;

    let mut memory = std::collections::HashMap::new();
    for (key, value_encrypted) in rows.flatten() {
        if let Ok(value) = decrypt_content(&value_encrypted) {
            memory.insert(key, value);
        }
    }
    Ok(memory)
}

#[tauri::command]
pub fn get_all_memory(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<std::collections::HashMap<String, String>, String> {
    let conn = get_db_connection(&app_handle, &dir)?;
    get_all_memory_in(&conn)
}

/// Delete one memory item from every place [`save_memory_item`] wrote it: the
/// encrypted `pilot_memory` record, the derived `memory_embeddings` chunks and
/// the `knowledge_facts` copy. Dropping only the first left the other two
/// searchable, so a forgotten key stayed reachable through `memory_search` and
/// the Knowledge view long after the user asked for it to be gone.
#[tauri::command]
pub fn delete_memory_item(
    app_handle: tauri::AppHandle,
    dir: String,
    key: String,
) -> Result<(), String> {
    let conn = get_db_connection(&app_handle, &dir)?;
    delete_memory_item_everywhere(&conn, &key)
}

/// Rows one search will decrypt before stopping. The value half of the
/// predicate can only run after decryption, so this bounds CPU and I/O per
/// call instead of walking the whole table.
pub const MEMORY_SEARCH_SCAN_MAX: usize = 500;
/// Results one search will return, whatever the caller asks for.
pub const MEMORY_SEARCH_RESULT_MAX: usize = 100;

/// Core of `search_memory`, bounded like `knowledge::search_by_query`:
/// candidate rows come from the plaintext key match plus a bounded
/// most-recently-updated window (the only way to reach a term that appears
/// solely in an encrypted value), then the value predicate runs in Rust.
pub fn search_memory_in(
    conn: &rusqlite::Connection,
    query: &str,
    limit: usize,
) -> Result<std::collections::HashMap<String, String>, String> {
    let needle = query.to_ascii_lowercase();
    if needle.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let want = limit.clamp(1, MEMORY_SEARCH_RESULT_MAX);
    let like = format!("%{}%", needle);
    let mut stmt = conn
        .prepare(
            "SELECT key, value FROM pilot_memory
             WHERE lower(key) LIKE ?1
                OR key IN (SELECT key FROM pilot_memory ORDER BY updated_at DESC LIMIT ?2)
             ORDER BY updated_at DESC
             LIMIT ?3",
        )
        .map_err(|e| e.to_string())?;

    let mut rows = stmt
        .query(rusqlite::params![
            like,
            MEMORY_SEARCH_SCAN_MAX as i64,
            (MEMORY_SEARCH_SCAN_MAX * 2) as i64
        ])
        .map_err(|e| e.to_string())?;

    let mut memory = std::collections::HashMap::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let key: String = row.get(0).map_err(|e| e.to_string())?;
        let value_encrypted: String = row.get(1).map_err(|e| e.to_string())?;
        if let Ok(value) = decrypt_content(&value_encrypted) {
            if key.to_ascii_lowercase().contains(&needle)
                || value.to_ascii_lowercase().contains(&needle)
            {
                memory.insert(key, value);
                if memory.len() >= want {
                    break;
                }
            }
        }
    }
    Ok(memory)
}

#[tauri::command]
pub fn search_memory(
    app_handle: tauri::AppHandle,
    dir: String,
    query: String,
    limit: Option<usize>,
) -> Result<std::collections::HashMap<String, String>, String> {
    let conn = get_db_connection(&app_handle, &dir)?;
    search_memory_in(&conn, &query, limit.unwrap_or(10))
}

#[tauri::command]
pub fn clear_chat_history(
    app_handle: tauri::AppHandle,
    dir: String,
    session_id: Option<String>,
) -> Result<(), String> {
    let conn = get_db_connection(&app_handle, &dir)?;
    conn.execute(
        "DELETE FROM chat_history WHERE session_id IS ?1",
        [session_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(serde::Serialize, Clone)]
pub struct PilotDonePayload {
    pub exit_code: i32,
    pub output: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandRisk {
    Safe,
    Confirm,
    Blocked,
}

pub fn classify_agent_command(command: &str) -> (CommandRisk, &'static str) {
    let lower = command.to_ascii_lowercase();
    let compact = lower.replace('\r', "\n");

    let blocked_needles = [
        (
            "git reset --hard",
            "irreversible git reset is blocked for Pilot",
        ),
        (
            "git clean -fd",
            "irreversible git clean is blocked for Pilot",
        ),
        (
            "git clean -fx",
            "irreversible git clean is blocked for Pilot",
        ),
        ("git push --force", "force-push is blocked for Pilot"),
        ("git push -f", "force-push is blocked for Pilot"),
        ("git push --mirror", "mirror push is blocked for Pilot"),
        (" docker system prune", "Docker prune is blocked for Pilot"),
        (
            " docker volume prune",
            "Docker volume prune is blocked for Pilot",
        ),
        (" diskpart", "system disk operations are blocked for Pilot"),
        ("shutdown", "system shutdown is blocked for Pilot"),
        ("restart-computer", "system restart is blocked for Pilot"),
        (
            "drop table",
            "destructive database operation is blocked for Pilot",
        ),
        (
            "truncate table",
            "destructive database operation is blocked for Pilot",
        ),
        (
            "set-executionpolicy",
            "execution policy changes are blocked for Pilot",
        ),
        ("reg delete", "registry deletion is blocked for Pilot"),
        ("c:\\windows", "Windows system files are blocked for Pilot"),
        ("c:/windows", "Windows system files are blocked for Pilot"),
        ("%systemroot%", "Windows system files are blocked for Pilot"),
        ("%windir%", "Windows system files are blocked for Pilot"),
        ("/etc/shadow", "OS credential stores are blocked for Pilot"),
        ("id_rsa", "SSH keys are blocked for Pilot"),
        ("id_ed25519", "SSH keys are blocked for Pilot"),
        ("id_ecdsa", "SSH keys are blocked for Pilot"),
        (".ssh", "SSH keys are blocked for Pilot"),
        (
            "cmdkey",
            "the Windows credential store is blocked for Pilot",
        ),
        (
            "security find-generic-password",
            "the macOS keychain is blocked for Pilot",
        ),
        (
            "credentials.json",
            "credential stores are blocked for Pilot",
        ),
        (
            "login data",
            "browser credential stores are blocked for Pilot",
        ),
        (
            "cookies.sqlite",
            "browser credential stores are blocked for Pilot",
        ),
        (".netrc", "credential stores are blocked for Pilot"),
        (".pypirc", "credential stores are blocked for Pilot"),
    ];

    for (needle, reason) in blocked_needles {
        if compact.contains(needle) || compact.starts_with(needle.trim_start()) {
            return (CommandRisk::Blocked, reason);
        }
    }

    // Cargo's diagnostic selector contains "format ". Check every occurrence
    // so a later command in the same input still goes through the disk guard.
    if compact
        .match_indices("format ")
        .any(|(offset, _)| !compact[..offset].ends_with(" --message-"))
    {
        return (
            CommandRisk::Blocked,
            "format operations are blocked for Pilot",
        );
    }

    let confirm_needles = [
        ("remove-item", "file deletion requires explicit approval"),
        ("rm ", "file deletion requires explicit approval"),
        ("del ", "file deletion requires explicit approval"),
        ("rmdir", "directory deletion requires explicit approval"),
        ("git commit", "git mutation requires explicit approval"),
        ("git push", "git remote mutation requires explicit approval"),
        ("git pull", "git remote mutation requires explicit approval"),
        (
            "git checkout",
            "git workspace mutation requires explicit approval",
        ),
        (
            "git switch",
            "git workspace mutation requires explicit approval",
        ),
        (
            "git merge",
            "git workspace mutation requires explicit approval",
        ),
        (
            "git rebase",
            "git history mutation requires explicit approval",
        ),
        ("git add", "git index mutation requires explicit approval"),
        (
            "git restore",
            "git workspace mutation requires explicit approval",
        ),
        ("docker rm", "Docker deletion requires explicit approval"),
        (
            "docker rmi",
            "Docker image deletion requires explicit approval",
        ),
        (
            "docker stop",
            "Docker state change requires explicit approval",
        ),
        (
            "docker restart",
            "Docker state change requires explicit approval",
        ),
        (
            "docker compose down",
            "Docker compose state change requires explicit approval",
        ),
        (
            "npm install",
            "dependency changes require explicit approval",
        ),
        ("npm add", "dependency changes require explicit approval"),
        ("pnpm add", "dependency changes require explicit approval"),
        ("yarn add", "dependency changes require explicit approval"),
        (
            "cargo install",
            "tool installation requires explicit approval",
        ),
        ("go install", "tool installation requires explicit approval"),
        (
            "pip install",
            "package installation requires explicit approval",
        ),
        ("ssh ", "remote execution requires explicit approval"),
        ("scp ", "remote transfer requires explicit approval"),
        ("curl ", "network command requires explicit approval"),
        (
            "invoke-webrequest",
            "network command requires explicit approval",
        ),
        ("wget ", "network command requires explicit approval"),
    ];

    for (needle, reason) in confirm_needles {
        if compact.contains(needle) || compact.starts_with(needle.trim_start()) {
            return (CommandRisk::Confirm, reason);
        }
    }

    if compact.contains(';')
        || compact.contains("&&")
        || compact.contains("||")
        || compact.contains('|')
    {
        return (
            CommandRisk::Confirm,
            "chained shell operations require explicit approval",
        );
    }

    let nav_cmds = [
        "cd ",
        "cd\n",
        "cd\r",
        "pushd ",
        "popd",
        "set-location ",
        "get-location",
        "pwd",
    ];
    if nav_cmds
        .iter()
        .any(|n| compact.trim_start().starts_with(n) || compact.trim() == *n)
    {
        return (CommandRisk::Safe, "directory navigation command");
    }

    (CommandRisk::Safe, "safe command")
}

/// Verbs that make a command mutating: a command that both mutates and names
/// an absolute path outside the project root is a write outside the sandbox.
const MUTATING_VERBS: &[&str] = &[
    "rm ",
    "rmdir",
    "del ",
    "erase ",
    "remove-item",
    "mv ",
    "move-item",
    "cp ",
    "copy-item",
    "mkdir",
    "new-item",
    "touch ",
    "set-content",
    "add-content",
    "out-file",
    "tee ",
    "install ",
    "git clone",
    "git checkout",
    "git mv",
    "tar ",
    "unzip",
    "shred ",
    "truncate",
];

const RECURSIVE_DELETE_VERBS: &[&str] = &[
    "rm -rf",
    "rm -fr",
    "rm -r ",
    "rmdir /s",
    "remove-item -recurse",
    "rm -rf/",
    "del /s",
];

/// Programs whose `/word` arguments are Windows switches, not paths
/// (`tasklist /FI …`, `ipconfig /all`, `cmdkey /list`). A slash-word after
/// one of these is a flag; the same shape after `rm`/`cp`/`cat` (`/etc`,
/// `/abs`) stays a path candidate. Mirrors `router/policy.rs`.
const WINDOWS_SWITCH_PROGRAMS: &[&str] = &[
    "tasklist",
    "taskkill",
    "ipconfig",
    "ping",
    "tracert",
    "pathping",
    "netstat",
    "nbtstat",
    "arp",
    "route",
    "nslookup",
    "shutdown",
    "cmdkey",
    "sc",
    "attrib",
    "powercfg",
    "systeminfo",
    "driverquery",
    "fsutil",
    "schtasks",
    "reg",
    "hostname",
    "whoami",
    "qwinsta",
    "qprocess",
    "diskpart",
    "chkdsk",
];

/// One lexed word with the context the path filter needs: the program of its
/// simple-command segment, and whether it is a redirection target.
struct LexedWord {
    text: String,
    program: String,
    after_redirect: bool,
}

/// Lowercased program name for a segment: basename without `.exe`.
fn segment_program(word: &str) -> String {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let lower = base.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

/// Shell-aware lexing: whitespace inside quotes does not split, unquoted
/// `& | ; ( ) < >` and newlines separate words/segments, and a word after
/// `>`/`<` is marked as a redirection target (so `2>&1` lexes as the words
/// `2` and `1` around the operators, never as a path, while `> /etc/log`
/// still yields its target). Backslash outside quotes is an ordinary char —
/// Windows paths use it as a separator and must not escape the next letter.
/// Mirrors `router/policy.rs`, which is the same port in the other direction.
fn lex_command_words(command: &str) -> Vec<LexedWord> {
    let mut words: Vec<LexedWord> = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut program = String::new();
    let mut seg_words = 0usize;
    let mut after_redirect = false;

    macro_rules! flush_word {
        () => {{
            if !cur.is_empty() {
                let text = cur.trim_matches(|c| c == ',' || c == '`').to_string();
                cur.clear();
                if !text.is_empty() {
                    if seg_words == 0 {
                        program = segment_program(&text);
                    }
                    words.push(LexedWord {
                        text,
                        program: program.clone(),
                        after_redirect,
                    });
                    seg_words += 1;
                    after_redirect = false;
                }
            }
        }};
    }
    macro_rules! break_segment {
        () => {{
            flush_word!();
            program.clear();
            seg_words = 0;
            after_redirect = false;
        }};
    }

    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                cur.push(c);
            }
            continue;
        }
        if in_double {
            match c {
                '"' => in_double = false,
                '\\' => match chars.peek() {
                    Some(&'"') | Some(&'\\') => {
                        cur.push(chars.next().unwrap());
                    }
                    _ => cur.push('\\'),
                },
                _ => cur.push(c),
            }
            continue;
        }
        match c {
            '\'' => in_single = true,
            '"' => in_double = true,
            ' ' | '\t' | '\r' => flush_word!(),
            '\n' | ';' | '&' | '|' | '(' | ')' => break_segment!(),
            '<' | '>' => {
                break_segment!();
                after_redirect = true;
            }
            _ => cur.push(c),
        }
    }
    flush_word!();
    words
}

/// Whether a lexed word is a path candidate. Dash flags are never paths;
/// bare program names have no path shape and are excluded by construction.
/// A `/word` with no further separator or dot is a Windows switch when it
/// follows a switch-taking program (`tasklist /FI`) or is a short all-caps
/// cluster (`/FI`, `/FO`); otherwise it is a single-segment absolute path
/// (`/etc`) and stays a candidate.
fn is_path_like_word(word: &LexedWord) -> bool {
    let t = &word.text;
    if t.is_empty() || t.starts_with('-') {
        return false;
    }
    if t.starts_with('~') {
        return true;
    }
    if t.starts_with("./") || t.starts_with("../") || t.starts_with(".\\") || t.starts_with("..\\")
    {
        return true;
    }
    let b = t.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return true;
    }
    if t.starts_with('/') {
        if word.after_redirect {
            return true;
        }
        let rest = &t[1..];
        let alpha_only = !rest.is_empty() && rest.bytes().all(|c| c.is_ascii_alphabetic());
        if alpha_only && WINDOWS_SWITCH_PROGRAMS.contains(&word.program.as_str()) {
            return false;
        }
        if !rest.is_empty() && rest.len() <= 3 && rest.bytes().all(|c| c.is_ascii_uppercase()) {
            return false;
        }
        return true;
    }
    if t.starts_with('\\') && t[1..].contains('\\') {
        return true;
    }
    false
}

/// Split a shell command into path-ish tokens, stripping quotes and trailing
/// punctuation so `rm -rf "C:\Users\me"` yields `C:\Users\me`.
fn command_path_tokens(command: &str) -> Vec<String> {
    lex_command_words(command)
        .into_iter()
        .filter(is_path_like_word)
        .map(|w| w.text)
        .collect()
}

/// Absolute path outside `sandbox_root`? Compared case-insensitively on
/// Windows, `..` segments are resolved first.
fn escapes_root(candidate: &str, sandbox_root: &str) -> bool {
    use std::path::{Component, Path, PathBuf};
    let root = sandbox_root.trim_end_matches(['/', '\\']);
    let norm = |p: &str| {
        let mut acc = PathBuf::new();
        let mut parts: Vec<String> = p
            .replace('\\', "/")
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        if !p.starts_with('/') && !Path::new(p).is_absolute() {
            parts.insert(0, root.replace('\\', "/"));
        }
        for part in parts {
            if part == "." {
                continue;
            }
            if part == ".." {
                acc.pop();
                continue;
            }
            acc.push(part);
        }
        acc.to_string_lossy().to_lowercase().replace('\\', "/")
    };
    let target = norm(candidate);
    let base = norm(root);
    if target.is_empty() || base.is_empty() {
        return true;
    }
    // A drive-relative or UNC-ish token is never inside the project.
    if let Some(Component::Prefix(_)) = Path::new(candidate).components().next() {
        return !target.starts_with(&format!("{}/", base));
    }
    !target.starts_with(&format!("{}/", base)) && target != base
}

/// Root-aware variant of `classify_agent_command`: the pure classifier cannot
/// tell `rm -rf ./build` (fine) from `rm -rf C:\Users\me` (fatal), so the
/// recursive-delete and out-of-root write rules are layered on top.
pub fn classify_agent_command_in_sandbox(
    command: &str,
    sandbox_root: &str,
) -> (CommandRisk, &'static str) {
    let lower = command.to_ascii_lowercase();
    if lower.trim().is_empty() {
        return (CommandRisk::Safe, "empty command");
    }
    let is_recursive_delete = RECURSIVE_DELETE_VERBS.iter().any(|v| lower.contains(v));
    let is_mutating = MUTATING_VERBS.iter().any(|v| lower.contains(v));

    for token in command_path_tokens(command) {
        // Commands may cd outside the project to start a dev server or read a
        // log; the file tools remain confined. Keep the one catastrophic
        // exception: a recursive delete that names a path outside the project.
        let absolute = std::path::Path::new(&token).is_absolute()
            || token.starts_with('~')
            || token.starts_with("../")
            || token.starts_with('/');
        if !is_recursive_delete || !absolute || !escapes_root(&token, sandbox_root) {
            continue;
        }
        return (
            CommandRisk::Blocked,
            "recursive delete outside the project is blocked for Pilot",
        );
    }

    if is_recursive_delete && !is_mutating {
        return (
            CommandRisk::Blocked,
            "recursive delete is blocked for Pilot",
        );
    }

    classify_agent_command(command)
}

pub fn check_sandbox_violations(command: &str, sandbox_root: &str) -> Option<String> {
    use std::path::Path;

    let lower = command.to_ascii_lowercase();
    let root = Path::new(sandbox_root);
    let root_lower = sandbox_root.to_ascii_lowercase().replace('\\', "/");

    let trimmed_lower = lower.trim();
    if trimmed_lower.starts_with("cd ")
        || trimmed_lower.starts_with("set-location ")
        || trimmed_lower.starts_with("pushd ")
        || trimmed_lower == "cd"
        || trimmed_lower == "pwd"
        || trimmed_lower == "get-location"
    {
        return None;
    }

    let hard_blocked: &[(&str, &str)] = &[
        (
            "curl -o",
            "network write (curl -o) is not allowed in sandbox mode",
        ),
        (
            "curl --output",
            "network write (curl --output) is not allowed in sandbox mode",
        ),
        (
            "wget -o",
            "network write (wget -o) is not allowed in sandbox mode",
        ),
        (
            "wget --output-document",
            "network write (wget --output-document) is not allowed in sandbox mode",
        ),
        ("ssh ", "remote shell (ssh) is not allowed in sandbox mode"),
        (
            "scp ",
            "remote file copy (scp) is not allowed in sandbox mode",
        ),
        ("sftp ", "remote SFTP is not allowed in sandbox mode"),
        ("reg add", "registry write is not allowed in sandbox mode"),
        (
            "new-itemproperty",
            "registry write is not allowed in sandbox mode",
        ),
        (
            "set-itemproperty -path hklm",
            "registry write is not allowed in sandbox mode",
        ),
        (
            "set-itemproperty -path hkcu",
            "registry write is not allowed in sandbox mode",
        ),
    ];

    for (needle, reason) in hard_blocked {
        if lower.contains(needle) {
            return Some(reason.to_string());
        }
    }

    let system_prefixes = [
        "c:/windows",
        "c:/program files",
        "c:/system32",
        "/etc/",
        "/usr/",
        "/var/",
        "/root/",
        "/opt/",
        "/sys/",
        "/proc/",
        "%systemroot%",
        "%windir%",
        "%programfiles%",
    ];

    for prefix in system_prefixes {
        let norm_prefix = prefix.replace('\\', "/");
        if lower.replace('\\', "/").contains(&norm_prefix) && !root_lower.starts_with(&norm_prefix)
        {
            return Some(format!(
                "system path ({}) is not allowed in sandbox mode",
                prefix
            ));
        }
    }

    let escape_count = command
        .split(['/', '\\', ' '])
        .filter(|s| *s == "..")
        .count();

    if escape_count > 0 {
        let root_depth = root.components().count();
        if escape_count >= root_depth {
            return Some(format!(
                "path traversal ({} '..' segments) would escape the project sandbox",
                escape_count
            ));
        }
    }

    None
}

// msg_ids the user stopped. The runner thread needs this because the Tauri
// command that starts it cannot hand a value back to the closure it spawned;
// the thread consults the set once its readers drain to decide whether the
// row is `cancelled` or `done`.
lazy_static::lazy_static! {
    static ref KILLED_FLAGS: parking_lot::Mutex<std::collections::HashSet<i64>> =
        parking_lot::Mutex::new(std::collections::HashSet::new());
}

#[tauri::command]
pub fn run_command_background(
    app_handle: tauri::AppHandle,
    dir: String,
    command: String,
    msg_id: i64,
    _ssh_host_id: Option<String>,
    allow_dangerous: Option<bool>,
    sandbox_mode: Option<bool>,
) -> Result<(), String> {
    let (risk, reason) = classify_agent_command_in_sandbox(&command, &dir);
    match risk {
        CommandRisk::Blocked => {
            return Err(format!("Pilot blocked this command: {}", reason));
        }
        CommandRisk::Confirm if allow_dangerous != Some(true) => {
            return Err(format!("Pilot requires explicit approval: {}", reason));
        }
        _ => {}
    }

    if sandbox_mode == Some(true) {
        let sandbox_errors = check_sandbox_violations(&command, &dir);
        if let Some(violation) = sandbox_errors {
            tracing::warn!(msg_id, violation = %violation, "Sandbox blocked command");
            return Err(format!("🛡 Sandbox blocked: {}", violation));
        }
        tracing::info!(msg_id, "Command passed sandbox checks");
    }

    let app_handle_clone = app_handle.clone();
    let dir_clone = dir.clone();
    let command_clone = command.clone();

    std::thread::spawn(move || {
        let msg_id_val = msg_id;
        let run_cmd = || -> Result<(String, i32), String> {
            use std::io::BufRead;
            #[cfg(windows)]
            let mut cmd = {
                let mut c = crate::proc::hidden_cmd("powershell.exe");
                c.args([
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    &command_clone,
                ]);
                c
            };
            #[cfg(not(windows))]
            let mut cmd = {
                let mut c = crate::proc::hidden_cmd("/bin/sh");
                c.args(["-c", &command_clone]);
                c
            };

            cmd.current_dir(std::path::PathBuf::from(&dir_clone));
            cmd.stdout(std::process::Stdio::piped());
            cmd.stderr(std::process::Stdio::piped());

            let mut child = cmd.spawn().map_err(|e| e.to_string())?;
            // Register the pid so the composer's Stop button can kill this whole
            // process tree - the pid used to be discarded into `_pid`, which is
            // why `kill_background_command` could never stop anything.
            let child_pid = child.id();
            crate::background::jobs::track_process(msg_id_val, child_pid);

            let stdout_reader = child.stdout.take().map(std::io::BufReader::new);
            let stderr_reader = child.stderr.take().map(std::io::BufReader::new);

            let app_h = app_handle_clone.clone();

            let (tx, rx) = std::sync::mpsc::channel::<(String, bool)>();

            if let Some(reader) = stdout_reader {
                let tx_stdout = tx.clone();
                let app_h_stdout = app_h.clone();
                std::thread::spawn(move || {
                    for line in reader.lines().map_while(Result::ok) {
                        let formatted = line.clone() + "\n";
                        let _ = app_h_stdout.emit(
                            &format!("pilot-command-output-{}", msg_id_val),
                            formatted.clone(),
                        );
                        let _ = tx_stdout.send((formatted, true));
                    }
                });
            }

            if let Some(reader) = stderr_reader {
                let tx_stderr = tx.clone();
                let app_h_stderr = app_h.clone();
                std::thread::spawn(move || {
                    for line in reader.lines().map_while(Result::ok) {
                        let formatted = line.clone() + "\n";
                        let _ = app_h_stderr.emit(
                            &format!("pilot-command-output-{}", msg_id_val),
                            formatted.clone(),
                        );
                        let _ = tx_stderr.send((formatted, false));
                    }
                });
            }

            drop(tx);

            let mut full_output = String::new();
            while let Ok((text, _)) = rx.recv() {
                full_output.push_str(&text);
            }

            let status = child.wait().map_err(|e| e.to_string())?;
            let exit_code = status.code().unwrap_or(0);

            Ok((full_output, exit_code))
        };

        let (output, exit_code) = match run_cmd() {
            Ok((out, code)) => (out, code),
            Err(e) => (format!("Error: {}", e), -1),
        };

        // The process is gone: stop advertising it as killable, otherwise a
        // later Stop would target a pid the OS may have already recycled.
        crate::background::jobs::untrack_process(msg_id);
        let was_killed = KILLED_FLAGS.lock().remove(&msg_id);
        if was_killed {
            if let Ok(conn) = get_db_connection(&app_handle_clone, &dir_clone) {
                let encrypted_output = encrypt_content(&output);
                let _ = conn.execute(
                    "UPDATE chat_history SET status = 'cancelled', output = ?1, exit_code = ?2 WHERE id = ?3",
                    rusqlite::params![encrypted_output, exit_code, msg_id],
                );
            }
            let _ = app_handle_clone.emit(
                &format!("pilot-command-done-{}", msg_id),
                PilotDonePayload { exit_code, output },
            );
            return;
        }

        if let Ok(conn) = get_db_connection(&app_handle_clone, &dir_clone) {
            let encrypted_output = encrypt_content(&output);
            let _ = conn.execute(
                "UPDATE chat_history SET status = 'done', output = ?1, exit_code = ?2 WHERE id = ?3",
                rusqlite::params![encrypted_output, exit_code, msg_id],
            );
        }

        let _ = app_handle_clone.emit(
            &format!("pilot-command-done-{}", msg_id),
            PilotDonePayload { exit_code, output },
        );
    });

    Ok(())
}

/// Stop a background command spawned by `run_command_background`.
///
/// Kills the whole process tree (`taskkill /F /T` on Windows, `killpg` on unix)
/// via the shared tracker in `background::jobs`, then marks the message so the
/// chat row reflects the cancellation. Errors are propagated: a stop that
/// killed nothing must not report success.
#[tauri::command]
pub fn kill_background_command(
    app_handle: tauri::AppHandle,
    msg_id: i64,
    dir: Option<String>,
) -> Result<(), String> {
    crate::background::jobs::kill_tracked_process(msg_id)?;
    KILLED_FLAGS.lock().insert(msg_id);
    if let Some(dir) = dir.filter(|d| !d.trim().is_empty()) {
        if let Ok(conn) = get_db_connection(&app_handle, &dir) {
            let _ = conn.execute(
                "UPDATE chat_history SET status = 'cancelled' WHERE id = ?1 AND status = 'running'",
                rusqlite::params![msg_id],
            );
        }
    }
    tracing::info!(msg_id, "background command killed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn risk(command: &str) -> CommandRisk {
        classify_agent_command(command).0
    }

    #[test]
    fn the_knowledge_mirror_of_a_memory_item_is_sealed_and_lands_on_one_row() {
        // `save_memory_item` needs a `tauri::AppHandle`, so it cannot be driven
        // from a unit test — but everything it does to `knowledge_facts` is the
        // one call below, so exercising that call with the same arguments pins
        // both properties this write site is responsible for. Before the fix this
        // statement stored `value` verbatim next to the AES-256-GCM copy in
        // `pilot_memory`, and used a different id scheme than
        // `store_knowledge_fact`, so a key written from both sides ended up
        // rejected by `UNIQUE (key)` or duplicated under two ids.
        use rusqlite::Connection;

        let conn = Connection::open_in_memory().expect("open in-memory db");
        crate::db::schema::initialize_all_tables(&conn).expect("init schema");

        let secret = "the staging deploy token is hunter2";
        for (key, updated_at) in [("deploy_token", 1_000i64), ("deploy_token", 2_000)] {
            crate::memory::knowledge::upsert_fact(
                &conn,
                key,
                secret,
                1.0,
                Some("agent"),
                None,
                updated_at,
            )
            .expect("knowledge mirror write");
        }

        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM knowledge_facts WHERE key = 'deploy_token'",
                [],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(
            rows, 1,
            "re-saving a memory key must not duplicate the knowledge row"
        );

        let stored: String = conn
            .query_row(
                "SELECT value FROM knowledge_facts WHERE key = 'deploy_token'",
                [],
                |row| row.get(0),
            )
            .expect("read value");
        assert!(
            !stored.contains("hunter2"),
            "the knowledge mirror leaked the value: {stored}"
        );

        let id: String = conn
            .query_row(
                "SELECT id FROM knowledge_facts WHERE key = 'deploy_token'",
                [],
                |row| row.get(0),
            )
            .expect("read id");
        assert_eq!(
            id,
            crate::memory::knowledge::fact_id("deploy_token"),
            "the agent write path must use the same id scheme as store_knowledge_fact"
        );
    }

    #[test]
    fn killing_an_untracked_command_fails_loudly() {
        // The composer's Stop button must not report success when there is no
        // live process to kill, and must not leave a stale "killed" flag behind.
        let err = crate::background::jobs::kill_tracked_process(i64::MAX).unwrap_err();
        assert!(err.contains("No live background process"));
        assert!(!KILLED_FLAGS.lock().contains(&i64::MAX));
    }

    #[test]
    fn cargo_diagnostics_do_not_mask_disk_operations() {
        let check = "cargo check -p aleph --message-format short";
        assert_eq!(risk(check), risk("cargo check -p aleph"));
        assert_eq!(risk(&format!("{check}; format D:")), CommandRisk::Blocked);
    }

    #[test]
    fn safe_commands_pass() {
        for cmd in [
            "ls -la",
            "cargo check",
            "npm run test",
            "git status",
            "git diff",
            "pwd",
        ] {
            assert_eq!(risk(cmd), CommandRisk::Safe, "{}", cmd);
        }
    }

    #[test]
    fn mutating_commands_require_confirm() {
        for cmd in [
            "git push origin main",
            "git commit -m wip",
            "rm build/out.js",
            "docker stop web",
            "npm install left-pad",
            "curl https://example.com",
        ] {
            assert_eq!(risk(cmd), CommandRisk::Confirm, "{}", cmd);
        }
    }

    #[test]
    fn chained_commands_require_confirm() {
        for cmd in ["ls && rm -rf x", "echo a; echo b", "a | b", "a || b"] {
            assert_eq!(risk(cmd), CommandRisk::Confirm, "{}", cmd);
        }
    }

    #[test]
    fn force_push_is_blocked() {
        assert_eq!(risk("git push --force origin main"), CommandRisk::Blocked);
        assert_eq!(risk("git push -f"), CommandRisk::Blocked);
        assert_eq!(risk("git push --mirror origin"), CommandRisk::Blocked);
    }

    #[test]
    fn git_reset_hard_and_clean_are_blocked() {
        assert_eq!(risk("git reset --hard HEAD~2"), CommandRisk::Blocked);
        assert_eq!(risk("git clean -fd"), CommandRisk::Blocked);
    }

    #[test]
    fn docker_system_prune_is_blocked() {
        assert_eq!(risk("docker system prune -af"), CommandRisk::Blocked);
        assert_eq!(risk("docker volume prune"), CommandRisk::Blocked);
    }

    #[test]
    fn windows_and_credential_paths_are_blocked() {
        for cmd in [
            "type C:\\Windows\\System32\\drivers\\etc\\hosts",
            "del c:/windows/system32/cmd.exe",
            "copy id_rsa.pub backup",
            "cat ~/.ssh/config",
            "cmdkey /list",
            "type %APPDATA%\\.aws\\credentials.json",
        ] {
            assert_eq!(risk(cmd), CommandRisk::Blocked, "{}", cmd);
        }
    }

    #[test]
    fn in_project_recursive_delete_still_needs_confirmation() {
        let root = if cfg!(windows) {
            "C:\\work\\proj"
        } else {
            "/work/proj"
        };
        let (r, _) = classify_agent_command_in_sandbox("rm -rf ./build", root);
        assert_eq!(r, CommandRisk::Confirm);
    }

    #[test]
    fn recursive_delete_outside_project_is_blocked() {
        #[cfg(windows)]
        {
            let (r, reason) =
                classify_agent_command_in_sandbox("rm -rf C:\\Users\\someone", "C:\\work\\proj");
            assert_eq!(r, CommandRisk::Blocked);
            assert!(reason.contains("recursive delete"));
        }
        #[cfg(not(windows))]
        {
            let (r, reason) = classify_agent_command_in_sandbox("rm -rf /etc/haru", "/work/proj");
            assert_eq!(r, CommandRisk::Blocked);
            assert!(reason.contains("recursive delete"));
        }
    }

    #[test]
    fn writes_outside_project_root_are_allowed_for_commands() {
        #[cfg(windows)]
        {
            let (r, _) = classify_agent_command_in_sandbox(
                "Copy-Item a.txt C:\\Users\\someone\\b.txt",
                "C:\\work\\proj",
            );
            assert_ne!(r, CommandRisk::Blocked);
        }
        #[cfg(not(windows))]
        {
            let (r, _) =
                classify_agent_command_in_sandbox("cp a.txt /etc/haru/b.txt", "/work/proj");
            assert_ne!(r, CommandRisk::Blocked);
        }
    }

    #[test]
    fn commands_may_cd_outside_the_project_to_run_a_server() {
        let root = if cfg!(windows) {
            "C:\\work\\proj"
        } else {
            "/work/proj"
        };
        let command = if cfg!(windows) {
            "cd /d C:\\Users\\someone\\AppData\\Roaming\\logs && npm run dev"
        } else {
            "cd /var/log && npm run dev"
        };
        let (r, reason) = classify_agent_command_in_sandbox(command, root);
        assert_ne!(r, CommandRisk::Blocked, "{reason}");
    }

    #[test]
    fn writes_inside_project_root_are_allowed_through() {
        #[cfg(windows)]
        {
            let (r, _) = classify_agent_command_in_sandbox(
                "Copy-Item a.txt C:\\work\\proj\\sub\\b.txt",
                "C:\\work\\proj",
            );
            assert_ne!(r, CommandRisk::Blocked);
        }
        #[cfg(not(windows))]
        {
            let (r, _) =
                classify_agent_command_in_sandbox("cp a.txt /work/proj/sub/b.txt", "/work/proj");
            assert_ne!(r, CommandRisk::Blocked);
        }
    }

    #[test]
    fn traversal_out_of_root_is_blocked() {
        let (r, _) = classify_agent_command_in_sandbox(
            "rm -rf ../secrets",
            if cfg!(windows) {
                "C:\\work\\proj"
            } else {
                "/work/proj"
            },
        );
        assert_eq!(r, CommandRisk::Blocked);
    }

    #[test]
    fn diagnostics_with_switches_quoted_filters_and_redirection_are_not_paths() {
        // The exact live command: `/FI` switches, a quoted tasklist filter,
        // `&` chaining and `2>&1` redirections are not outside paths.
        let command = "tasklist /FI \"IMAGENAME eq java.exe\" & tasklist /FI \"IMAGENAME eq node.exe\" & echo ---ADB--- & adb devices 2>&1 & echo ---JAVA--- & java -version 2>&1 & echo ---JAVA--- & node -v & npm -v";
        assert!(command_path_tokens(command).is_empty());
        let (r, reason) = classify_agent_command_in_sandbox(command, "/work/proj");
        assert_ne!(r, CommandRisk::Blocked, "{reason}");
        // A real recursive-delete escape still blocks through the same
        // tokenizer, quoted or chained.
        let (r, reason) =
            classify_agent_command_in_sandbox("echo x & rm -rf /etc/haru", "/work/proj");
        assert_eq!(r, CommandRisk::Blocked, "{reason}");
        assert!(reason.contains("recursive delete"), "{reason}");
    }

    #[test]
    fn sandbox_checker_still_flags_system_paths() {
        let root = if cfg!(windows) {
            "C:\\work\\proj"
        } else {
            "/work/proj"
        };
        assert!(check_sandbox_violations("type C:\\Windows\\System32\\x", root).is_some());
        assert!(check_sandbox_violations("ls -la", root).is_none());
    }
}
