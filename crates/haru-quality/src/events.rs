//! Payloads for the `quality.*` event family.
//!
//! The names are registered by the host's event catalog; this module owns the
//! shape so the gate and any listener cannot disagree about a field. Events are
//! notifications, not the report: `quality.check.completed` carries counts, not
//! the full finding list (that is the command's return value).
//!
//! Every payload names the checkout it came from (`project_dir`) because the
//! bus is process-wide and several windows/projects may listen at once. That is
//! the field a listener filters on.
//!
//! Publishing is [`QualityEventSink`]: the crate formats payloads, the host
//! decides where they go (the desktop adapter forwards to `event_bus`).

use serde_json::{json, Value};

use super::{QualityFinding, QualityLevel, QualityReport, QualityScope};

/// `quality.check.started`: one run began.
pub const QUALITY_CHECK_STARTED: &str = "quality.check.started";
/// `quality.violation`: one actionable finding.
pub const QUALITY_VIOLATION: &str = "quality.violation";
/// `quality.check.completed`: the run's summary.
pub const QUALITY_CHECK_COMPLETED: &str = "quality.check.completed";

/// Host-side publisher for the `quality.*` family.
pub trait QualityEventSink: Send + Sync {
    /// Publish one event. Must not block on a slow client.
    fn publish(&self, name: &str, payload: Value);
}

/// A sink for callers that do not need events (CLI, tests, internal runs).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopEventSink;

impl QualityEventSink for NoopEventSink {
    fn publish(&self, _name: &str, _payload: Value) {}
}

/// `quality.check.started`: one run began, with what it resolved to.
pub fn check_started_payload(
    project_dir: &str,
    baseline_dir: &str,
    scope: &QualityScope,
    level: QualityLevel,
    depth: u8,
) -> Value {
    json!({
        "type": "quality_check_started",
        "project_dir": project_dir,
        "baseline_dir": baseline_dir,
        "scope": scope,
        "level": level.as_str(),
        "depth": depth,
    })
}

/// `quality.violation`: one actionable finding.
pub fn violation_payload(project_dir: &str, finding: &QualityFinding) -> Value {
    json!({
        "type": "quality_violation",
        "project_dir": project_dir,
        "rule": finding.rule.as_str(),
        "level": finding.level.as_str(),
        "file": finding.file.as_deref(),
        "line": finding.line,
        "message": finding.message.as_str(),
        "baseline": finding.baseline,
    })
}

/// `quality.check.completed`: the run's summary.
pub fn check_completed_payload(project_dir: &str, report: &QualityReport) -> Value {
    let strict = report
        .findings
        .iter()
        .filter(|f| f.level == QualityLevel::Strict)
        .count();
    let advisory = report
        .findings
        .iter()
        .filter(|f| f.level == QualityLevel::Advisory)
        .count();
    json!({
        "type": "quality_check_completed",
        "project_dir": project_dir,
        "level": report.level.as_str(),
        "passed": report.passed(),
        "findings": report.findings.len(),
        "new_findings": report.new_findings(),
        "baselined": report.baselined_findings(),
        "strict": strict,
        "advisory": advisory,
        "affected_tests": report.affected_tests.len(),
        "duration_ms": report.duration_ms,
        "truncated": report.truncated,
    })
}

/// Publish `quality.check.started`.
pub fn emit_started(
    sink: &dyn QualityEventSink,
    project_dir: &str,
    baseline_dir: &str,
    scope: &QualityScope,
    level: QualityLevel,
    depth: u8,
) {
    sink.publish(
        QUALITY_CHECK_STARTED,
        check_started_payload(project_dir, baseline_dir, scope, level, depth),
    );
}

/// Publish `quality.violation` for every non-baselined finding, capped so one
/// bad run cannot flood the bus.
pub fn emit_violations(
    sink: &dyn QualityEventSink,
    project_dir: &str,
    findings: &[QualityFinding],
    cap: usize,
) {
    for finding in findings.iter().filter(|f| !f.baseline).take(cap) {
        sink.publish(QUALITY_VIOLATION, violation_payload(project_dir, finding));
    }
}

/// Publish `quality.check.completed`.
pub fn emit_completed(sink: &dyn QualityEventSink, project_dir: &str, report: &QualityReport) {
    sink.publish(
        QUALITY_CHECK_COMPLETED,
        check_completed_payload(project_dir, report),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CheckStatus, QualityCheck};
    use std::sync::Mutex;

    fn finding(rule: &str, level: QualityLevel, baseline: bool) -> QualityFinding {
        QualityFinding {
            baseline,
            ..QualityFinding::new(
                rule,
                level,
                Some("src/a.rs".to_string()),
                Some(7),
                "example",
            )
        }
    }

    #[derive(Default)]
    struct RecordingSink {
        events: Mutex<Vec<(String, Value)>>,
    }

    impl QualityEventSink for RecordingSink {
        fn publish(&self, name: &str, payload: Value) {
            self.events
                .lock()
                .expect("sink")
                .push((name.to_string(), payload));
        }
    }

    #[test]
    fn started_payload_carries_the_typed_scope_and_both_roots() {
        let payload = check_started_payload(
            "C:/proj",
            "C:/proj",
            &QualityScope::Explicit {
                paths: vec!["src/a.rs".to_string()],
            },
            QualityLevel::Strict,
            3,
        );
        assert_eq!(payload["type"], "quality_check_started");
        assert_eq!(payload["project_dir"], "C:/proj");
        assert_eq!(payload["baseline_dir"], "C:/proj");
        assert_eq!(payload["scope"]["type"], "explicit");
        assert_eq!(payload["scope"]["paths"][0], "src/a.rs");
        assert_eq!(payload["level"], "strict");
        assert_eq!(payload["depth"], 3);

        let project = check_started_payload(
            "C:/wt",
            "C:/proj",
            &QualityScope::Project,
            QualityLevel::Advisory,
            1,
        );
        assert_eq!(project["scope"]["type"], "project");
        assert_eq!(project["project_dir"], "C:/wt");
        assert_eq!(project["baseline_dir"], "C:/proj");
    }

    #[test]
    fn violation_payload_is_flat_typed_and_project_scoped() {
        let payload = violation_payload(
            "C:/proj",
            &finding("raw_color", QualityLevel::Strict, false),
        );
        assert_eq!(payload["type"], "quality_violation");
        assert_eq!(payload["project_dir"], "C:/proj");
        assert_eq!(payload["rule"], "raw_color");
        assert_eq!(payload["file"], "src/a.rs");
        assert_eq!(payload["line"], 7);
        assert_eq!(payload["baseline"], false);
    }

    #[test]
    fn completed_payload_summarises_without_the_finding_list() {
        let report = QualityReport {
            level: QualityLevel::Strict,
            checks: vec![QualityCheck::new("size", CheckStatus::Ran, None)],
            findings: vec![
                finding("cycle:a|b", QualityLevel::Strict, false),
                finding("file_size", QualityLevel::Advisory, false),
                finding("raw_color", QualityLevel::Strict, true),
            ],
            affected_tests: vec!["src/a.test.ts".to_string()],
            duration_ms: 42,
            truncated: true,
        };
        let payload = check_completed_payload("C:/proj", &report);
        assert_eq!(payload["type"], "quality_check_completed");
        assert_eq!(payload["project_dir"], "C:/proj");
        assert_eq!(payload["passed"], false);
        assert_eq!(payload["findings"], 3);
        assert_eq!(payload["new_findings"], 2);
        assert_eq!(payload["baselined"], 1);
        assert_eq!(payload["strict"], 2);
        assert_eq!(payload["advisory"], 1);
        assert_eq!(payload["affected_tests"], 1);
        assert_eq!(payload["truncated"], true);
        assert!(payload.get("findings_list").is_none());
    }

    #[test]
    fn emit_helpers_publish_the_registered_names() {
        let sink = RecordingSink::default();
        emit_started(
            &sink,
            "C:/proj",
            "C:/proj",
            &QualityScope::Project,
            QualityLevel::Strict,
            2,
        );
        emit_violations(
            &sink,
            "C:/proj",
            &[
                finding("a", QualityLevel::Strict, false),
                finding("b", QualityLevel::Strict, true),
            ],
            50,
        );
        let report = QualityReport {
            level: QualityLevel::Strict,
            checks: Vec::new(),
            findings: vec![finding("a", QualityLevel::Strict, false)],
            affected_tests: Vec::new(),
            duration_ms: 1,
            truncated: false,
        };
        emit_completed(&sink, "C:/proj", &report);
        let events = sink.events.lock().expect("events");
        assert_eq!(
            events
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            vec![
                QUALITY_CHECK_STARTED,
                QUALITY_VIOLATION,
                QUALITY_CHECK_COMPLETED
            ]
        );
    }
}
