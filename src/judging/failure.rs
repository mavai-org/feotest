//! What happens when no judgement arrives.

use std::fmt;

use crate::model::Defect;

/// Why a request delivered nothing usable: the family's delivery causes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeliveryCause {
    /// No connection could be made, or it broke before an answer arrived.
    Unreachable,
    /// This framework's own deadline elapsed before an answer arrived.
    ClientDeadline,
    /// The peer stated that it timed out (an HTTP 504).
    PeerTimeout,
    /// The peer answered that it is failing (an HTTP 5xx other than 504).
    ServerError,
    /// An answer arrived that cannot be used.
    UnusableResponse,
    /// The peer refused the request for arriving too soon (an HTTP 429).
    RateLimited,
}

impl DeliveryCause {
    /// The cause as run records spell it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unreachable => "unreachable",
            Self::ClientDeadline => "client-deadline",
            Self::PeerTimeout => "peer-timeout",
            Self::ServerError => "server-error",
            Self::UnusableResponse => "unusable-response",
            Self::RateLimited => "rate-limited",
        }
    }
}

impl fmt::Display for DeliveryCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A request that delivered nothing usable.
///
/// Either a failed delivery, with its [`DeliveryCause`], or a request the
/// provider rejected, which has an HTTP status and no delivery cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undelivered {
    cause: Option<DeliveryCause>,
    status: Option<u16>,
    message: String,
    attempts: u32,
}

impl Undelivered {
    /// A failed delivery, after one attempt.
    #[must_use]
    pub fn delivery(cause: DeliveryCause, message: impl Into<String>) -> Self {
        Self {
            cause: Some(cause),
            status: None,
            message: message.into(),
            attempts: 1,
        }
    }

    /// A request the provider rejected with an HTTP status, after one
    /// attempt.
    #[must_use]
    pub fn rejected(status: u16, message: impl Into<String>) -> Self {
        Self {
            cause: None,
            status: Some(status),
            message: message.into(),
            attempts: 1,
        }
    }

    /// The same failure, with the HTTP status the provider answered.
    #[must_use]
    pub const fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    /// The same failure, after the given number of attempts.
    ///
    /// # Panics
    ///
    /// Panics if `attempts` is zero.
    #[must_use]
    pub fn after_attempts(mut self, attempts: u32) -> Self {
        assert!(attempts > 0, "a request takes at least one attempt");
        self.attempts = attempts;
        self
    }

    /// The delivery cause; `None` for a rejected request.
    #[must_use]
    pub const fn cause(&self) -> Option<DeliveryCause> {
        self.cause
    }

    /// The HTTP status of the last failed attempt, where there was one.
    #[must_use]
    pub const fn status(&self) -> Option<u16> {
        self.status
    }

    /// What went wrong, for a reader.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The attempts made.
    #[must_use]
    pub const fn attempts(&self) -> u32 {
        self.attempts
    }
}

impl fmt::Display for Undelivered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Undelivered {}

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
    fn each_failure_converts_to_its_kind() {
        let undelivered: JudgeFailure = Undelivered::rejected(400, "x").into();
        assert!(matches!(undelivered, JudgeFailure::Undelivered(_)));
        let defect: JudgeFailure = Defect::new("bad key").into();
        assert_eq!(defect.to_string(), "bad key");
    }
}
