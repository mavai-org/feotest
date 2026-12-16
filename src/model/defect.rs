//! Defects: the abort channel for a service invocation.

use std::fmt;

/// A defect: the service, or a judge, cannot be used as configured.
///
/// A service invocation returns it, as
/// [`InvokeError::Defect`](crate::model::InvokeError::Defect), when no call
/// could succeed (bad credentials, no such endpoint); a panic caught during
/// the call is one too. A defect aborts the run, subject to the configured
/// exception policy.
///
/// A failed delivery that a later call might not repeat (a 429, a 5xx, a
/// timeout) is **not** a defect: it is an
/// [`Undelivered`](crate::model::Undelivered), a counted failed sample. Nor
/// is a malformed-but-received response: it is returned as the raw output
/// and judged (and parsed) by a criterion, where a parse failure is a
/// counted contract failure rather than an abort.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Defect {
    message: String,
}

impl Defect {
    /// Creates a defect with a human-readable explanation.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// Why no response could be obtained.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Defect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for Defect {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carries_its_message() {
        let defect = Defect::new("connection refused");
        assert_eq!(defect.message(), "connection refused");
        assert_eq!(defect.to_string(), "connection refused");
    }
}
