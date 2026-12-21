//! The status model every managed resolve reports into.
//!
//! Zed's `BinaryStatus` has five states HARU needs and the phase names are
//! chosen to match the frontend's `LspBinaryStatus` vocabulary
//! (`apps/desktop/src/lib/lsp/statusModel.ts`) while keeping the case the event
//! contract specifies: `CheckingForUpdate | Downloading | Installing | Ready |
//! Failed`.
//!
//! The rule that carries the weight: **`Failed` is only reported when there is
//! no fallback.** An upgrade that fails while a working version is installed is
//! reported as `Ready` with the version that is actually in use, because from
//! the user's point of view nothing is wrong — the editor is working. Reporting
//! `Failed` there would put an error badge on a perfectly healthy language
//! server every time the network hiccups.

use serde::Serialize;

/// The lifecycle phase of one managed binary. Serialised exactly as the
/// `lsp-dl-status` event specifies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Phase {
    CheckingForUpdate,
    Downloading,
    Installing,
    Ready,
    Failed,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::CheckingForUpdate => "CheckingForUpdate",
            Phase::Downloading => "Downloading",
            Phase::Installing => "Installing",
            Phase::Ready => "Ready",
            Phase::Failed => "Failed",
        }
    }

    /// True while work is still in flight. `lsp_resolve_binary`'s `downloading`
    /// field is this, so the frontend can show a spinner without parsing the
    /// phase name.
    pub fn in_progress(self) -> bool {
        matches!(
            self,
            Phase::CheckingForUpdate | Phase::Downloading | Phase::Installing
        )
    }

    /// The camelCase spelling `LspBinaryStatus` uses, for callers that map
    /// straight into the frontend store.
    pub fn as_camel_case(self) -> &'static str {
        match self {
            Phase::CheckingForUpdate => "checkingForUpdate",
            Phase::Downloading => "downloading",
            Phase::Installing => "starting",
            Phase::Ready => "none",
            Phase::Failed => "failed",
        }
    }
}

/// What a resolve found. `status` is the phase *right now*, `version` is what is
/// in use (which on a fallback is the older version, not the one that failed),
/// and `error` is populated only when there is genuinely nothing usable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveReport {
    pub phase: Phase,
    pub version: Option<String>,
    pub error: Option<String>,
}

impl ResolveReport {
    pub fn ready(version: impl Into<String>) -> Self {
        Self {
            phase: Phase::Ready,
            version: Some(version.into()),
            error: None,
        }
    }

    pub fn in_progress(phase: Phase) -> Self {
        Self {
            phase,
            version: None,
            error: None,
        }
    }

    /// A failure with a fallback is not a failure. This is the constructor that
    /// encodes it, so a call site cannot get it wrong.
    pub fn failed_with_fallback(version: impl Into<String>) -> Self {
        Self {
            phase: Phase::Ready,
            version: Some(version.into()),
            error: None,
        }
    }

    pub fn failed(error: impl Into<String>) -> Self {
        Self {
            phase: Phase::Failed,
            version: None,
            error: Some(error.into()),
        }
    }

    pub fn downloading(&self) -> bool {
        self.phase.in_progress()
    }
}

/// The `lsp-dl-status` payload.
#[derive(Debug, Clone, Serialize)]
pub struct DownloadStatusEvent<'a> {
    pub id: &'a str,
    pub phase: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<&'a str>,
}

impl<'a> DownloadStatusEvent<'a> {
    pub fn new(id: &'a str, report: &'a ResolveReport) -> Self {
        Self {
            id,
            phase: report.phase.as_str(),
            version: report.version.as_deref(),
            error: report.error.as_deref(),
        }
    }
}

/// Decide what a resolve reports, given what was already on disk and what the
/// background install did.
///
/// This is the whole of task 3's decision logic as one pure function, so the
/// fallback behaviour — the part that is genuinely hard to eyeball in production
/// code — is testable.
///
/// * `before` is what the resolve returned immediately (the two-phase half).
///   `Some` means the caller already has a usable binary.
/// * `outcome` is what the detached install produced, if it has finished.
pub fn report(before: Option<&str>, outcome: Option<Result<&str, &str>>) -> ResolveReport {
    match outcome {
        // The install succeeded: the new version is now in use.
        Some(Ok(version)) => ResolveReport::ready(version),
        // The install failed but something was already running. The user is not
        // blocked, so this is `Ready`, not `Failed`.
        Some(Err(_)) => match before {
            Some(version) => ResolveReport::failed_with_fallback(version),
            // Nothing was cached, so this is a real failure — and the reason is
            // the caller's error, verbatim. Substituting a generic sentence here
            // would be the exact "failure without a reason" this module exists to
            // prevent.
            None => match outcome {
                Some(Err(error)) => ResolveReport::failed(error),
                _ => ResolveReport::failed("the managed install failed"),
            },
        },
        // Still running.
        None => match before {
            Some(version) => ResolveReport {
                phase: Phase::Downloading,
                version: Some(version.to_string()),
                error: None,
            },
            None => ResolveReport::in_progress(Phase::Downloading),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_names_match_the_event_contract_exactly() {
        // The frontend parses these strings; a rename here is a breaking change.
        assert_eq!(Phase::CheckingForUpdate.as_str(), "CheckingForUpdate");
        assert_eq!(Phase::Downloading.as_str(), "Downloading");
        assert_eq!(Phase::Installing.as_str(), "Installing");
        assert_eq!(Phase::Ready.as_str(), "Ready");
        assert_eq!(Phase::Failed.as_str(), "Failed");
        assert_eq!(
            [
                Phase::CheckingForUpdate,
                Phase::Downloading,
                Phase::Installing,
                Phase::Ready,
                Phase::Failed
            ]
            .iter()
            .map(|p| p.as_str())
            .collect::<Vec<_>>(),
            [
                "CheckingForUpdate",
                "Downloading",
                "Installing",
                "Ready",
                "Failed"
            ]
        );
    }

    #[test]
    fn in_progress_covers_exactly_the_three_working_phases() {
        assert!(Phase::CheckingForUpdate.in_progress());
        assert!(Phase::Downloading.in_progress());
        assert!(Phase::Installing.in_progress());
        assert!(!Phase::Ready.in_progress());
        assert!(!Phase::Failed.in_progress());
        // And the camelCase mapping lands on `LspBinaryStatus` members.
        assert_eq!(
            Phase::CheckingForUpdate.as_camel_case(),
            "checkingForUpdate"
        );
        assert_eq!(Phase::Downloading.as_camel_case(), "downloading");
        assert_eq!(Phase::Installing.as_camel_case(), "starting");
        assert_eq!(Phase::Ready.as_camel_case(), "none");
        assert_eq!(Phase::Failed.as_camel_case(), "failed");
    }

    /// The rule: `Failed` only when nothing is usable.
    #[test]
    fn a_failed_upgrade_with_a_working_binary_is_reported_as_ready() {
        let report = report(Some("1.1.413"), Some(Err("HTTP 503")));
        assert_eq!(
            report.phase,
            Phase::Ready,
            "a working server is not a failure"
        );
        assert_eq!(
            report.version.as_deref(),
            Some("1.1.413"),
            "the version in use is the old one"
        );
        assert_eq!(report.error, None, "and there is nothing to show the user");
        assert!(!report.downloading());
    }

    #[test]
    fn a_failed_upgrade_with_nothing_cached_is_a_failure_with_a_reason() {
        let report = report(None, Some(Err("GET ... returned HTTP 503")));
        assert_eq!(report.phase, Phase::Failed);
        assert_eq!(report.version, None);
        assert_eq!(report.error.as_deref(), Some("GET ... returned HTTP 503"));
    }

    #[test]
    fn a_successful_upgrade_reports_the_new_version() {
        let report = report(Some("1.1.413"), Some(Ok("1.1.414")));
        assert_eq!(report.phase, Phase::Ready);
        assert_eq!(report.version.as_deref(), Some("1.1.414"));
        assert_eq!(report.error, None);
    }

    /// Two-phase resolve: a usable binary comes back *now*, and the upgrade runs
    /// behind it. The caller is never blocked, and `downloading` is what tells
    /// the UI a spinner belongs on the row.
    #[test]
    fn a_cached_binary_is_returned_immediately_while_the_upgrade_runs() {
        let report = report(Some("1.1.413"), None);
        assert_eq!(report.phase, Phase::Downloading);
        assert_eq!(report.version.as_deref(), Some("1.1.413"));
        assert_eq!(report.error, None);
        assert!(report.downloading());
    }

    #[test]
    fn nothing_cached_and_nothing_finished_is_still_working_not_failed() {
        let report = report(None, None);
        assert_eq!(report.phase, Phase::Downloading);
        assert_eq!(report.version, None);
        assert_eq!(report.error, None);
        assert!(report.downloading());
    }

    #[test]
    fn the_event_payload_omits_absent_fields() {
        let ready = ResolveReport::ready("1.1.414");
        let event = DownloadStatusEvent::new("python", &ready);
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["id"], "python");
        assert_eq!(value["phase"], "Ready");
        assert_eq!(value["version"], "1.1.414");
        assert!(
            value.get("error").is_none(),
            "no error key when there is no error"
        );

        let failed = ResolveReport::failed("HTTP 503");
        let value = serde_json::to_value(DownloadStatusEvent::new("python", &failed)).unwrap();
        assert_eq!(value["phase"], "Failed");
        assert_eq!(value["error"], "HTTP 503");
        assert!(
            value.get("version").is_none(),
            "no version key when nothing is in use"
        );
    }

    /// The `failed_with_fallback` constructor is the only way a caller can build
    /// that state, so the rule is enforced by construction rather than by
    /// discipline at each call site.
    #[test]
    fn the_fallback_constructor_never_produces_a_failed_phase() {
        let report = ResolveReport::failed_with_fallback("1.1.400");
        assert_eq!(report.phase, Phase::Ready);
        assert!(report.error.is_none());
    }
}
