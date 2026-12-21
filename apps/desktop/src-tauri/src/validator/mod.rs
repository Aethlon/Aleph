pub mod cargo;
pub mod cargo_test;
pub mod eslint;
pub mod js;
pub mod process;
pub mod pytest;
pub mod python;
pub mod tsc;
pub mod verify;
pub mod vitest;

pub use verify::{verify_changes, Verification};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ValidationProfile {
    None,
    Syntax,
    Build,
    Test,
    Full,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DiagnosticKind {
    Syntax,
    TypeError,
    ImportError,
    MissingSymbol,
    BuildFailure,
    TestFailure,
    RuntimeFailure,
    Lint,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticError {
    pub kind: DiagnosticKind,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub col: Option<u32>,
    pub code: Option<String>,
    pub message: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationResult {
    pub success: bool,
    pub errors: Vec<DiagnosticError>,
    pub warnings: Vec<DiagnosticError>,
    pub raw_output: String,
}

impl ValidationResult {
    pub fn ok() -> Self {
        ValidationResult {
            success: true,
            errors: Vec::new(),
            warnings: Vec::new(),
            raw_output: String::new(),
        }
    }

    pub fn from_error(message: &str, source: &str) -> Self {
        ValidationResult {
            success: false,
            errors: vec![DiagnosticError {
                kind: DiagnosticKind::BuildFailure,
                file: None,
                line: None,
                col: None,
                code: None,
                message: message.to_string(),
                source: source.to_string(),
            }],
            warnings: Vec::new(),
            raw_output: message.to_string(),
        }
    }

    pub fn merge(&mut self, other: ValidationResult) {
        if !other.success {
            self.success = false;
        }
        self.errors.extend(other.errors);
        self.warnings.extend(other.warnings);
        if !other.raw_output.is_empty() {
            if !self.raw_output.is_empty() {
                self.raw_output.push('\n');
            }
            self.raw_output.push_str(&other.raw_output);
        }
    }
}

/// Runs full closed-loop verification across syntax, typechecks, lints, and test suites.
pub fn run_full_verification(dir: &str, profile: ValidationProfile) -> ValidationResult {
    if profile == ValidationProfile::None {
        return ValidationResult::ok();
    }

    let mut summary = ValidationResult::ok();

    // Syntax & Build checks
    summary.merge(cargo::run_cargo_check(dir));
    summary.merge(tsc::run_tsc(dir));

    if profile == ValidationProfile::Full || profile == ValidationProfile::Test {
        summary.merge(eslint::run_eslint(dir));
        summary.merge(cargo_test::run_cargo_test(dir));
        summary.merge(vitest::run_vitest(dir));
        summary.merge(pytest::run_pytest(dir));
    }

    summary
}

/// Executes auto-healing snapshot verification: creates workspace snapshot, runs verification,
/// and if critical failure occurs, automatically rolls back workspace using snapshot manager.
pub fn verify_or_rollback(
    dir: &str,
    profile: ValidationProfile,
) -> Result<ValidationResult, String> {
    let mgr = crate::snapshot::SnapshotManager::new(dir);
    let snapshot_handle = mgr.save("auto_verification_pre_flight")?;

    let result = run_full_verification(dir, profile);

    if !result.success {
        // Attempt auto-rollback on failing verification
        let _ = mgr.restore(&snapshot_handle);
    }

    Ok(result)
}
