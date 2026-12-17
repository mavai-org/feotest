//! The token ledger: every model call recorded once, by caller and by model.

use crate::model::{TokenCallerKind, TokenRow};

/// The tokens one model call consumed, and the model that consumed them.
///
/// A language-model call states its model and its input and output counts
/// apart, with [`Usage::of`]. A service that is not a language model, and
/// knows its cost only as one number, states it with [`Usage::unsplit`]; it
/// is counted under no model.
///
/// ```
/// use feotest::controls::Usage;
///
/// let usage = Usage::of("anthropic", "claude-haiku-4-5", 1_200, 80);
/// assert_eq!(usage.total(), 1_280);
/// assert_eq!(Usage::unsplit(40).total(), 40);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    model: Option<ModelName>,
    counts: Counts,
}

/// A model, named by its provider and the provider's name for it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModelName {
    provider: String,
    model: String,
}

impl ModelName {
    /// The provider serving the model.
    #[must_use]
    pub fn provider(&self) -> &str {
        &self.provider
    }

    /// The provider's name for the model.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counts {
    Split { input: u64, output: u64 },
    Unsplit(u64),
}

impl Usage {
    /// The usage of one language-model call: its model, its input tokens
    /// and its output tokens.
    ///
    /// # Panics
    ///
    /// Panics if `provider` or `model` is empty: every count is tied to a
    /// named model.
    #[must_use]
    pub fn of(provider: &str, model: &str, input: u64, output: u64) -> Self {
        assert!(!provider.is_empty(), "Usage::of needs a provider name");
        assert!(!model.is_empty(), "Usage::of needs a model name");
        Self {
            model: Some(ModelName {
                provider: provider.to_owned(),
                model: model.to_owned(),
            }),
            counts: Counts::Split { input, output },
        }
    }

    /// The cost of one call of a service that is not a language model,
    /// known only as one number with no model behind it.
    #[must_use]
    pub const fn unsplit(total: u64) -> Self {
        Self {
            model: None,
            counts: Counts::Unsplit(total),
        }
    }

    /// The model the tokens are counted against, if one was named.
    #[must_use]
    pub const fn model(&self) -> Option<&ModelName> {
        self.model.as_ref()
    }

    /// The input tokens, when they were stated apart.
    #[must_use]
    pub const fn input(&self) -> Option<u64> {
        match self.counts {
            Counts::Split { input, .. } => Some(input),
            Counts::Unsplit(_) => None,
        }
    }

    /// The output tokens, when they were stated apart.
    #[must_use]
    pub const fn output(&self) -> Option<u64> {
        match self.counts {
            Counts::Split { output, .. } => Some(output),
            Counts::Unsplit(_) => None,
        }
    }

    /// All the tokens of the call.
    #[must_use]
    pub const fn total(&self) -> u64 {
        match self.counts {
            Counts::Split { input, output } => input + output,
            Counts::Unsplit(total) => total,
        }
    }
}

/// The tokens one caller spent on one model, summed over its calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerRow {
    caller: String,
    model: Option<ModelName>,
    input: u64,
    output: u64,
    unsplit: u64,
}

impl LedgerRow {
    /// The service or judge that made the calls, by name.
    #[must_use]
    pub fn caller(&self) -> &str {
        &self.caller
    }

    /// The model the calls went to; `None` for counts with no model.
    #[must_use]
    pub const fn model(&self) -> Option<&ModelName> {
        self.model.as_ref()
    }

    /// The input tokens, summed.
    #[must_use]
    pub const fn input(&self) -> u64 {
        self.input
    }

    /// The output tokens, summed.
    #[must_use]
    pub const fn output(&self) -> u64 {
        self.output
    }

    /// Tokens recorded with no input and output split, summed.
    #[must_use]
    pub const fn unsplit(&self) -> u64 {
        self.unsplit
    }

    /// Every token of the row.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.input + self.output + self.unsplit
    }
}

/// Every model call of a run, recorded once with two labels: the caller
/// (the service under test or a judge, by name) and the model.
///
/// Totals per caller and per model are sums over the same rows, so a model
/// that served the service and a judge is counted once in each view.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenLedger {
    rows: Vec<LedgerRow>,
}

impl TokenLedger {
    /// An empty ledger.
    #[must_use]
    pub const fn new() -> Self {
        Self { rows: Vec::new() }
    }

    /// Records one call's usage against `caller`.
    ///
    /// # Panics
    ///
    /// Panics if `caller` is empty.
    pub fn record(&mut self, caller: &str, usage: Usage) {
        assert!(!caller.is_empty(), "a ledger entry needs a caller name");
        let Usage { model, counts } = usage;
        let row = self.row_for(caller, model.as_ref());
        match counts {
            Counts::Split { input, output } => {
                row.input += input;
                row.output += output;
            }
            Counts::Unsplit(total) => row.unsplit += total,
        }
    }

    /// The rows, one per caller and model, in the order first recorded.
    #[must_use]
    pub fn rows(&self) -> &[LedgerRow] {
        &self.rows
    }

    /// The rows as run records state them, for callers of one kind.
    #[must_use]
    pub fn token_rows(&self, kind: TokenCallerKind) -> Vec<TokenRow> {
        self.rows
            .iter()
            .map(|row| {
                let split = row.model.is_some();
                TokenRow {
                    caller: row.caller.clone(),
                    kind,
                    provider: row.model.as_ref().map(|model| model.provider.clone()),
                    model: row
                        .model
                        .as_ref()
                        .map_or_else(|| TokenRow::UNNAMED.to_owned(), |model| model.model.clone()),
                    input: split.then_some(row.input),
                    output: split.then_some(row.output),
                    unsplit: (!split).then_some(row.unsplit),
                }
            })
            .collect()
    }

    /// Every token recorded against `caller`.
    #[must_use]
    pub fn total_for(&self, caller: &str) -> u64 {
        self.rows
            .iter()
            .filter(|row| row.caller == caller)
            .map(LedgerRow::total)
            .sum()
    }

    /// Every token recorded.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.rows.iter().map(LedgerRow::total).sum()
    }

    /// Adds every row of `other` to this ledger, row by row.
    pub fn absorb(&mut self, other: &Self) {
        for row in &other.rows {
            let into = self.row_for(&row.caller, row.model.as_ref());
            into.input += row.input;
            into.output += row.output;
            into.unsplit += row.unsplit;
        }
    }

    fn row_for(&mut self, caller: &str, model: Option<&ModelName>) -> &mut LedgerRow {
        let position = self
            .rows
            .iter()
            .position(|row| row.caller == caller && row.model.as_ref() == model);
        let index = position.unwrap_or_else(|| {
            self.rows.push(LedgerRow {
                caller: caller.to_owned(),
                model: model.cloned(),
                input: 0,
                output: 0,
                unsplit: 0,
            });
            self.rows.len() - 1
        });
        &mut self.rows[index]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_split_usage_states_both_counts_and_their_sum() {
        let usage = Usage::of("openai", "small", 100, 20);
        assert_eq!(usage.input(), Some(100));
        assert_eq!(usage.output(), Some(20));
        assert_eq!(usage.total(), 120);
        assert_eq!(usage.model().map(ModelName::model), Some("small"));
    }

    #[test]
    fn an_unsplit_usage_has_no_model_and_no_split() {
        let usage = Usage::unsplit(7);
        assert_eq!(usage.model(), None);
        assert_eq!(usage.input(), None);
        assert_eq!(usage.total(), 7);
    }

    #[test]
    #[should_panic(expected = "needs a model name")]
    fn a_usage_without_a_model_name_is_refused() {
        let _ = Usage::of("openai", "", 1, 1);
    }

    #[test]
    #[should_panic(expected = "needs a provider name")]
    fn a_usage_without_a_provider_name_is_refused() {
        let _ = Usage::of("", "small", 1, 1);
    }

    #[test]
    fn calls_of_one_caller_to_one_model_share_a_row() {
        let mut ledger = TokenLedger::new();
        ledger.record("safe-advice", Usage::of("anthropic", "haiku", 10, 2));
        ledger.record("safe-advice", Usage::of("anthropic", "haiku", 5, 1));
        assert_eq!(ledger.rows().len(), 1);
        assert_eq!(ledger.rows()[0].input(), 15);
        assert_eq!(ledger.rows()[0].output(), 3);
    }

    #[test]
    fn callers_and_models_are_kept_apart() {
        let mut ledger = TokenLedger::new();
        ledger.record("service", Usage::of("anthropic", "haiku", 10, 2));
        ledger.record("judge", Usage::of("anthropic", "haiku", 4, 1));
        ledger.record("judge", Usage::of("openai", "small", 3, 3));
        ledger.record("service", Usage::unsplit(9));
        assert_eq!(ledger.rows().len(), 4);
        assert_eq!(ledger.total_for("service"), 21);
        assert_eq!(ledger.total_for("judge"), 11);
        assert_eq!(ledger.total(), 32);
    }

    #[test]
    fn absorbing_a_ledger_adds_row_to_matching_row() {
        let mut run = TokenLedger::new();
        run.record("service", Usage::of("anthropic", "haiku", 10, 2));
        let mut sample = TokenLedger::new();
        sample.record("service", Usage::of("anthropic", "haiku", 5, 1));
        sample.record("judge", Usage::unsplit(7));
        run.absorb(&sample);
        assert_eq!(run.rows().len(), 2);
        assert_eq!(run.rows()[0].input(), 15);
        assert_eq!(run.total_for("judge"), 7);
    }

    #[test]
    #[should_panic(expected = "needs a caller name")]
    fn an_entry_without_a_caller_is_refused() {
        TokenLedger::new().record("", Usage::unsplit(1));
    }
}
