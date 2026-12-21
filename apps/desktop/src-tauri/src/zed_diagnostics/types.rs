use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnostic {
    pub file_path: String,
    pub line: usize,
    pub character: usize,
    pub end_line: usize,
    pub end_character: usize,
    pub severity: DiagnosticSeverity,
    pub message: String,
    pub source: String,
    pub code: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiagnosticSummary {
    pub error_count: usize,
    pub warning_count: usize,
    pub info_count: usize,
    pub hint_count: usize,
}

impl DiagnosticSummary {
    pub fn compute(diagnostics: &[Diagnostic]) -> Self {
        let mut summary = DiagnosticSummary::default();
        for d in diagnostics {
            match d.severity {
                DiagnosticSeverity::Error => summary.error_count += 1,
                DiagnosticSeverity::Warning => summary.warning_count += 1,
                DiagnosticSeverity::Info => summary.info_count += 1,
                DiagnosticSeverity::Hint => summary.hint_count += 1,
            }
        }
        summary
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticGroup {
    pub file_path: String,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn group_by_file(diagnostics: &[Diagnostic]) -> Vec<DiagnosticGroup> {
    let mut groups: std::collections::HashMap<String, Vec<Diagnostic>> =
        std::collections::HashMap::new();
    for d in diagnostics {
        groups
            .entry(d.file_path.clone())
            .or_default()
            .push(d.clone());
    }
    groups
        .into_iter()
        .map(|(file_path, diagnostics)| DiagnosticGroup {
            file_path,
            diagnostics,
        })
        .collect()
}

pub fn filter_by_severity(
    diagnostics: &[Diagnostic],
    min_severity: DiagnosticSeverity,
) -> Vec<Diagnostic> {
    diagnostics
        .iter()
        .filter(|d| d.severity <= min_severity)
        .cloned()
        .collect()
}
