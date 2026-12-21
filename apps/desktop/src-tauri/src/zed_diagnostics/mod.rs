pub mod tauri_adapter;
pub mod types;

use std::collections::HashMap;

pub use tauri_adapter::DiagnosticStore;
pub use types::*;

/// Computes a summary of diagnostics grouped by file.
pub fn compute_summary_by_file(diagnostics: &[Diagnostic]) -> HashMap<String, DiagnosticSummary> {
    let mut summaries: HashMap<String, DiagnosticSummary> = HashMap::new();
    for d in diagnostics {
        let entry = summaries.entry(d.file_path.clone()).or_default();
        match d.severity {
            DiagnosticSeverity::Error => entry.error_count += 1,
            DiagnosticSeverity::Warning => entry.warning_count += 1,
            DiagnosticSeverity::Info => entry.info_count += 1,
            DiagnosticSeverity::Hint => entry.hint_count += 1,
        }
    }
    summaries
}

/// Filters diagnostics to only those at or above the given severity.
/// `Error` is the highest severity, `Hint` the lowest.
pub fn filter_by_min_severity(
    diagnostics: Vec<Diagnostic>,
    min_severity: DiagnosticSeverity,
) -> Vec<Diagnostic> {
    diagnostics
        .into_iter()
        .filter(|d| d.severity <= min_severity)
        .collect()
}

/// Counts diagnostics per severity for a list of diagnostics.
pub fn count_by_severity(diagnostics: &[Diagnostic]) -> DiagnosticSummary {
    DiagnosticSummary::compute(diagnostics)
}

/// Converts an LSP DiagnosticSeverity (i32) to our enum.
pub fn severity_from_lsp(value: i32) -> DiagnosticSeverity {
    match value {
        1 => DiagnosticSeverity::Error,
        2 => DiagnosticSeverity::Warning,
        3 => DiagnosticSeverity::Info,
        4 => DiagnosticSeverity::Hint,
        _ => DiagnosticSeverity::Hint,
    }
}
