//! The cost handle threaded through a service invocation.

use crate::controls::{TokenLedger, Usage};

/// A handle for reporting the tokens a single service invocation spent.
///
/// A `Cost` is threaded into a service call so the contract can report
/// each model call it made, with [`record`](Self::record). The execution
/// engine counts everything recorded here against the service's token
/// budget, and keeps the rows by caller and model for the run's records.
///
/// A language-model call states its model and its input and output tokens
/// apart, with [`Usage::of`]. A service that is not a language model, and
/// knows its cost only as one number, uses [`Usage::unsplit`].
///
/// ```
/// use feotest::controls::{Cost, Usage};
///
/// let mut cost = Cost::new("advice-agent");
/// cost.record(Usage::of("openai", "small-model", 150, 30));
/// cost.record(Usage::unsplit(20));
/// assert_eq!(cost.tokens_recorded(), 200);
/// assert_eq!(cost.ledger().rows().len(), 2);
/// ```
#[derive(Debug, Clone)]
// mavai-ref: JVI-W6A4WRA — do not remove (resolves in mavai-orchestrator)
pub struct Cost {
    #[cfg(feature = "decision-model")]
    pub(crate) capture_decision: bool,
    #[cfg(feature = "decision-model")]
    pub(crate) decision: Option<crate::judging::decision_capture::Exchange>,
    caller: String,
    ledger: TokenLedger,
}

impl Cost {
    /// Creates a cost handle that records against `caller`, the name of
    /// the service under test.
    ///
    /// # Panics
    ///
    /// Panics if `caller` is empty.
    #[must_use]
    pub fn new(caller: &str) -> Self {
        assert!(!caller.is_empty(), "a cost handle needs a caller name");
        Self {
            #[cfg(feature = "decision-model")]
            capture_decision: false,
            #[cfg(feature = "decision-model")]
            decision: None,
            caller: caller.to_owned(),
            ledger: TokenLedger::new(),
        }
    }

    /// Records the usage of one model call the invocation made.
    pub fn record(&mut self, usage: Usage) {
        self.ledger.record(&self.caller, usage);
    }

    /// The ledger behind this handle. A judge called from `invoke`, as when
    /// the judge is the service under test, records into it under its own
    /// name; its tokens count as the service's.
    pub const fn ledger(&mut self) -> &mut TokenLedger {
        &mut self.ledger
    }

    /// The total tokens recorded so far through this handle.
    #[must_use]
    pub fn tokens_recorded(&self) -> u64 {
        self.ledger.total()
    }

    /// The rows recorded, giving up the handle.
    #[must_use]
    pub fn into_ledger(self) -> TokenLedger {
        self.ledger
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_at_zero() {
        assert_eq!(Cost::new("service").tokens_recorded(), 0);
    }

    #[test]
    fn records_against_its_caller() {
        let mut cost = Cost::new("service");
        cost.record(Usage::of("openai", "small", 120, 30));
        cost.record(Usage::of("openai", "small", 10, 5));
        assert_eq!(cost.tokens_recorded(), 165);
        let rows = cost.into_ledger();
        assert_eq!(rows.rows().len(), 1);
        assert_eq!(rows.rows()[0].caller(), "service");
        assert_eq!(rows.rows()[0].input(), 130);
    }

    #[test]
    fn a_judge_called_from_invoke_records_under_its_own_name() {
        let mut cost = Cost::new("service");
        cost.ledger()
            .record("safe-advice", Usage::of("anthropic", "haiku", 40, 4));
        assert_eq!(cost.tokens_recorded(), 44);
        assert_eq!(cost.into_ledger().total_for("safe-advice"), 44);
    }

    #[test]
    #[should_panic(expected = "needs a caller name")]
    fn an_unnamed_caller_is_refused() {
        let _ = Cost::new("");
    }
}
