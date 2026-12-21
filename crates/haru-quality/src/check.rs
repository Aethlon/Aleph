//! The gate's orchestration: resolve scope, pick checks by impact, run them,
//! apply the baseline, bound the report.
//!
//! Every row in `checks` is a real decision: `ran` with what it looked at,
//! `skipped` with why, or the transport outcome (`timed_out`, `unavailable`,
//! `failed`). Findings only ever come from a check that executed.
//!
//! Host capabilities arrive as [`QualityProviders`]: changed files, the impact
//! graph, cached LSP diagnostics, the event sink and the incremental cache. The
//! default run has none of them and keeps the old fallback behaviour.

use std::path::{Path, PathBuf};
use std::time::Instant;

use super::affected::{self, ImpactProvider};
use super::baseline::QualityBaseline;
use super::boundaries;
use super::cache::{content_hash, CacheKind, QualityCache};
use super::events::{self, NoopEventSink, QualityEventSink};
use super::lsp::{self, DiagnosticsProvider};
use super::policy::{QualityMode, QualityPolicy};
use super::scope::{self, impact_depth, ChangedFilesProvider};
use super::size;
use super::tokens;
use super::validators;
use super::{CheckStatus, QualityCheck, QualityFinding, QualityLevel, QualityReport, QualityScope};

/// Knobs the internal API (and the baseline command) passes in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QualityOptions {
    /// Record every observed finding as the new baseline.
    pub update_baseline: bool,
    /// Where `.haru/quality-baseline.json` lives. `None` means `project_dir`.
    ///
    /// A thread's worktree is the checkout being scanned, but the debt record
    /// belongs to the project: a fresh worktree would otherwise treat every
    /// pre-existing violation as new. Policy still comes from `project_dir`.
    pub baseline_dir: Option<PathBuf>,
}

/// Host capabilities a run may use. All optional; `QualityProviders::default()`
/// is the crate-only run.
#[derive(Default)]
pub struct QualityProviders<'a> {
    /// Working-tree status for [`QualityScope::ChangedFiles`].
    pub changed_files: Option<&'a dyn ChangedFilesProvider>,
    /// Reverse dependency reachability for affected-test selection.
    pub impact: Option<&'a dyn ImpactProvider>,
    /// Publisher for the `quality.*` event family.
    pub events: Option<&'a dyn QualityEventSink>,
    /// Cached language-server diagnostics, read per file.
    pub diagnostics: Option<&'a dyn DiagnosticsProvider>,
    /// Incremental per-file cache, owned by the host and reused across runs.
    pub cache: Option<&'a QualityCache>,
}

/// Run the gate with default options.
pub fn run(project_dir: &Path, scope: &QualityScope) -> Result<QualityReport, String> {
    run_with(project_dir, scope, QualityOptions::default())
}

/// Run the gate with default providers. This is the internal API ARK calls;
/// the desktop adapter wraps it.
pub fn run_with(
    project_dir: &Path,
    scope: &QualityScope,
    options: QualityOptions,
) -> Result<QualityReport, String> {
    run_with_providers(project_dir, scope, options, QualityProviders::default())
}

/// Run the gate with host capabilities.
pub fn run_with_providers(
    project_dir: &Path,
    scope: &QualityScope,
    options: QualityOptions,
    providers: QualityProviders<'_>,
) -> Result<QualityReport, String> {
    let started = Instant::now();
    let project_dir = if project_dir.is_absolute() {
        project_dir.to_path_buf()
    } else {
        project_dir
            .canonicalize()
            .map_err(|e| format!("could not resolve {}: {e}", project_dir.display()))?
    };
    if !project_dir.is_dir() {
        return Err(format!("`{}` is not a directory", project_dir.display()));
    }
    let baseline_dir = match options.baseline_dir.as_deref() {
        Some(dir) => {
            let dir = if dir.is_absolute() {
                dir.to_path_buf()
            } else {
                project_dir.join(dir)
            };
            dir.canonicalize().map_err(|e| {
                format!(
                    "could not resolve baseline directory {}: {e}",
                    dir.display()
                )
            })?
        }
        None => project_dir.clone(),
    };

    let loaded = QualityPolicy::load(&project_dir);
    let policy = loaded.policy.clone();
    let revision = policy.revision();
    let noop = NoopEventSink;
    let sink: &dyn QualityEventSink = providers.events.unwrap_or(&noop);
    let cache_before = providers.cache.map(|cache| cache.stats());
    let mut checks: Vec<QualityCheck> = Vec::new();
    let mut findings: Vec<QualityFinding> = Vec::new();
    let mut truncated = false;

    checks.push(if loaded.warnings.is_empty() {
        QualityCheck::new(
            "policy",
            CheckStatus::Ran,
            Some(match &loaded.source {
                Some(path) => format!(
                    "{} (mode {}, incremental {})",
                    path.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.display().to_string()),
                    policy.mode.as_str(),
                    policy.incremental
                ),
                None => format!(
                    "defaults (mode {}, incremental {})",
                    policy.mode.as_str(),
                    policy.incremental
                ),
            }),
        )
    } else {
        QualityCheck::new(
            "policy",
            CheckStatus::Ran,
            Some(format!("defaults kept for: {}", loaded.warnings.join("; "))),
        )
    });

    let resolved = scope::resolve_with(&project_dir, scope, &policy, providers.changed_files);
    let depth = impact_depth(&resolved.files);
    let report_level = policy.report_level(depth);
    events::emit_started(
        sink,
        &project_dir.to_string_lossy(),
        &baseline_dir.to_string_lossy(),
        scope,
        report_level,
        depth,
    );
    if resolved.truncated {
        truncated = true;
    }
    checks.push(QualityCheck::new(
        "scope",
        if resolved.files.is_empty() {
            CheckStatus::Skipped
        } else {
            CheckStatus::Ran
        },
        Some(format!(
            "{} file(s) from {} (impact depth {depth}){}",
            resolved.files.len(),
            resolved.source,
            if resolved.truncated {
                " [truncated]"
            } else {
                ""
            }
        )),
    ));
    for warning in &resolved.warnings {
        checks.push(QualityCheck::new(
            "scope",
            CheckStatus::Skipped,
            Some(warning.clone()),
        ));
    }

    if !resolved.files.is_empty() {
        run_size(
            &project_dir,
            &resolved.files,
            &policy,
            revision,
            providers.cache,
            &mut checks,
            &mut findings,
        );
        run_tokens(
            &project_dir,
            &resolved.files,
            &policy,
            revision,
            providers.cache,
            &mut checks,
            &mut findings,
        );
        run_boundaries(
            &project_dir,
            &resolved.files,
            depth,
            &policy,
            &mut checks,
            &mut findings,
            &mut truncated,
        );
        run_validators(
            &project_dir,
            &resolved.files,
            depth,
            &policy,
            &mut checks,
            &mut findings,
        );
        run_lsp_diagnostics(
            &project_dir,
            &resolved.files,
            &policy,
            providers.diagnostics,
            &mut checks,
            &mut findings,
        );
    } else {
        for name in [
            "size",
            "design_tokens",
            "boundaries",
            "validators",
            "lsp_diagnostics",
        ] {
            checks.push(QualityCheck::new(
                name,
                CheckStatus::Skipped,
                Some("nothing in scope".to_string()),
            ));
        }
    }

    if let (Some(cache), Some(before)) = (providers.cache, cache_before) {
        let after = cache.stats();
        checks.push(QualityCheck::new(
            "cache",
            CheckStatus::Ran,
            Some(format!(
                "{} hit(s), {} miss(es), {} eviction(s); {}/{} entries at revision {revision:016x}",
                after.hits.saturating_sub(before.hits),
                after.misses.saturating_sub(before.misses),
                after.evictions.saturating_sub(before.evictions),
                after.entries,
                after.capacity,
            )),
        ));
    }

    let selection = affected::select_with(
        &project_dir,
        &resolved.files,
        depth,
        &policy,
        providers.impact,
    );
    if selection.truncated {
        truncated = true;
    }
    checks.push(QualityCheck::new(
        "affected_tests",
        match selection.source {
            affected::AffectedSource::None => CheckStatus::Skipped,
            _ => CheckStatus::Ran,
        },
        Some(format!(
            "{} ({}){}",
            selection.detail,
            selection.source.label(),
            if selection.truncated {
                " [truncated]"
            } else {
                ""
            }
        )),
    ));

    let baseline = if policy.baseline_existing_debt {
        QualityBaseline::load(&baseline_dir)
    } else {
        QualityBaseline::default()
    };
    let suppressed = baseline.apply(&mut findings);

    if options.update_baseline {
        if !policy.baseline_existing_debt {
            checks.push(QualityCheck::new(
                "baseline",
                CheckStatus::Skipped,
                Some("baseline_existing_debt = false".to_string()),
            ));
        } else {
            let next = QualityBaseline::from_findings(&findings);
            next.save(&baseline_dir)?;
            checks.push(QualityCheck::new(
                "baseline",
                CheckStatus::Ran,
                Some(format!(
                    "recorded {} fingerprint(s){}",
                    next.entries.len(),
                    if truncated {
                        " from a truncated report"
                    } else {
                        ""
                    }
                )),
            ));
        }
    } else if suppressed > 0 {
        checks.push(QualityCheck::new(
            "baseline",
            CheckStatus::Ran,
            Some(format!("suppressed {suppressed} existing finding(s)")),
        ));
    }

    findings.sort_by(|a, b| {
        b.level
            .cmp(&a.level)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.rule.cmp(&b.rule))
            .then_with(|| a.message.cmp(&b.message))
    });
    if findings.len() > policy.max_findings {
        findings.truncate(policy.max_findings);
        truncated = true;
    }

    let report = QualityReport {
        level: report_level,
        checks,
        findings,
        affected_tests: selection.tests,
        duration_ms: started.elapsed().as_millis() as u64,
        truncated,
    };
    // One event per actionable finding, then the summary. The full report is
    // the command's return value; the bus only carries what a listener needs to
    // react.
    events::emit_violations(sink, &project_dir.to_string_lossy(), &report.findings, 50);
    events::emit_completed(sink, &project_dir.to_string_lossy(), &report);
    Ok(report)
}

#[derive(Clone, Copy)]
enum Kind {
    Token,
    Boundary,
    Validator,
}

fn severity(policy: &QualityPolicy, _kind: Kind) -> QualityLevel {
    if policy.mode == QualityMode::Advisory {
        QualityLevel::Advisory
    } else {
        QualityLevel::Strict
    }
}

fn run_size(
    project_dir: &Path,
    files: &[String],
    policy: &QualityPolicy,
    revision: u64,
    cache: Option<&QualityCache>,
    checks: &mut Vec<QualityCheck>,
    findings: &mut Vec<QualityFinding>,
) {
    let started = Instant::now();
    let mut found = 0;
    for file in files {
        let Some(content) = size::read_text(&project_dir.join(file)) else {
            continue;
        };
        let rows = cached(cache, CacheKind::Size, file, &content, revision, || {
            size::check_text(file, &content, policy)
        });
        found += rows.len();
        findings.extend(rows);
    }
    checks.push(
        QualityCheck::new(
            "size",
            CheckStatus::Ran,
            Some(format!(
                "{} file(s) checked; {found} advisory finding(s)",
                files.len()
            )),
        )
        .with_duration(started.elapsed().as_millis() as u64),
    );
}

fn run_tokens(
    project_dir: &Path,
    files: &[String],
    policy: &QualityPolicy,
    revision: u64,
    cache: Option<&QualityCache>,
    checks: &mut Vec<QualityCheck>,
    findings: &mut Vec<QualityFinding>,
) {
    let started = Instant::now();
    let component_files: Vec<&String> = files
        .iter()
        .filter(|file| tokens::is_component_file(file))
        .collect();
    if component_files.is_empty() {
        checks.push(QualityCheck::new(
            "design_tokens",
            CheckStatus::Skipped,
            Some("no component style files in scope".to_string()),
        ));
        return;
    }
    let level = severity(policy, Kind::Token);
    let mut found = 0;
    for file in &component_files {
        let path = project_dir.join(file);
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let rows = cached(
            cache,
            CacheKind::DesignTokens,
            file,
            &content,
            revision,
            || {
                let raw = tokens::scan_text(file, &content);
                tokens::findings(file, &raw, level)
            },
        );
        found += rows.len();
        findings.extend(rows);
    }
    checks.push(
        QualityCheck::new(
            "design_tokens",
            CheckStatus::Ran,
            Some(format!(
                "{} component file(s); {found} raw literal(s)",
                component_files.len()
            )),
        )
        .with_duration(started.elapsed().as_millis() as u64),
    );
}

/// Read through the optional cache. `compute` only runs on a miss.
fn cached(
    cache: Option<&QualityCache>,
    kind: CacheKind,
    file: &str,
    content: &str,
    revision: u64,
    compute: impl FnOnce() -> Vec<QualityFinding>,
) -> Vec<QualityFinding> {
    match cache {
        Some(cache) => {
            let hash = content_hash(content.as_bytes());
            cache.get_or_compute(kind, file, hash, revision, compute).0
        }
        None => compute(),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_boundaries(
    project_dir: &Path,
    files: &[String],
    depth: u8,
    policy: &QualityPolicy,
    checks: &mut Vec<QualityCheck>,
    findings: &mut Vec<QualityFinding>,
    truncated: &mut bool,
) {
    let started = Instant::now();
    if depth < 2 {
        checks.push(QualityCheck::new(
            "boundaries",
            CheckStatus::Skipped,
            Some(format!("impact depth {depth} < 2")),
        ));
        return;
    }
    if !policy.prevent_new_cycles && !policy.enforce_module_boundaries {
        checks.push(QualityCheck::new(
            "boundaries",
            CheckStatus::Skipped,
            Some("both cycle and boundary checks are disabled".to_string()),
        ));
        return;
    }
    let scan = boundaries::scan(project_dir, files, policy);
    if scan.truncated {
        *truncated = true;
    }
    let level = severity(policy, Kind::Boundary);
    let cycles = scan
        .findings
        .iter()
        .filter(|f| f.rule.starts_with("cycle:"))
        .count();
    let boundary = scan.findings.len() - cycles;
    findings.extend(scan.findings.into_iter().map(|mut finding| {
        finding.level = level;
        finding
    }));
    checks.push(
        QualityCheck::new(
            "boundaries",
            CheckStatus::Ran,
            Some(format!(
                "{} file(s), {} edge(s); {cycles} cycle(s), {boundary} boundary violation(s){}",
                scan.files_scanned,
                scan.edges,
                if scan.truncated { " [truncated]" } else { "" }
            )),
        )
        .with_duration(started.elapsed().as_millis() as u64),
    );
}

fn run_validators(
    project_dir: &Path,
    files: &[String],
    depth: u8,
    policy: &QualityPolicy,
    checks: &mut Vec<QualityCheck>,
    findings: &mut Vec<QualityFinding>,
) {
    if depth < 2 {
        checks.push(QualityCheck::new(
            "validators",
            CheckStatus::Skipped,
            Some(format!("impact depth {depth} < 2")),
        ));
        return;
    }
    let commands = validators::discover(project_dir, files);
    if commands.is_empty() {
        checks.push(QualityCheck::new(
            "validators",
            CheckStatus::Skipped,
            Some("no project-discovered validator for this scope".to_string()),
        ));
        return;
    }
    let timeout = policy.validator_timeout();
    let level = severity(policy, Kind::Validator);
    for command in commands {
        let output = validators::run_bounded(&command, project_dir, timeout);
        let status = match &output.status {
            validators::BoundedStatus::Exited(Some(0)) => CheckStatus::Ran,
            validators::BoundedStatus::Exited(_) => CheckStatus::Failed,
            validators::BoundedStatus::TimedOut => CheckStatus::TimedOut,
            validators::BoundedStatus::Unavailable => CheckStatus::Unavailable,
            validators::BoundedStatus::Failed(_) => CheckStatus::Failed,
        };
        let parsed = validators::findings_from(&command.name, project_dir, &output, level, 100);
        let detail = if output.status.success() {
            "ok".to_string()
        } else {
            format!("{}; {} finding(s)", output.status.label(), parsed.len())
        };
        findings.extend(parsed);
        checks.push(
            QualityCheck::new(format!("validator:{}", command.name), status, Some(detail))
                .with_duration(output.duration_ms),
        );
    }
}

/// Cached LSP diagnostics are an optional input: the crate only maps what the
/// host already has, and a file without a confirmed cached result is counted
/// as `unavailable`, never as clean.
fn run_lsp_diagnostics(
    project_dir: &Path,
    files: &[String],
    policy: &QualityPolicy,
    diagnostics: Option<&dyn DiagnosticsProvider>,
    checks: &mut Vec<QualityCheck>,
    findings: &mut Vec<QualityFinding>,
) {
    let Some(provider) = diagnostics else {
        checks.push(QualityCheck::new(
            "lsp_diagnostics",
            CheckStatus::Skipped,
            Some("no diagnostics provider".to_string()),
        ));
        return;
    };
    let started = Instant::now();
    let level = severity(policy, Kind::Validator);
    let mut with_cache = 0usize;
    let mut without_cache = 0usize;
    let mut found = 0usize;
    for file in files {
        match provider.cached_diagnostics(project_dir, file) {
            Some(rows) => {
                with_cache += 1;
                let mapped = lsp::findings(level, &rows);
                found += mapped.len();
                findings.extend(mapped);
            }
            None => without_cache += 1,
        }
    }
    checks.push(
        QualityCheck::new(
            "lsp_diagnostics",
            if with_cache == 0 {
                CheckStatus::Unavailable
            } else {
                CheckStatus::Ran
            },
            Some(format!(
                "{with_cache} file(s) with cached diagnostics, {without_cache} without; {found} finding(s)"
            )),
        )
        .with_duration(started.elapsed().as_millis() as u64),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::QualityEventSink;
    use crate::lsp::{DiagnosticSeverity, LspDiagnostic};
    use crate::tests_support::TempProject;
    use serde_json::Value;
    use std::sync::Mutex;

    fn explicit(paths: &[&str]) -> QualityScope {
        QualityScope::Explicit {
            paths: paths.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn cycle_project(tag: &str) -> TempProject {
        let project = TempProject::new(tag);
        project.file("src/lib.rs", "pub mod a;\npub mod b;\n");
        project.file("src/a.rs", "use crate::b::b;\npub fn a() { b(); }\n");
        project.file("src/b.rs", "use crate::a::a;\npub fn b() { a(); }\n");
        project
    }

    fn cycle_findings(report: &QualityReport) -> Vec<&QualityFinding> {
        report
            .findings
            .iter()
            .filter(|f| f.rule.starts_with("cycle:"))
            .collect()
    }

    #[test]
    fn a_new_cycle_fails_strict_and_the_baseline_suppresses_it() {
        let project = cycle_project("check-baseline");
        let scope = explicit(&["src/a.rs"]);

        let first = run(project.path(), &scope).expect("first run");
        assert_eq!(first.level, QualityLevel::Strict);
        assert!(!first.passed(), "{first:#?}");
        assert_eq!(cycle_findings(&first).len(), 1);
        assert!(!cycle_findings(&first)[0].baseline);

        let recorded = run_with(
            project.path(),
            &scope,
            QualityOptions {
                update_baseline: true,
                ..Default::default()
            },
        )
        .expect("baseline run");
        assert!(project.path().join(".haru/quality-baseline.json").exists());
        assert!(recorded
            .checks
            .iter()
            .any(|c| c.name == "baseline" && c.status == CheckStatus::Ran));

        let second = run(project.path(), &scope).expect("second run");
        assert!(second.passed(), "{second:#?}");
        assert_eq!(cycle_findings(&second).len(), 1);
        assert!(cycle_findings(&second)[0].baseline);
    }

    #[test]
    fn a_worktree_inherits_the_project_baseline_when_asked() {
        let project = cycle_project("check-baseline-project");
        let scope = explicit(&["src/a.rs"]);
        run_with(
            project.path(),
            &scope,
            QualityOptions {
                update_baseline: true,
                ..Default::default()
            },
        )
        .expect("record the project baseline");

        // Same relative paths and content: a fresh worktree with no .haru of
        // its own would otherwise call every existing violation new.
        let worktree = cycle_project("check-baseline-worktree");
        let without = run(worktree.path(), &scope).expect("worktree run");
        assert!(!without.passed(), "{without:#?}");

        let with = run_with(
            worktree.path(),
            &scope,
            QualityOptions {
                baseline_dir: Some(project.path().to_path_buf()),
                ..Default::default()
            },
        )
        .expect("worktree run with project baseline");
        assert!(with.passed(), "{with:#?}");
        assert!(cycle_findings(&with)[0].baseline);
        // The read path did not create a baseline in the worktree.
        assert!(!worktree.path().join(".haru/quality-baseline.json").exists());
    }

    #[test]
    fn changed_scope_limits_what_the_checks_see() {
        let project = cycle_project("check-scope");
        project.file("src/other.rs", "pub fn other() {}\n");

        let limited = run(project.path(), &explicit(&["src/other.rs"])).expect("explicit run");
        assert!(cycle_findings(&limited).is_empty(), "{limited:#?}");

        let whole = run(project.path(), &QualityScope::Project).expect("project run");
        assert_eq!(cycle_findings(&whole).len(), 1, "{whole:#?}");
        assert!(!whole.passed());
    }

    #[test]
    fn size_is_advisory_and_never_fails() {
        let project = TempProject::new("check-size");
        let body = "let x = 1;\n".repeat(450);
        project.file("src/big.rs", &format!("fn big() {{\n{body}}}\n"));
        let report = run(project.path(), &explicit(&["src/big.rs"])).expect("run");
        let size: Vec<_> = report
            .findings
            .iter()
            .filter(|f| f.rule == "file_size")
            .collect();
        assert_eq!(size.len(), 1, "{report:#?}");
        assert_eq!(size[0].level, QualityLevel::Advisory);
        assert!(report.passed(), "advisory findings must not fail a task");
    }

    #[test]
    fn adaptive_level_rises_with_impact() {
        let project = TempProject::new("check-adaptive");
        project.file(".haru/quality.toml", "[quality]\nmode = \"adaptive\"\n");
        project.file("docs/readme.md", "# docs\n");
        project.file("backend/src/db/schema.rs", "pub fn schema() {}\n");

        let docs = run(project.path(), &explicit(&["docs/readme.md"])).expect("docs run");
        assert_eq!(docs.level, QualityLevel::Advisory);

        let schema =
            run(project.path(), &explicit(&["backend/src/db/schema.rs"])).expect("schema run");
        assert_eq!(schema.level, QualityLevel::Strict);
    }

    #[test]
    fn advisory_mode_turns_strict_checks_into_warnings() {
        let project = cycle_project("check-advisory");
        project.file(".haru/quality.toml", "[quality]\nmode = \"advisory\"\n");
        let report = run(project.path(), &explicit(&["src/a.rs"])).expect("run");
        assert_eq!(report.level, QualityLevel::Advisory);
        assert!(report.passed(), "{report:#?}");
        let cycles = cycle_findings(&report);
        assert_eq!(cycles.len(), 1);
        assert_eq!(cycles[0].level, QualityLevel::Advisory);
    }

    #[test]
    fn a_large_finding_set_is_truncated() {
        let project = TempProject::new("check-truncated");
        project.file(".haru/quality.toml", "[quality]\nmax_findings = 2\n");
        let mut source = String::new();
        for i in 0..5 {
            source.push_str(&format!(
                "export const c{i} = () => <div style={{{{ color: '#ff000{i}' }}}} />;\n"
            ));
        }
        project.file("src/components/Many.tsx", &source);
        let report = run(project.path(), &explicit(&["src/components/Many.tsx"])).expect("run");
        assert!(report.truncated);
        assert_eq!(report.findings.len(), 2);
    }

    #[test]
    fn affected_tests_fall_back_when_vanta_is_unavailable() {
        let project = TempProject::new("check-affected");
        project.file("src/math.ts", "export const add = (a: number) => a + 1;\n");
        project.file("src/math.test.ts", "test('add', () => {});\n");
        let report = run(project.path(), &explicit(&["src/math.ts"])).expect("run");
        assert_eq!(report.affected_tests, vec!["src/math.test.ts".to_string()]);
        let row = report
            .checks
            .iter()
            .find(|c| c.name == "affected_tests")
            .expect("affected row");
        assert!(row.detail.as_deref().unwrap_or("").contains("fallback"));
    }

    #[test]
    fn a_missing_project_is_an_error_not_an_empty_pass() {
        let error = run(
            Path::new("C:/definitely/not/a/haru/project"),
            &QualityScope::Project,
        )
        .expect_err("must fail");
        assert!(error.contains("not a directory") || error.contains("could not resolve"));
    }

    // -- providers ---------------------------------------------------------

    struct MockDiagnostics {
        diagnostics: Option<Vec<LspDiagnostic>>,
    }

    impl DiagnosticsProvider for MockDiagnostics {
        fn cached_diagnostics(
            &self,
            _project_dir: &Path,
            _file: &str,
        ) -> Option<Vec<LspDiagnostic>> {
            self.diagnostics.clone()
        }
    }

    #[test]
    fn cached_lsp_diagnostics_become_findings_through_the_trait() {
        let project = TempProject::new("check-lsp");
        project.file("src/a.rs", "fn a() {}\n");
        let provider = MockDiagnostics {
            diagnostics: Some(vec![LspDiagnostic {
                file: "src/a.rs".to_string(),
                line: Some(2),
                severity: DiagnosticSeverity::Error,
                code: Some("E0308".to_string()),
                message: "mismatched types".to_string(),
            }]),
        };
        let report = run_with_providers(
            project.path(),
            &explicit(&["src/a.rs"]),
            QualityOptions::default(),
            QualityProviders {
                diagnostics: Some(&provider),
                ..Default::default()
            },
        )
        .expect("run");
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.rule == "validator:lsp:E0308"),
            "{report:#?}"
        );
        let row = report
            .checks
            .iter()
            .find(|c| c.name == "lsp_diagnostics")
            .expect("row");
        assert_eq!(row.status, CheckStatus::Ran);

        let empty = MockDiagnostics { diagnostics: None };
        let report = run_with_providers(
            project.path(),
            &explicit(&["src/a.rs"]),
            QualityOptions::default(),
            QualityProviders {
                diagnostics: Some(&empty),
                ..Default::default()
            },
        )
        .expect("run");
        let row = report
            .checks
            .iter()
            .find(|c| c.name == "lsp_diagnostics")
            .expect("row");
        assert_eq!(row.status, CheckStatus::Unavailable);
    }

    #[test]
    fn the_incremental_cache_hits_on_the_second_run() {
        let project = TempProject::new("check-cache");
        let body = "let x = 1;\n".repeat(450);
        project.file("src/big.rs", &format!("fn big() {{\n{body}}}\n"));
        let cache = QualityCache::new(16);
        let first = run_with_providers(
            project.path(),
            &explicit(&["src/big.rs"]),
            QualityOptions::default(),
            QualityProviders {
                cache: Some(&cache),
                ..Default::default()
            },
        )
        .expect("first");
        let second = run_with_providers(
            project.path(),
            &explicit(&["src/big.rs"]),
            QualityOptions::default(),
            QualityProviders {
                cache: Some(&cache),
                ..Default::default()
            },
        )
        .expect("second");
        assert_eq!(first.findings, second.findings);
        let row = second
            .checks
            .iter()
            .find(|c| c.name == "cache")
            .expect("cache row");
        assert!(
            row.detail.as_deref().unwrap_or("").contains("1 hit"),
            "{row:?}"
        );
    }

    #[test]
    fn a_policy_change_invalidates_the_cache() {
        let project = TempProject::new("check-cache-policy");
        let body = "let x = 1;\n".repeat(450);
        project.file("src/big.rs", &format!("fn big() {{\n{body}}}\n"));
        let cache = QualityCache::new(16);
        let providers = || QualityProviders {
            cache: Some(&cache),
            ..Default::default()
        };
        run_with_providers(
            project.path(),
            &explicit(&["src/big.rs"]),
            QualityOptions::default(),
            providers(),
        )
        .expect("first");
        project.file(
            ".haru/quality.toml",
            "[quality]\nfile_lines_warning = 100\n",
        );
        let second = run_with_providers(
            project.path(),
            &explicit(&["src/big.rs"]),
            QualityOptions::default(),
            providers(),
        )
        .expect("second");
        let row = second
            .checks
            .iter()
            .find(|c| c.name == "cache")
            .expect("cache row");
        let detail = row.detail.as_deref().unwrap_or("");
        assert!(detail.contains("0 hit"), "{detail}");
        assert!(detail.contains("1 miss"), "{detail}");
    }

    #[derive(Default)]
    struct RecordingSink {
        names: Mutex<Vec<String>>,
    }

    impl QualityEventSink for RecordingSink {
        fn publish(&self, name: &str, _payload: Value) {
            self.names.lock().expect("sink").push(name.to_string());
        }
    }

    #[test]
    fn the_event_sink_receives_started_and_completed() {
        let project = TempProject::new("check-events");
        project.file("src/a.rs", "fn a() {}\n");
        let sink = RecordingSink::default();
        run_with_providers(
            project.path(),
            &explicit(&["src/a.rs"]),
            QualityOptions::default(),
            QualityProviders {
                events: Some(&sink),
                ..Default::default()
            },
        )
        .expect("run");
        let names = sink.names.lock().expect("names");
        assert_eq!(
            names.as_slice(),
            &[
                events::QUALITY_CHECK_STARTED.to_string(),
                events::QUALITY_CHECK_COMPLETED.to_string()
            ]
        );
    }
}
