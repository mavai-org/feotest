//! The token ledger as run records state it.

use serde::{Deserialize, Serialize};

/// Who made the calls a [`TokenRow`] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenCallerKind {
    /// The service under test.
    Service,
    /// A judge.
    Judge,
}

impl TokenCallerKind {
    /// The kind as run records spell it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Judge => "judge",
        }
    }
}

/// The tokens one caller spent on one model over a run, as the verdict
/// record and the experiment files state them.
///
/// A row states its input and output tokens apart, or, where the caller
/// reports one number, that number as `unsplit`. Totals per caller and per
/// model are sums over the rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenRow {
    /// The service or judge that made the calls, by name.
    pub caller: String,
    /// Whether the caller is the service under test or a judge.
    pub kind: TokenCallerKind,
    /// The provider, where one is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The model, or [`UNNAMED`](Self::UNNAMED) where the caller names none.
    pub model: String,
    /// Input tokens, where counted apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<u64>,
    /// Output tokens, where counted apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    /// Tokens reported as one number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsplit: Option<u64>,
}

impl TokenRow {
    /// The model of a caller that reports tokens without naming one.
    pub const UNNAMED: &'static str = "unnamed";
}
