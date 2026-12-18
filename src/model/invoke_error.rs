//! Why a service invocation returned no response.

use std::fmt;

use crate::model::{Defect, Undelivered};

/// Why a service invocation returned no response.
///
/// A failed delivery, such as a 429, a 5xx or a timeout, is a failed sample
/// counted with its delivery cause, and the run goes on. A defect means the
/// service cannot be used as configured, and it stops the run.
///
/// `?` on a [`Defect`] or an [`Undelivered`] converts to the matching
/// variant:
///
/// ```
/// use feotest::model::{Defect, DeliveryCause, InvokeError, Undelivered};
///
/// fn call(status: u16) -> Result<String, InvokeError> {
///     match status {
///         200 => Ok("ok".to_owned()),
///         429 => Err(Undelivered::delivery(DeliveryCause::RateLimited, "slow down")
///             .with_status(429)
///             .into()),
///         _ => Err(Defect::new(format!("status {status}")).into()),
///     }
/// }
///
/// assert!(matches!(call(429), Err(InvokeError::Undelivered(_))));
/// assert!(matches!(call(401), Err(InvokeError::Defect(_))));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvokeError {
    /// The service cannot be used as configured: the run stops.
    Defect(Defect),
    /// Nothing usable arrived: the sample fails with its delivery cause,
    /// and the run goes on.
    Undelivered(Undelivered),
}

impl From<Defect> for InvokeError {
    fn from(defect: Defect) -> Self {
        Self::Defect(defect)
    }
}

impl From<Undelivered> for InvokeError {
    fn from(undelivered: Undelivered) -> Self {
        Self::Undelivered(undelivered)
    }
}

impl fmt::Display for InvokeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Defect(defect) => write!(f, "{defect}"),
            Self::Undelivered(undelivered) => write!(f, "{undelivered}"),
        }
    }
}

impl std::error::Error for InvokeError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DeliveryCause;

    #[test]
    fn each_error_converts_to_its_variant() {
        let defect: InvokeError = Defect::new("bad key").into();
        assert_eq!(defect, InvokeError::Defect(Defect::new("bad key")));
        let undelivered: InvokeError =
            Undelivered::delivery(DeliveryCause::ServerError, "busy").into();
        assert!(matches!(undelivered, InvokeError::Undelivered(_)));
        assert_eq!(undelivered.to_string(), "busy");
    }
}
