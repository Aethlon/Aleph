//! Cached LSP diagnostics as an optional check input.
//!
//! The crate never talks to a language server: starting one, syncing documents
//! and waiting for a publish is host work. [`DiagnosticsProvider`] lets a host
//! hand over the diagnostics it has *already cached* for a file, and the gate
//! turns them into findings under the same baseline and level rules as every
//! other check.
//!
//! A provider returns `None` when it has no cached result for the file. That is
//! deliberately different from `Some(vec![])`: an empty vector claims the file
//! was checked and is clean, and an unconfirmed empty cache must never be read
//! as clean (see `lsp::agent_diagnostics_blocking` in the desktop).

use std::path::Path;

use super::{QualityFinding, QualityLevel};

/// How many findings one file may contribute.
pub const MAX_LSP_FINDINGS_PER_FILE: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
    Hint,
}

impl DiagnosticSeverity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Hint => "hint",
        }
    }
}

/// One cached diagnostic, in project-relative terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspDiagnostic {
    /// Project-relative `/` path.
    pub file: String,
    pub line: Option<u32>,
    pub severity: DiagnosticSeverity,
    /// Server code (`E0308`, `TS2322`, `reportMissingImports`, ...).
    pub code: Option<String>,
    pub message: String,
}

/// Host cache of language-server diagnostics.
pub trait DiagnosticsProvider: Send + Sync {
    /// Cached diagnostics for `file` (project-relative). `None` means the host
    /// has no confirmed cached result and the check must not claim the file is
    /// clean.
    fn cached_diagnostics(&self, project_dir: &Path, file: &str) -> Option<Vec<LspDiagnostic>>;
}

/// Turn cached diagnostics into findings.
///
/// Errors are findings; warnings are findings at advisory level even in a
/// strict run (a language server warning is not a new strict violation); info
/// and hints are dropped. `level` is the run's resolved level and can only
/// lower an error to advisory in advisory mode.
pub fn findings(level: QualityLevel, diagnostics: &[LspDiagnostic]) -> Vec<QualityFinding> {
    let mut out = Vec::new();
    for diagnostic in diagnostics {
        let finding_level = match diagnostic.severity {
            DiagnosticSeverity::Error => level,
            DiagnosticSeverity::Warning => QualityLevel::Advisory,
            DiagnosticSeverity::Info | DiagnosticSeverity::Hint => continue,
        };
        let code = diagnostic.code.as_deref().unwrap_or("diagnostic");
        out.push(QualityFinding::new(
            format!("validator:lsp:{code}"),
            finding_level,
            Some(diagnostic.file.clone()),
            diagnostic.line,
            format!(
                "{}: {}",
                diagnostic.severity.label(),
                diagnostic.message.trim()
            ),
        ));
        if out.len() >= MAX_LSP_FINDINGS_PER_FILE {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostic(severity: DiagnosticSeverity, code: Option<&str>) -> LspDiagnostic {
        LspDiagnostic {
            file: "src/a.rs".to_string(),
            line: Some(3),
            severity,
            code: code.map(str::to_string),
            message: "mismatched types".to_string(),
        }
    }

    #[test]
    fn errors_keep_the_run_level_and_warnings_are_advisory() {
        let rows = findings(
            QualityLevel::Strict,
            &[
                diagnostic(DiagnosticSeverity::Error, Some("E0308")),
                diagnostic(DiagnosticSeverity::Warning, Some("unused")),
                diagnostic(DiagnosticSeverity::Info, None),
                diagnostic(DiagnosticSeverity::Hint, None),
            ],
        );
        assert_eq!(rows.len(), 2, "{rows:#?}");
        assert_eq!(rows[0].rule, "validator:lsp:E0308");
        assert_eq!(rows[0].level, QualityLevel::Strict);
        assert_eq!(rows[1].level, QualityLevel::Advisory);
        assert_eq!(rows[1].rule, "validator:lsp:unused");
    }

    #[test]
    fn advisory_mode_downgrades_errors_too() {
        let rows = findings(
            QualityLevel::Advisory,
            &[diagnostic(DiagnosticSeverity::Error, Some("E0308"))],
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].level, QualityLevel::Advisory);
    }

    #[test]
    fn the_cap_is_per_file() {
        let many: Vec<LspDiagnostic> = (0..MAX_LSP_FINDINGS_PER_FILE + 10)
            .map(|i| {
                let mut d = diagnostic(DiagnosticSeverity::Error, Some("E0308"));
                d.line = Some(i as u32);
                d
            })
            .collect();
        assert_eq!(
            findings(QualityLevel::Strict, &many).len(),
            MAX_LSP_FINDINGS_PER_FILE
        );
    }
}
