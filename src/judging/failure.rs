//! What happens when no judgement arrives.

use std::fmt;

use crate::judging::Judge;
use crate::model::{Defect, InvokeError};
pub use crate::model::{DeliveryCause, Undelivered};

/// Why a judge gave no judgement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JudgeFailure {
    /// Nothing usable arrived: the trial is undecided, and the run goes on.
    Undelivered(Undelivered),
    /// The judge cannot be used as configured: the run stops, with no
    /// verdict.
    Defect(Defect),
}

impl From<Undelivered> for JudgeFailure {
    fn from(undelivered: Undelivered) -> Self {
        Self::Undelivered(undelivered)
    }
}

impl From<Defect> for JudgeFailure {
    fn from(defect: Defect) -> Self {
        Self::Defect(defect)
    }
}

impl fmt::Display for JudgeFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undelivered(undelivered) => write!(f, "{undelivered}"),
            Self::Defect(defect) => write!(f, "{defect}"),
        }
    }
}

impl std::error::Error for JudgeFailure {}

/// A judge that cannot be used as configured, named: what stops a run
/// whose criteria name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JudgeDefect {
    criterion: String,
    judge: String,
    fingerprint: String,
    defect: Defect,
}

impl JudgeDefect {
    /// The defect `judge` reported when asked for `criterion`.
    #[must_use]
    pub fn new(criterion: impl Into<String>, judge: &dyn Judge, defect: Defect) -> Self {
        Self {
            criterion: criterion.into(),
            judge: judge.name().to_owned(),
            fingerprint: judge.fingerprint().to_owned(),
            defect,
        }
    }

    /// The criterion the judge was asked for.
    #[must_use]
    pub fn criterion(&self) -> &str {
        &self.criterion
    }

    /// The judge's name.
    #[must_use]
    pub fn judge(&self) -> &str {
        &self.judge
    }

    /// The judge's fingerprint.
    #[must_use]
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// What the judge reported.
    #[must_use]
    pub const fn defect(&self) -> &Defect {
        &self.defect
    }
}

impl fmt::Display for JudgeDefect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "judge '{}' cannot be used as configured: {}",
            self.judge, self.defect
        )
    }
}

impl std::error::Error for JudgeDefect {}

/// A judge called from a service's `invoke`, as when the judge is the
/// service under test: no judgement is a failed sample, and a judge that
/// cannot be used stops the run.
impl From<JudgeFailure> for InvokeError {
    fn from(failure: JudgeFailure) -> Self {
        match failure {
            JudgeFailure::Undelivered(undelivered) => Self::Undelivered(undelivered),
            JudgeFailure::Defect(defect) => Self::Defect(defect),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_cause_has_its_recorded_spelling() {
        let spelled: Vec<_> = [
            DeliveryCause::Unreachable,
            DeliveryCause::ClientDeadline,
            DeliveryCause::PeerTimeout,
            DeliveryCause::ServerError,
            DeliveryCause::UnusableResponse,
            DeliveryCause::RateLimited,
        ]
        .iter()
        .map(|cause| cause.as_str())
        .collect();
        assert_eq!(
            spelled,
            [
                "unreachable",
                "client-deadline",
                "peer-timeout",
                "server-error",
                "unusable-response",
                "rate-limited"
            ]
        );
    }

    #[test]
    fn a_failed_delivery_carries_its_cause_status_and_attempts() {
        let undelivered = Undelivered::delivery(DeliveryCause::RateLimited, "slow down")
            .with_status(429)
            .after_attempts(3);
        assert_eq!(undelivered.cause(), Some(DeliveryCause::RateLimited));
        assert_eq!(undelivered.status(), Some(429));
        assert_eq!(undelivered.attempts(), 3);
        assert_eq!(undelivered.to_string(), "slow down");
    }

    #[test]
    fn a_rejection_has_a_status_and_no_cause() {
        let undelivered = Undelivered::rejected(400, "too long");
        assert_eq!(undelivered.cause(), None);
        assert_eq!(undelivered.status(), Some(400));
        assert_eq!(undelivered.attempts(), 1);
    }

    #[test]
    #[should_panic(expected = "at least one attempt")]
    fn zero_attempts_are_refused() {
        let _ = Undelivered::rejected(400, "x").after_attempts(0);
    }

    #[test]
    fn a_judge_failure_converts_to_the_invoke_error_of_its_kind() {
        let undelivered: InvokeError =
            JudgeFailure::from(Undelivered::delivery(DeliveryCause::RateLimited, "x")).into();
        assert!(matches!(undelivered, InvokeError::Undelivered(_)));
        let defect: InvokeError = JudgeFailure::from(Defect::new("bad key")).into();
        assert!(matches!(defect, InvokeError::Defect(_)));
    }

    #[test]
    fn each_failure_converts_to_its_kind() {
        let undelivered: JudgeFailure = Undelivered::rejected(400, "x").into();
        assert!(matches!(undelivered, JudgeFailure::Undelivered(_)));
        let defect: JudgeFailure = Defect::new("bad key").into();
        assert_eq!(defect.to_string(), "bad key");
    }
}
