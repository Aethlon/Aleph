//! Desktop adapter for [`haru_quality`].
//!
//! The crate owns every check, the policy parser, the baseline, the report
//! types and the orchestration. This module supplies the four host
//! capabilities the crate deliberately does not implement, plus the two Tauri
//! commands:
//!
//! * working-tree status from `crate::git` ([`GitChangedFiles`]),
//! * reverse dependency reachability from the Vanta graph ([`VantaImpact`]),
//! * `quality.*` publishing on the app event bus ([`DesktopEventSink`]),
//! * already-cached LSP diagnostics ([`DesktopDiagnostics`]).
//!
//! Project/worktree path resolution stays here too: a command receives the
//! checkout as `project_dir` and the owning project as `baseline_dir`.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use tauri::Manager;

use haru_quality::affected::{ImpactProvider, ImpactReach};
use haru_quality::events::{QualityEventSink, QUALITY_CHECK_COMPLETED, QUALITY_CHECK_STARTED};
use haru_quality::lsp::{DiagnosticSeverity, DiagnosticsProvider, LspDiagnostic};
use haru_quality::scope::ChangedFilesProvider;
pub use haru_quality::{
    QualityCache, QualityOptions, QualityProviders, QualityReport, QualityScope,
};

pub use haru_quality::policy::{BoundaryRule, LoadedPolicy};
pub use haru_quality::{
    affected, baseline, boundaries, cache, check, events, lsp, policy, scope, size, tokens,
    validators, CheckStatus, QualityBaseline, QualityCheck, QualityFinding, QualityLevel,
    QualityMode, QualityPolicy,
};

/// Process-wide incremental cache shared by every quality run (commands, the
/// `quality.check` tool, worktrees). Bounded and invalidated by policy changes.
static QUALITY_CACHE: LazyLock<QualityCache> = LazyLock::new(QualityCache::default);

/// Tauri entry point: run the gate over `project_dir`.
///
/// Registered as `quality_check` in `lib.rs`. `baseline_dir` is optional and
/// defaults to `project_dir`: a thread passes its worktree as `project_dir`
/// and the owning project as `baseline_dir` so existing debt stays suppressed.
#[tauri::command]
pub async fn quality_check(
    app: tauri::AppHandle,
    project_dir: String,
    scope: QualityScope,
    baseline_dir: Option<String>,
) -> Result<QualityReport, String> {
    run_command(app, project_dir, scope, baseline_dir, false, "check").await
}

/// Tauri entry point: run the gate and record everything it observed as the
/// new baseline (the ratchet's `--update`). `baseline_dir` has the same meaning
/// as on [`quality_check`].
#[tauri::command]
pub async fn quality_baseline_update(
    app: tauri::AppHandle,
    project_dir: String,
    scope: QualityScope,
    baseline_dir: Option<String>,
) -> Result<QualityReport, String> {
    run_command(app, project_dir, scope, baseline_dir, true, "baseline").await
}

async fn run_command(
    app: tauri::AppHandle,
    project_dir: String,
    scope: QualityScope,
    baseline_dir: Option<String>,
    update_baseline: bool,
    label: &'static str,
) -> Result<QualityReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        run_desktop(
            &app,
            Path::new(&project_dir),
            &scope,
            QualityOptions {
                update_baseline,
                baseline_dir: baseline_dir.map(PathBuf::from),
            },
        )
    })
    .await
    .map_err(|e| format!("quality {label} join failed: {e}"))?
}

/// Run the gate with every desktop capability. Used by the commands.
pub fn run_desktop(
    app: &tauri::AppHandle,
    project_dir: &Path,
    scope: &QualityScope,
    options: QualityOptions,
) -> Result<QualityReport, String> {
    let changed = GitChangedFiles;
    let impact = VantaImpact;
    let events = DesktopEventSink;
    let diagnostics = DesktopDiagnostics { app: app.clone() };
    haru_quality::run_with_providers(
        project_dir,
        scope,
        options,
        QualityProviders {
            changed_files: Some(&changed),
            impact: Some(&impact),
            events: Some(&events),
            diagnostics: Some(&diagnostics),
            cache: Some(&QUALITY_CACHE),
        },
    )
}

/// Run the gate from code that has no `AppHandle` (the `quality.check` tool).
///
/// Same git/Vanta/event wiring as the commands and the same process-wide
/// cache; only the cached-LSP input is absent, because reading it needs the
/// app state.
pub fn run_with(
    project_dir: &Path,
    scope: &QualityScope,
    options: QualityOptions,
) -> Result<QualityReport, String> {
    let changed = GitChangedFiles;
    let impact = VantaImpact;
    let events = DesktopEventSink;
    haru_quality::run_with_providers(
        project_dir,
        scope,
        options,
        QualityProviders {
            changed_files: Some(&changed),
            impact: Some(&impact),
            events: Some(&events),
            diagnostics: None,
            cache: Some(&QUALITY_CACHE),
        },
    )
}

/// Run the gate with default options.
pub fn run(project_dir: &Path, scope: &QualityScope) -> Result<QualityReport, String> {
    run_with(project_dir, scope, QualityOptions::default())
}

struct GitChangedFiles;

impl ChangedFilesProvider for GitChangedFiles {
    fn changed_files(&self, project_dir: &Path) -> Vec<String> {
        let dir = project_dir.to_string_lossy().to_string();
        let statuses = crate::git::get_file_statuses(&dir)
            .into_iter()
            .map(|(path, state)| (path, state != crate::git::FileState::Clean));
        let repo_root = crate::git::repo_root(project_dir);
        haru_quality::scope::changed_paths_from_statuses(
            project_dir,
            statuses,
            repo_root.as_deref(),
        )
    }
}

struct VantaImpact;

impl ImpactProvider for VantaImpact {
    fn dependents(&self, project_dir: &Path, changed: &[String]) -> Option<ImpactReach> {
        let service = crate::vanta::service::global_registry().get(project_dir)?;
        let snapshot = {
            let guard = service.lock();
            crate::vanta::graph::snapshot_for(&guard).ok()?
        };
        let matrix = crate::vanta::graph::file_adjacency(&snapshot, Some(2_000)).ok()?;

        // Row is the importer, column the imported file; the crate's reverse
        // walk wants (importer, imported) edges.
        let mut edges = Vec::with_capacity(matrix.cells.len());
        for cell in &matrix.cells {
            let (Some(source), Some(target)) =
                (matrix.axis.get(cell.row), matrix.axis.get(cell.col))
            else {
                continue;
            };
            edges.push((source.clone(), target.clone()));
        }
        Some(haru_quality::affected::reverse_reach(
            changed,
            edges,
            haru_quality::affected::MAX_VANTA_FILES,
            haru_quality::affected::VANTA_MAX_DEPTH,
        ))
    }
}

struct DesktopEventSink;

impl QualityEventSink for DesktopEventSink {
    fn publish(&self, name: &str, payload: serde_json::Value) {
        // Map the crate's names onto the registered app constants instead of
        // trusting two string copies to stay equal.
        let registered = match name {
            QUALITY_CHECK_STARTED => crate::events::QUALITY_CHECK_STARTED,
            QUALITY_CHECK_COMPLETED => crate::events::QUALITY_CHECK_COMPLETED,
            haru_quality::events::QUALITY_VIOLATION => crate::events::QUALITY_VIOLATION,
            other => other,
        };
        crate::event_bus::publish(registered, payload);
    }
}

struct DesktopDiagnostics {
    app: tauri::AppHandle,
}

impl DiagnosticsProvider for DesktopDiagnostics {
    fn cached_diagnostics(&self, project_dir: &Path, file: &str) -> Option<Vec<LspDiagnostic>> {
        let store = self
            .app
            .try_state::<crate::zed_diagnostics::tauri_adapter::DiagnosticStore>()?;
        let expected = project_dir.join(file);
        let rows: Vec<LspDiagnostic> = store
            .get_all()
            .into_iter()
            .filter(|diagnostic| same_file(&diagnostic.file_path, &expected))
            .map(|diagnostic| LspDiagnostic {
                file: file.to_string(),
                line: u32::try_from(diagnostic.line).ok(),
                severity: match diagnostic.severity {
                    crate::zed_diagnostics::types::DiagnosticSeverity::Error => {
                        DiagnosticSeverity::Error
                    }
                    crate::zed_diagnostics::types::DiagnosticSeverity::Warning => {
                        DiagnosticSeverity::Warning
                    }
                    crate::zed_diagnostics::types::DiagnosticSeverity::Info => {
                        DiagnosticSeverity::Info
                    }
                    crate::zed_diagnostics::types::DiagnosticSeverity::Hint => {
                        DiagnosticSeverity::Hint
                    }
                },
                code: diagnostic.code,
                message: diagnostic.message,
            })
            .collect();
        // The store has no per-file "published at least once" marker; an empty
        // read must not be reported as a clean file. Only confirmed cached
        // diagnostics are an input.
        if rows.is_empty() {
            None
        } else {
            Some(rows)
        }
    }
}

fn same_file(cached: &str, expected: &Path) -> bool {
    let cached = Path::new(cached);
    match (
        std::fs::canonicalize(cached),
        std::fs::canonicalize(expected),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => normalise(cached) == normalise(expected),
    }
}

fn normalise(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempProject {
        root: PathBuf,
    }

    impl TempProject {
        fn new(tag: &str) -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let root = std::env::temp_dir().join(format!(
                "haru-quality-adapter-{tag}-{}-{unique}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("temp project");
            Self { root }
        }

        fn path(&self) -> &Path {
            &self.root
        }

        fn file(&self, relative: &str, content: &str) {
            let path = self.root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parent");
            }
            std::fs::write(path, content).expect("fixture");
        }
    }

    impl Drop for TempProject {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// The adapter must not change what the gate decides; the public parity
    /// check lives in `tests/quality_adapter.rs` so it runs without the app's
    /// test target. This module keeps the private adapter pieces.
    #[test]
    fn event_names_match_the_registered_app_events() {
        assert_eq!(
            haru_quality::events::QUALITY_CHECK_STARTED,
            crate::events::QUALITY_CHECK_STARTED
        );
        assert_eq!(
            haru_quality::events::QUALITY_CHECK_COMPLETED,
            crate::events::QUALITY_CHECK_COMPLETED
        );
        assert_eq!(
            haru_quality::events::QUALITY_VIOLATION,
            crate::events::QUALITY_VIOLATION
        );
    }

    #[test]
    fn same_file_accepts_both_spellings() {
        let project = TempProject::new("same-file");
        project.file("src/a.rs", "fn a() {}\n");
        let expected = project.path().join("src/a.rs");
        let absolute = expected.to_string_lossy().to_string();
        assert!(same_file(&absolute, &expected));
        assert!(same_file(&absolute.replace('\\', "/"), &expected));
        assert!(!same_file(
            &project.path().join("src/b.rs").to_string_lossy(),
            &expected
        ));
    }
}
