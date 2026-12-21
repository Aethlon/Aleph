//! Search engines that do not spawn a subprocess.
//!
//! Two jobs:
//!
//!   * [`run_walk_search`] - the fallback when `rg` is not on `PATH`. Keeps the
//!     original hand-rolled walk, but through the same [`MatchEngine`] the
//!     replace path uses, so previews and replacements can never disagree, and
//!     with the same progress/cancel plumbing as the ripgrep engine.
//!   * [`run_selection_search`] — "search in selection". Matches against the
//!     buffer the client handed us, not the file on disk, so a selection inside
//!     a dirty buffer searches what the user is actually looking at.
//!
//! The walk still reads a whole file at a time. That is why it is the fallback
//! and not the default: on a large repo it is a memory spike and a wall-clock
//! stall, which is exactly what ripgrep's streaming searcher removes.

use std::path::{Path, PathBuf};

use super::cancel::SearchOperation;
use super::{
    MatchEngine, ResolvedSearch, RunReport, SearchEvent, SearchWarning, WsSearchHit,
    BINARY_SNIFF_BYTES, MAX_SEARCH_FILE_BYTES,
};
use crate::indexer::ws_files::{collect_candidate_files, to_rel_forward, MAX_WALK_FILES};

/// Callbacks shared by both engines.
pub struct WalkHooks<'a> {
    pub op: &'a SearchOperation,
    pub on_event: &'a mut dyn FnMut(SearchEvent),
}

/// Files between progress callbacks. A progress tick per file would mean
/// thousands of IPC messages on a big repo; per-256 keeps the counter visibly
/// moving without becoming the bottleneck.
const PROGRESS_EVERY: u64 = 256;

/// Ignore-aware walk search. `plan` must already be sandbox-resolved.
pub(super) fn run_walk_search(
    plan: &ResolvedSearch,
    engine: &MatchEngine,
    max_results: usize,
    hooks: &mut WalkHooks,
) -> RunReport {
    let started = std::time::Instant::now();
    let mut report = RunReport::default();
    let filter = match super::GlobFilter::build(&plan.include_globs, &plan.exclude_globs) {
        Ok(f) => f,
        Err(e) => {
            report.warnings.push(SearchWarning {
                kind: "error".to_string(),
                message: e,
                file: None,
            });
            report.elapsed_ms = 0;
            return report;
        }
    };

    // An explicit file list ("open editors") skips the walk entirely. Otherwise
    // descend from the scope's own directory, which for every scope but
    // `Directory` is the project root - the same tree ripgrep is handed.
    let files: Vec<PathBuf> = if plan.scope_is_file_list() {
        plan.search_paths.clone()
    } else {
        collect_candidate_files(plan.walk_root(), MAX_WALK_FILES)
    };

    let mut emitted = 0usize;
    let mut since_progress = 0u64;
    for path in files {
        if hooks.op.is_cancelled() {
            report.cancelled = true;
            break;
        }
        let rel = to_rel_forward(&plan.root, &path);
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !filter.accepts(&rel, file_name) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_SEARCH_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            report.warnings.push(SearchWarning {
                kind: "permission-denied".to_string(),
                message: "file could not be read".to_string(),
                file: Some(rel),
            });
            continue;
        };
        if bytes[..bytes.len().min(BINARY_SNIFF_BYTES)].contains(&0) {
            continue;
        }
        let content = String::from_utf8_lossy(&bytes);
        for (i, line) in content.lines().enumerate() {
            for (cs, ce) in engine.find_ranges(line) {
                (hooks.on_event)(SearchEvent::Hit(WsSearchHit {
                    file_path: rel.clone(),
                    line: i as u32 + 1,
                    column: cs as u32 + 1,
                    end_column: ce as u32 + 1,
                    line_text: line.to_string(),
                }));
                emitted += 1;
                report.matches += 1;
                if emitted >= max_results {
                    report.truncated = true;
                    break;
                }
            }
            if report.truncated {
                break;
            }
        }

        report.files_scanned += 1;
        since_progress += 1;
        if since_progress >= PROGRESS_EVERY {
            since_progress = 0;
            (hooks.on_event)(SearchEvent::File {
                matches: report.matches,
            });
        }
        if report.truncated {
            break;
        }
    }

    report.cancelled = hooks.op.is_cancelled();
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    report
}

/// "Search in selection": match the client-supplied buffer text, then offset
/// every line number by the selection's start so a hit points at the right
/// line in the real file (which is what `openHit` navigates to).
pub(super) fn run_selection_search(
    plan: &ResolvedSearch,
    engine: &MatchEngine,
    max_results: usize,
    hooks: &mut WalkHooks,
) -> RunReport {
    let started = std::time::Instant::now();
    let mut report = RunReport::default();
    let Some((file_path, start_line)) = plan.selection_parts() else {
        return report;
    };
    let line_offset = start_line.saturating_sub(1);

    // The client sends the buffer text when the buffer may hold unsaved edits.
    // When it does not, fall back to the on-disk lines in the range rather than
    // returning nothing - a stale-but-close answer beats no answer.
    let text = match plan.selection_text() {
        Some(t) => t,
        None => match plan.read_selection_range() {
            Ok(t) => t,
            Err(e) => {
                report.warnings.push(SearchWarning {
                    kind: "io".to_string(),
                    message: format!("could not read the selection: {}", e),
                    file: Some(file_path),
                });
                report.elapsed_ms = started.elapsed().as_millis() as u64;
                return report;
            }
        },
    };

    let mut emitted = 0usize;
    for (i, line) in text.lines().enumerate() {
        if hooks.op.is_cancelled() {
            report.cancelled = true;
            break;
        }
        for (cs, ce) in engine.find_ranges(line) {
            (hooks.on_event)(SearchEvent::Hit(WsSearchHit {
                file_path: file_path.clone(),
                line: line_offset + i as u32 + 1,
                column: cs as u32 + 1,
                end_column: ce as u32 + 1,
                line_text: line.to_string(),
            }));
            emitted += 1;
            report.matches += 1;
            if emitted >= max_results {
                report.truncated = true;
                break;
            }
        }
        if report.truncated {
            break;
        }
    }
    report.files_scanned = 1;
    (hooks.on_event)(SearchEvent::File {
        matches: report.matches,
    });
    report.cancelled = hooks.op.is_cancelled();
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    report
}

/// True when `p` is inside `root` — a cheap pre-filter before the expensive
/// component-wise check. Fails closed on anything that does not compare equal.
pub fn within_root(root: &Path, p: &Path) -> bool {
    p.starts_with(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws_search::WsSearchScope;

    fn resolved(root: &str, scope: WsSearchScope) -> ResolvedSearch {
        let mut search_paths = Vec::new();
        if let WsSearchScope::Selection { path, .. } = &scope {
            search_paths.push(PathBuf::from(root).join(path));
        }
        ResolvedSearch {
            root: PathBuf::from(root),
            query: "foo".to_string(),
            regex: false,
            case_sensitive: false,
            whole_word: false,
            include_globs: Vec::new(),
            exclude_globs: Vec::new(),
            max_results: 100,
            scope,
            search_paths,
        }
    }

    struct Collected {
        hits: Vec<WsSearchHit>,
        files: Vec<u64>,
        report: RunReport,
    }

    fn run(plan: &ResolvedSearch, engine: &MatchEngine) -> Collected {
        let mut c = Collected {
            hits: Vec::new(),
            files: Vec::new(),
            report: RunReport::default(),
        };
        let op = SearchOperation::new("t");
        op.begin();
        {
            let mut on_event = |ev: SearchEvent| match ev {
                SearchEvent::Hit(h) => c.hits.push(h),
                SearchEvent::File { matches } => c.files.push(matches),
            };
            let mut hooks = WalkHooks {
                op: &op,
                on_event: &mut on_event,
            };
            c.report = run_selection_search(plan, engine, plan.max_results, &mut hooks);
        }
        c
    }

    #[test]
    fn selection_hits_are_offset_by_the_selection_start_line() {
        let plan = resolved(
            "/proj",
            WsSearchScope::Selection {
                path: "src/a.ts".to_string(),
                start_line: 10,
                end_line: 12,
                text: Some("no match\nfoo here\nfoo again".to_string()),
            },
        );
        let engine = MatchEngine::new("foo", false, true, false).unwrap();
        let out = run(&plan, &engine);
        assert_eq!(out.hits.len(), 2);
        // First buffer line is absolute line 10; the match is on buffer line 2.
        assert_eq!(out.hits[0].line, 11);
        assert_eq!(out.hits[0].file_path, "src/a.ts");
        assert_eq!(out.hits[1].line, 12);
        assert_eq!(out.hits[0].column, 1);
        assert_eq!(out.hits[0].end_column, 4);
        assert_eq!(out.hits[0].line_text, "foo here");
        assert!(!out.report.truncated);
        assert_eq!(out.files, vec![2]);
    }

    #[test]
    fn selection_respects_the_result_cap() {
        let text = (0..50).map(|_| "foo").collect::<Vec<_>>().join("\n");
        let plan = resolved(
            "/proj",
            WsSearchScope::Selection {
                path: "a.ts".to_string(),
                start_line: 1,
                end_line: 50,
                text: Some(text),
            },
        );
        let engine = MatchEngine::new("foo", false, true, false).unwrap();
        let out = run(&plan, &engine);
        assert_eq!(out.hits.len(), 50);
        assert!(!out.report.truncated);

        let mut capped = plan;
        capped.max_results = 7;
        let out = run(&capped, &engine);
        assert_eq!(out.hits.len(), 7);
        assert!(
            out.report.truncated,
            "hitting the cap must be reported, not silent"
        );
    }

    #[test]
    fn selection_falls_back_to_disk_and_warns_when_unreadable() {
        // No client text and no file on disk: a warning, not a crash and not a
        // silent "no results".
        let plan = resolved(
            "/proj",
            WsSearchScope::Selection {
                path: "a.ts".to_string(),
                start_line: 1,
                end_line: 3,
                text: None,
            },
        );
        let engine = MatchEngine::new("foo", false, true, false).unwrap();
        let out = run(&plan, &engine);
        assert!(out.hits.is_empty());
        assert_eq!(out.report.warnings.len(), 1);
        assert_eq!(out.report.warnings[0].kind, "io");
    }

    #[test]
    fn selection_uses_unsaved_buffer_text_over_disk() {
        // The buffer says "foo", the file would say "bar". The buffer wins —
        // that is the whole point of sending text.
        let dir = std::env::temp_dir().join("haru-ws-search-selection-test");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("a.ts");
        std::fs::write(&file, "bar\nbar\n").unwrap();
        let mut plan = resolved(
            dir.to_string_lossy().as_ref(),
            WsSearchScope::Selection {
                path: "a.ts".to_string(),
                start_line: 1,
                end_line: 2,
                text: Some("bar\nfoo".to_string()),
            },
        );
        plan.search_paths = vec![file];
        let engine = MatchEngine::new("foo", false, true, false).unwrap();
        let out = run(&plan, &engine);
        assert_eq!(out.hits.len(), 1);
        assert_eq!(out.hits[0].line, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn within_root_is_conservative() {
        assert!(within_root(Path::new("/proj"), Path::new("/proj/src/a.ts")));
        assert!(!within_root(Path::new("/proj"), Path::new("/etc/passwd")));
        assert!(!within_root(
            Path::new("/proj"),
            Path::new("/projector/a.ts")
        ));
    }

    #[test]
    fn scope_file_list_flag() {
        let mut plan = resolved("/proj", WsSearchScope::Workspace);
        assert!(!plan.scope_is_file_list());
        plan.scope = WsSearchScope::Files {
            paths: vec!["src/a.ts".to_string()],
        };
        assert!(plan.scope_is_file_list());
    }
}
