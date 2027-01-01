//! Judges: deciding, trial by trial, whether a response has a property no
//! deterministic check can establish.
//!
//! A judge reads three texts — what was sent to the service, what it
//! returned, and optionally a rubric for that one input — and answers with a
//! [`Judgement`]: pass, fail, or cannot-judge. A judge is an instrument of
//! the test. When it gives no judgement, the trial is *undecided* for the
//! criterion that asked; a judge's failure is never evidence about the
//! service under test.
//!
//! The core of this module has no language-model vocabulary: a
//! [`ScriptedJudge`] answers from a closure, which is how a contract with a
//! judged criterion is tested without a model. A judge backed by a language
//! model is [`LanguageModelJudge`], behind the `language-model-judge` feature.

#[cfg(feature = "decision-model")]
pub(crate) mod decision_capture;
mod failure;
mod fingerprint;
mod judgement;
#[cfg(feature = "language-model-judge")]
mod language_model;
#[cfg(feature = "decision-model")]
pub use language_model::{ChoiceConfig, ChoiceJudge, choice_service, deployment_id};
mod request;
mod scripted;
mod stock;

use crate::controls::TokenLedger;

pub use failure::{DeliveryCause, JudgeDefect, JudgeFailure, Undelivered};
pub use fingerprint::{canonical_text, fingerprint_of};
pub use judgement::{ChoiceJudgement, ChoiceLabel, Judged, Judgement};
#[cfg(feature = "language-model-judge")]
pub use language_model::{
    JudgeConfigurationError, LanguageModelJudge, LanguageModelJudgeBuilder, Prompt, Provider,
    text_service,
};
pub use request::{JudgeRequest, RequestTemplate, TemplateRefusal, template_refusal};
pub use scripted::{ScriptedJudge, ScriptedJudgeBuilder};
pub use stock::{RubricUse, StockInstruction, stock_instruction, stock_instructions};

/// The version of the judgement schema every judge answers in.
pub const JUDGEMENT_SCHEMA_VERSION: &str = "mavai-judgement/1";

/// The prefix of a judge's covariate: a run's identity holds one
/// configuration covariate `judge:<name>` for each judge its criteria name,
/// with the judge's fingerprint as its value.
pub const JUDGE_COVARIATE_PREFIX: &str = "judge:";

/// The key of the covariate under which a named judge enters a run's
/// identity.
///
/// ```
/// assert_eq!(feotest::judging::judge_covariate("safe-advice"), "judge:safe-advice");
/// ```
#[must_use]
pub fn judge_covariate(name: &str) -> String {
    format!("{JUDGE_COVARIATE_PREFIX}{name}")
}

/// The judgement schema, as JSON text: what a judge backed by a model
/// imposes on the model's answer through the provider's structured output.
pub const JUDGEMENT_SCHEMA: &str = include_str!("material/mavai-judgement-1.schema.json");

/// The version of the default request layout: the fixed text and one JSON
/// object of strings.
pub const REQUEST_LAYOUT_VERSION: &str = "mavai-judge-request/1";

/// A judge: asked once per judged trial, it decides whether a response passes.
///
/// An implementation must be safe to share across threads: a criterion
/// holds its judge in an `Arc`.
pub trait Judge: Send + Sync {
    /// The judge's name: the `<name>` of the run's `judge:<name>` covariate.
    fn name(&self) -> &str;

    /// What identifies this judge's judgements: the value of that covariate.
    fn fingerprint(&self) -> &str;

    /// Whether this judge produces categorical choice evidence.
    fn is_choice(&self) -> bool {
        false
    }

    /// Public deployment binding used when selecting a previously measured baseline.
    fn decision_binding(&self) -> Option<serde_json::Value> {
        self.is_choice()
            .then(|| serde_json::json!({"state":"unresolved"}))
    }

    /// Whether the judge reads a rubric. Known for a judge on a stock
    /// instruction or on a request template; [`RubricUse::Unstated`]
    /// otherwise.
    fn rubric_use(&self) -> RubricUse {
        RubricUse::Unstated
    }

    /// The stock instruction the judge is given, if it is given one.
    fn stock_instruction(&self) -> Option<&'static StockInstruction> {
        None
    }

    /// Everything the judge runs under, as a baseline's provenance records
    /// it: what the fingerprint covers, and what only decides whether a
    /// judgement arrives, such as its retry, pacing and budget. Recorded beside the
    /// fingerprint and never compared. Empty unless the judge states it.
    fn configuration(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// The attempts the judge allows for one judgement: 1 unless it
    /// declares a retry policy. A run's records use it to tell a judge that
    /// used no retry from one that declares none.
    fn attempts_allowed(&self) -> u32 {
        1
    }

    /// The judge's own token budget, if it declares one: it is never the
    /// service's. Before each sample the run stops if the tokens the judge
    /// has spent in it reach this budget, and the run's records name the
    /// judge as the budget's owner.
    fn token_budget(&self) -> Option<u64> {
        None
    }

    /// Fixed token charge per sample that invokes this judge.
    fn token_charge(&self) -> u64 {
        0
    }

    /// Wall-clock budget starting at this judge's first call in a run.
    fn time_budget(&self) -> Option<std::time::Duration> {
        None
    }

    /// Evaluate the samples completed before this judge exhausted its budget.
    fn evaluates_partial(&self) -> bool {
        false
    }

    /// Asks for one judgement.
    ///
    /// The tokens the judge spends are recorded in `tokens` under the
    /// judge's own name, never the service's.
    ///
    /// # Errors
    ///
    /// [`JudgeFailure::Undelivered`] when no judgement arrived, or what
    /// arrived could not be read as one: the trial is undecided.
    /// [`JudgeFailure::Defect`] when the judge cannot be used as configured:
    /// the run stops.
    fn judge(
        &self,
        request: &JudgeRequest,
        tokens: &mut TokenLedger,
    ) -> Result<Judged, JudgeFailure>;
}
