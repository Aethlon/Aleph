//! Completion evidence is derived from validators, never the model's prose.
use super::{transcript_draft, truncate_chars, Verification, VerificationVerdict};

pub(super) struct Check {
    pub verdict: VerificationVerdict,
    pub passed: Option<bool>,
    pub detail: Option<String>,
    pub errors: String,
    pub notice: Option<&'static str>,
    pub status: &'static str,
}

impl Check {
    pub fn from_result(result: &Verification, required: bool) -> Self {
        let mut check = Self {
            verdict: VerificationVerdict::Skipped,
            passed: None,
            detail: None,
            errors: String::new(),
            notice: None,
            status: "not_required",
        };
        match result {
            Verification::Passed => {
                check.verdict = VerificationVerdict::Passed;
                check.passed = Some(true);
                check.status = "passed";
            }
            Verification::Failed(errors) => {
                check.verdict = VerificationVerdict::Failed;
                check.errors = transcript_draft::dedup_verification_errors(errors);
                check.detail = Some(truncate_chars(&check.errors, 240));
                check.passed = Some(false);
                check.status = "failed";
            }
            Verification::Unavailable(message) => {
                check.verdict = VerificationVerdict::Unavailable;
                check.detail = Some(format!("unavailable: {}", truncate_chars(message, 200)));
                check.notice =
                    Some("Automatic verification was incomplete: a validator was unavailable.");
                check.status = "unavailable";
            }
            Verification::Skipped if required => {
                check.notice =
                    Some("Automatic verification skipped: no applicable validator was found.");
                check.status = "skipped";
            }
            Verification::Skipped => {}
        }
        check
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_checks_never_count_as_passed_or_failed() {
        for result in [
            Verification::Skipped,
            Verification::Unavailable("missing".into()),
        ] {
            let check = Check::from_result(&result, true);
            assert_eq!(check.passed, None);
            assert!(check.notice.is_some());
        }
        assert!(Check::from_result(&Verification::Skipped, false)
            .notice
            .is_none());
        assert_eq!(
            Check::from_result(&Verification::Passed, true).passed,
            Some(true)
        );
        assert_eq!(
            Check::from_result(&Verification::Failed("error".into()), true).passed,
            Some(false)
        );
    }
}
