//! Code-lens metrics for the editor (`textDocument/codeLens` is never used - see
//! the note on [`get_code_lens_metrics`]).
//!
//! The language servers HARU runs are inconsistent about code lenses: tsserver
//! needs `referencesCodeLens.enabled`, gopls needs the matching
//! `gopls.codeLens` setting, and rust-analyzer answers only for lenses a
//! particular client asks for. A lens that silently never appears is worse than
//! no lens, so the numbers come from the index instead - which HARU already
//! keeps, and which is derived from the same ASTs the servers read.
//!
//! Everything here is a *reference* fact, never an execution fact: there is no
//! test-run or coverage store in the schema (no table holds a run result), so
//! `testFiles` counts the distinct files that look like tests *and* depend on
//! the symbol. It is a "is this exercised by tests" signal, not "N tests pass".
//! Nothing is spawned here - a code lens runs on every model version change, and
//! a process spawn per keystroke is not an option.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::params;
use serde::Serialize;
use tauri::AppHandle;

/// A single file can declare an unbounded number of symbols (a generated file
/// has thousands). The lens is cosmetic, so a hard cap keeps the payload and
/// the per-version query cost bounded.
const MAX_SYMBOLS_PER_FILE: usize = 200;

/// Only these kinds get a lens. Variables and type aliases are noise at this
/// density; a reference count belongs on something a reader can act on.
///
/// The list is the union of the kinds the indexer actually writes: the regex
/// parser (`parser.rs:6`) emits `class`/`function`/`component`/`struct`/`enum`/
/// `interface`/`hook`/`method`/`trait`, and the tree-sitter parser emits
/// `function`/`class`/`struct`/`enum`/`trait`/`interface`/`method`.
const LENS_KINDS: [&str; 9] = [
    "function",
    "method",
    "component",
    "hook",
    "class",
    "struct",
    "enum",
    "trait",
    "interface",
];

/// One symbol's lens inputs. Counts are documented per field because none of
/// them is a call-site count - the index resolves symbols, not occurrences.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeLensSymbol {
    pub name: String,
    /// `function`, `method`, `class`, … as stored in `symbols.kind`.
    pub kind: String,
    /// 1-based, matching editor line numbering. `symbols.line` is already
    /// 1-based in both parsers (`parser.rs:294`, `ts_parser.rs:419`).
    pub line: i64,
    /// 1-based. The tree-sitter parser writes a 1-based column while the regex
    /// parser writes a 0-based one (`parser.rs:322`), so this is `col + 1` and
    /// can sit one character early for regex-parsed files. The lens is
    /// line-anchored, so the column is cosmetic.
    pub column: i64,
    /// Indexed symbols that depend on this one (`symbol_dependencies` reverse
    /// edges, distinct source symbols). The closest thing the index has to
    /// "N references"; per-occurrence counting is the server's job, not the
    /// index's.
    pub dependents: i64,
    /// Distinct files those dependents live in.
    pub dependent_files: i64,
    /// Distinct files that import this symbol (`references_table`). Built from
    /// resolved imports only, so it is a lower bound on real usage.
    pub importers: i64,
    /// Distinct dependent files whose path looks like a test file.
    pub test_files: i64,
    /// The symbol is in a Tarjan strongly-connected component
    /// (`graph_cycles`), so it cannot be changed in isolation.
    pub in_cycle: bool,
}

/// Path shape that marks a file as a test file, for `testFiles`.
///
/// Deliberately conservative: a wrong positive turns "3 test files" into a lie
/// on screen, while a wrong negative just omits a helpful number. Names that
/// merely *contain* "test" (`latest.ts`, `contest.go`, `manifest.json`) are not
/// matched - only directory names, extension infixes and conventional
/// prefixes/suffixes.
pub fn is_test_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_lowercase();
    let mut segments = normalized.split('/').filter(|s| !s.is_empty());
    let Some(file) = segments.next_back() else {
        return false;
    };
    for segment in segments {
        match segment {
            "test" | "tests" | "__tests__" | "__test__" | "spec" | "specs" | "testdata"
            | "testing" => return true,
            _ => {}
        }
    }
    // foo.test.ts / foo.spec.rs / foo.d_test.go
    if file
        .split('.')
        .skip(1)
        .any(|part| part == "test" || part == "spec" || part == "testdata")
    {
        return true;
    }
    // test_helpers.py, user_test.go, user_spec.rb, test.py
    let stem = file.split('.').next().unwrap_or(file);
    stem == "test"
        || stem.starts_with("test_")
        || stem.ends_with("_test")
        || stem.ends_with("_spec")
}

/// Every spelling of `file` that the index might have stored it under.
///
/// The index has never pinned one form: `imports.resolved_path` is written
/// workspace-relative forward-slash (`ws_files::to_rel_forward`), while the
/// initial scan enqueues absolute paths (`manager.rs`, `collect_candidate_files`
/// hands back `WalkDir` entries), so a live database can contain both. Probing
/// all of them is one extra indexed lookup; guessing one and missing returns
/// "no lenses" for every file in the project.
pub fn candidate_index_paths(root: &Path, file: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |candidate: String| {
        let candidate = candidate.replace('\\', "/");
        if !candidate.is_empty() && !out.iter().any(|existing| existing == &candidate) {
            out.push(candidate);
        }
    };
    if let Ok(rel) = file.strip_prefix(root) {
        push(rel.to_string_lossy().to_string());
    }
    push(file.to_string_lossy().to_string());
    out
}

/// `lower(path) IN (…)` for the candidate set. Compared case-insensitively
/// because Windows paths are, and a differently-cased drive letter would
/// otherwise look like an unindexed file.
fn in_clause(count: usize) -> String {
    (1..=count)
        .map(|i| format!("lower(?{})", i))
        .collect::<Vec<_>>()
        .join(", ")
}

fn resolve_file_id(
    conn: &rusqlite::Connection,
    candidates: &[String],
) -> Result<Option<i64>, String> {
    if candidates.is_empty() {
        return Ok(None);
    }
    let sql = format!(
        "SELECT id FROM files WHERE lower(path) IN ({}) LIMIT 1",
        in_clause(candidates.len())
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(candidates.iter()))
        .map_err(|e| e.to_string())?;
    match rows.next().map_err(|e| e.to_string())? {
        Some(row) => Ok(Some(row.get(0).map_err(|e| e.to_string())?)),
        None => Ok(None),
    }
}

fn lens_kind_sql() -> String {
    let quoted = LENS_KINDS
        .iter()
        .map(|kind| format!("'{}'", kind))
        .collect::<Vec<_>>()
        .join(", ");
    format!("kind IN ({})", quoted)
}

/// Per-symbol dependent sets: `(source symbols, source files)`.
///
/// Two sets rather than a row count, because `symbol_dependencies` is unique per
/// `(source_symbol_id, target_symbol_id, relation)` — a pair the builder found
/// both as an import and as a call has two rows and is one dependent. The file
/// set is what `testFiles` counts.
type Dependents = HashMap<i64, (HashSet<i64>, HashSet<String>)>;

fn collect_dependents(conn: &rusqlite::Connection, file_id: i64) -> Result<Dependents, String> {
    let mut out: Dependents = HashMap::new();
    let mut stmt = conn
        .prepare(
            "SELECT d.target_symbol_id, d.source_symbol_id, src.path \
             FROM symbol_dependencies d \
             JOIN files src ON src.id = d.source_file_id \
             WHERE d.target_file_id = ?1",
        )
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query(params![file_id]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let target: i64 = row.get(0).map_err(|e| e.to_string())?;
        let source_symbol: i64 = row.get(1).map_err(|e| e.to_string())?;
        let path: String = row.get(2).map_err(|e| e.to_string())?;
        if source_symbol == target {
            continue; // a symbol that depends on itself is not a dependent
        }
        let entry = out
            .entry(target)
            .or_insert_with(|| (HashSet::new(), HashSet::new()));
        entry.0.insert(source_symbol);
        entry.1.insert(path);
    }
    Ok(out)
}

fn collect_importers(
    conn: &rusqlite::Connection,
    file_id: i64,
) -> Result<HashMap<i64, i64>, String> {
    let mut out: HashMap<i64, i64> = HashMap::new();
    let mut stmt = conn
        .prepare(
            "SELECT r.symbol_id, COUNT(DISTINCT r.file_id) \
             FROM references_table r \
             JOIN symbols s ON s.id = r.symbol_id \
             WHERE s.file_id = ?1 \
             GROUP BY r.symbol_id",
        )
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query(params![file_id]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        out.insert(
            row.get(0).map_err(|e| e.to_string())?,
            row.get(1).map_err(|e| e.to_string())?,
        );
    }
    Ok(out)
}

fn collect_cycles(conn: &rusqlite::Connection, file_id: i64) -> Result<Vec<i64>, String> {
    let mut out: Vec<i64> = Vec::new();
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT gc.symbol_id FROM graph_cycles gc \
             JOIN symbols s ON s.id = gc.symbol_id \
             WHERE s.file_id = ?1",
        )
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query(params![file_id]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        out.push(row.get(0).map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// Every lens-able symbol declared in one file, with its reference metrics.
///
/// Fails closed: the path is rejected when it is not inside `dir`, and a file
/// the index has never seen is an empty list rather than an error (an unindexed
/// project is a normal state, not a failure the editor should surface).
#[tauri::command]
pub async fn get_code_lens_metrics(
    app_handle: AppHandle,
    dir: String,
    file_path: String,
) -> Result<Vec<CodeLensSymbol>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = crate::shell::strip_unc_prefix(PathBuf::from(&dir));
        if root.as_os_str().is_empty() {
            return Err("Code lens needs a project root".to_string());
        }
        let requested = crate::agent_tools::clean(&file_path);
        let absolute = if requested.is_relative() {
            root.join(requested)
        } else {
            requested
        };
        // Fails closed on `..` escapes and on any path outside the project.
        crate::agent_tools::check_scope(&absolute, &dir)?;

        let candidates = candidate_index_paths(&root, &absolute);
        let conn = crate::indexer::db::get_db_connection(&app_handle, &dir)?;
        let Some(file_id) = resolve_file_id(&conn, &candidates)? else {
            return Ok(Vec::new());
        };

        let dependents = collect_dependents(&conn, file_id)?;
        let importers = collect_importers(&conn, file_id)?;
        let cycles = collect_cycles(&conn, file_id)?;
        let cyclic: HashSet<i64> = cycles.into_iter().collect();

        let mut out: Vec<CodeLensSymbol> = Vec::new();
        let sql = format!(
            "SELECT id, name, kind, line, col FROM symbols \
             WHERE file_id = ?1 AND {} \
             ORDER BY line ASC, col ASC LIMIT {}",
            lens_kind_sql(),
            MAX_SYMBOLS_PER_FILE
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![file_id]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let id: i64 = row.get(0).map_err(|e| e.to_string())?;
            let name: String = row.get(1).map_err(|e| e.to_string())?;
            let kind: String = row.get(2).map_err(|e| e.to_string())?;
            let line: i64 = row.get(3).map_err(|e| e.to_string())?;
            let col: i64 = row.get(4).map_err(|e| e.to_string())?;
            if name.is_empty() || line < 1 {
                continue;
            }
            let (dependent_symbols, files) = dependents.get(&id).cloned().unwrap_or_default();
            let dependent_files = files.len() as i64;
            let test_files = files.iter().filter(|path| is_test_path(path)).count() as i64;
            out.push(CodeLensSymbol {
                name,
                kind,
                line,
                column: (col + 1).max(1),
                dependents: dependent_symbols.len() as i64,
                dependent_files,
                importers: importers.get(&id).copied().unwrap_or(0),
                test_files,
                in_cycle: cyclic.contains(&id),
            });
        }
        Ok(out)
    })
    .await
    .map_err(|e| format!("get_code_lens_metrics join failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_paths_are_recognised() {
        for path in [
            "src/foo.test.ts",
            "src/__tests__/foo.ts",
            "tests/test_foo.py",
            "src/foo_test.go",
            "spec/models/user_spec.rb",
            "crates/foo/tests/it_works.rs",
            "src/testing/helper.ts",
            "src/foo.testdata.json",
            "app/test.ts",
        ] {
            assert!(is_test_path(path), "expected a test path: {}", path);
        }
    }

    #[test]
    fn words_that_merely_contain_test_are_not_test_paths() {
        for path in [
            "src/latest.ts",
            "src/contest.go",
            "src/manifest.json",
            "src/protester.py",
            "src/index.ts",
            "src/testingless.ts",
            "",
        ] {
            assert!(!is_test_path(path), "not a test path: {}", path);
        }
    }

    #[test]
    fn backslash_paths_and_case_are_normalised() {
        assert!(is_test_path("Src\\__Tests__\\Foo.Test.ts"));
        assert!(!is_test_path("SRC\\Latest.TS"));
    }

    #[test]
    fn candidates_cover_relative_and_absolute_forms() {
        let root = Path::new("/proj");
        let candidates = candidate_index_paths(root, Path::new("/proj/src/a.rs"));
        assert_eq!(
            candidates,
            vec!["src/a.rs".to_string(), "/proj/src/a.rs".to_string()]
        );
    }

    #[test]
    fn candidates_deduplicate_a_root_relative_file() {
        // A file at the project root has no relative form, so only the absolute
        // one survives - and it is still found.
        let root = Path::new("/proj");
        let candidates = candidate_index_paths(root, Path::new("/proj"));
        assert_eq!(candidates, vec!["/proj".to_string()]);
    }

    #[test]
    fn in_clause_is_one_placeholder_per_candidate() {
        assert_eq!(in_clause(1), "lower(?1)");
        assert_eq!(in_clause(3), "lower(?1), lower(?2), lower(?3)");
    }

    #[test]
    fn lens_kinds_exclude_variables() {
        let sql = lens_kind_sql();
        assert!(sql.contains("'function'"));
        assert!(!sql.contains("'variable'"));
    }
}
