//! A failed delivery: a request, to a service or to a judge, that brought
//! back nothing usable.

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

    /// Whether `label` is the recorded spelling of a delivery cause.
    pub(crate) fn names(label: &str) -> bool {
        [
            Self::Unreachable,
            Self::ClientDeadline,
            Self::PeerTimeout,
            Self::ServerError,
            Self::UnusableResponse,
            Self::RateLimited,
        ]
        .iter()
        .any(|cause| cause.as_str() == label)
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

    /// The request that met a defect, after one attempt: no delivery cause,
    /// and an HTTP status only where the provider answered one.
    pub(crate) fn defective(defect: &Defect) -> Self {
        Self {
            cause: None,
            status: defect.status(),
            message: defect.to_string(),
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

    /// The cause as run records count it: the delivery cause, or
    /// `status <n>` for a rejected request.
    #[must_use]
    pub fn cause_label(&self) -> String {
        match (self.cause, self.status) {
            (Some(cause), _) => cause.as_str().to_owned(),
            (None, Some(status)) => format!("status {status}"),
            (None, None) => "defect".to_owned(),
        }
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
