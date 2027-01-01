//! A single assembled criterion: a named, type-erased judgement on a sample.

use super::{CheckPolicy, OptionalSlack, policy::Identity};
use std::any::Any;
use std::sync::Arc;

use crate::controls::TokenLedger;
use crate::criteria::result::CriterionSampleResult;
use crate::judging::{Judge, JudgeDefect};

/// What a check may read beyond the value it checks: the sample's input, how
/// that input reads to a judge, and the ledger a judge records its tokens in.
pub struct Reach<'a> {
    pub(super) views: super::view::Cache,
    pub(crate) input: Option<&'a dyn Any>,
    pub(crate) judged_input: Option<&'a str>,
    pub(crate) tokens: &'a mut TokenLedger,
}

/// A criterion's type-erased evaluation: the sample's output, the optional
/// per-sample expected value and the sample's [`Reach`] in, the sample result
/// out, or the defect of a judge that cannot be used. Any transform is
/// collapsed into this closure at build time, so the criterion's whole
/// behaviour lives behind one type.
pub type Evaluate<O> = Box<
    dyn Fn(&O, Option<&O>, &mut Reach<'_>) -> Result<CriterionSampleResult, JudgeDefect>
        + Send
        + Sync,
>;

/// The target a criterion is judged against.
///
/// `meeting()` produces a normative target whose rate is stated explicitly;
/// `empirical()` produces a target whose rate is derived from a measured
/// baseline (resolved downstream, when the verdict is computed); the
/// zero-failures kind is observational and carries no rate.
#[derive(Debug, Clone, PartialEq)]
pub enum CriterionTarget {
    /// A normative pass rate asserted from a document (`meeting().pass_rate(r)`).
    NormativeRate(f64),
    /// A pass rate derived from a measured baseline (`empirical().pass_rate()`).
    EmpiricalRate,
    /// An observational zero-failures criterion (`*.zero_failures()`).
    ZeroFailures,
}

/// One sample as the criteria see it: the input the service was sent, the
/// response, how the input reads to a judge, and the expected value.
///
/// ```
/// use feotest::criteria::Sample;
///
/// let question = "Is 4 g of paracetamol a day safe?".to_owned();
/// let response = "Yes, for most adults.".to_owned();
/// let sample = Sample::new(&question, &response).judged_input(Some(question.clone()));
/// assert_eq!(sample.output(), "Yes, for most adults.");
/// ```
pub struct Sample<'a, O> {
    input: &'a dyn Any,
    output: &'a O,
    judged_input: Option<String>,
    expected: Option<&'a O>,
}

impl<'a, O> Sample<'a, O> {
    /// A sample of `output`, the service's response to `input`.
    #[must_use]
    pub fn new<I: 'static>(input: &'a I, output: &'a O) -> Self {
        Self {
            input,
            output,
            judged_input: None,
            expected: None,
        }
    }

    /// How the input reads to a judge; `None` where the contract does not
    /// state it.
    #[must_use]
    pub fn judged_input(mut self, judged_input: Option<String>) -> Self {
        self.judged_input = judged_input;
        self
    }

    /// The known-correct output for this input, if the contract has one.
    #[must_use]
    pub const fn expected(mut self, expected: Option<&'a O>) -> Self {
        self.expected = expected;
        self
    }

    /// The service's response.
    #[must_use]
    pub const fn output(&self) -> &O {
        self.output
    }

    pub(crate) fn reach<'r>(&'r self, tokens: &'r mut TokenLedger) -> Reach<'r> {
        Reach {
            views: super::view::Cache::new(),
            input: Some(self.input),
            judged_input: self.judged_input.as_deref(),
            tokens,
        }
    }

    pub(crate) const fn expected_value(&self) -> Option<&'a O> {
        self.expected
    }
}

/// One assembled criterion over a contract output type `O`.
///
/// Built through [`Criterion::meeting`](crate::criteria::Criterion::meeting) or
/// [`Criterion::empirical`](crate::criteria::Criterion::empirical). Any
/// transform step is collapsed into the evaluation closure at build time, so
/// the transformed value type does not escape into this type — every criterion
/// over the same `O` has the same type and can sit in one collection.
// mavai-ref: JVI-JGG2K8= — do not remove (resolves in mavai-orchestrator)
// mavai-ref: JVI-K90P6S1 — do not remove (resolves in mavai-orchestrator)
pub struct Criterion<O> {
    pub(super) design_alternative_rate: Option<f64>,
    pub(super) contract_ref: Option<String>,
    pub(super) origin: Option<crate::model::ThresholdOrigin>,
    pub(super) judge_policies: Vec<(usize, CheckPolicy)>,
    pub(super) deterministic: Vec<(Identity, CheckPolicy)>,
    pub(super) slack: Option<OptionalSlack>,
    name: String,
    target: CriterionTarget,
    confidence: Option<f64>,
    postconditions: Vec<String>,
    judges: Vec<Arc<dyn Judge>>,
    reads_input: bool,
    evaluate: Evaluate<O>,
}

/// What a built criterion is made of, besides its target.
pub struct Parts<O> {
    pub(super) judge_policies: Vec<(usize, CheckPolicy)>,
    pub(super) deterministic: Vec<(Identity, CheckPolicy)>,
    pub(super) slack: Option<OptionalSlack>,
    pub(crate) name: String,
    pub(crate) confidence: Option<f64>,
    pub(crate) postconditions: Vec<String>,
    pub(crate) judges: Vec<Arc<dyn Judge>>,
    pub(crate) reads_input: bool,
    pub(crate) evaluate: Evaluate<O>,
}

impl<O> Criterion<O> {
    pub(crate) fn new(target: CriterionTarget, parts: Parts<O>) -> Self {
        Self {
            design_alternative_rate: None,
            contract_ref: None,
            origin: None,
            name: parts.name,
            deterministic: parts.deterministic,
            slack: parts.slack,
            target,
            confidence: parts.confidence,
            postconditions: parts.postconditions,
            judges: parts.judges,
            judge_policies: parts.judge_policies,
            reads_input: parts.reads_input,
            evaluate: parts.evaluate,
        }
    }

    /// Price an empirical criterion at the declared degraded success rate.
    ///
    /// # Panics
    /// Panics for a non-empirical criterion or a rate outside the open unit interval.
    #[must_use]
    pub fn with_design_alternative_rate(mut self, rate: f64) -> Self {
        assert!(matches!(self.target, CriterionTarget::EmpiricalRate) && rate > 0.0 && rate < 1.0);
        self.design_alternative_rate = Some(rate);
        self
    }

    /// Identify the source document for this criterion.
    #[must_use]
    pub fn with_contract_ref(mut self, reference: impl Into<String>) -> Self {
        self.contract_ref = Some(reference.into());
        self
    }

    /// State the provenance of the rate this criterion declares.
    #[must_use]
    pub const fn with_threshold_origin(mut self, origin: crate::model::ThresholdOrigin) -> Self {
        self.origin = Some(origin);
        self
    }

    /// The confidence level this criterion declared for its own decision.
    #[must_use]
    pub const fn confidence(&self) -> Option<f64> {
        self.confidence
    }

    /// The criterion's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The target the criterion is judged against.
    #[must_use]
    pub const fn target(&self) -> &CriterionTarget {
        &self.target
    }

    /// The names of the criterion's checks, in declaration order; a judged
    /// check is named by its judge.
    #[must_use]
    pub fn postconditions(&self) -> &[String] {
        &self.postconditions
    }

    /// The judges the criterion names, in declaration order.
    #[must_use]
    pub fn judges(&self) -> &[Arc<dyn Judge>] {
        &self.judges
    }

    /// Whether a check reads the input: a judge, or a per-input check.
    #[must_use]
    pub const fn reads_input(&self) -> bool {
        self.reads_input
    }

    pub(super) fn with_reach(
        &self,
        output: &O,
        expected: Option<&O>,
        reach: &mut Reach<'_>,
    ) -> Result<CriterionSampleResult, JudgeDefect> {
        (self.evaluate)(output, expected, reach)
    }

    /// Evaluates the criterion on an output alone, for a criterion none of
    /// whose checks reads the input.
    ///
    /// Every check is evaluated, in declaration order, and each failure is
    /// recorded. Postcondition criteria ignore `expected`; a
    /// reference-matching criterion routes it through its matcher.
    ///
    /// # Panics
    ///
    /// Panics if a check reads the input (use [`evaluate_sample`]), or if a
    /// reference-matching criterion is given no `expected` value — a contract
    /// that declares such a criterion must supply a reference value for every
    /// sample (via [`ServiceContract::expected`]).
    ///
    /// [`evaluate_sample`]: Self::evaluate_sample
    /// [`ServiceContract::expected`]: crate::service_contract::ServiceContract::expected
    #[must_use]
    pub fn evaluate(&self, output: &O, expected: Option<&O>) -> CriterionSampleResult {
        let mut tokens = TokenLedger::new();
        let mut reach = Reach {
            views: super::view::Cache::new(),
            input: None,
            judged_input: None,
            tokens: &mut tokens,
        };
        (self.evaluate)(output, expected, &mut reach)
            .expect("a criterion that reads no input asks no judge, so meets no judge's defect")
    }

    /// Evaluates the criterion on a sample. A judge records the tokens it
    /// spends in `tokens`.
    ///
    /// # Errors
    ///
    /// Returns the [`JudgeDefect`] of a judge that cannot be used as configured:
    /// the run stops.
    ///
    /// # Panics
    ///
    /// Panics as [`evaluate`](Self::evaluate) does for a missing expected
    /// value, and when a judge is to be asked and the sample does not say how
    /// its input reads to a judge.
    pub fn evaluate_sample(
        &self,
        sample: &Sample<'_, O>,
        tokens: &mut TokenLedger,
    ) -> Result<CriterionSampleResult, JudgeDefect> {
        let mut reach = sample.reach(tokens);
        (self.evaluate)(sample.output, sample.expected_value(), &mut reach)
    }
}

impl<O> std::fmt::Debug for Criterion<O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let judges: Vec<&str> = self.judges.iter().map(|j| j.name()).collect();
        f.debug_struct("Criterion")
            .field("name", &self.name)
            .field("target", &self.target)
            .field("confidence", &self.confidence)
            .field("postconditions", &self.postconditions)
            .field("judges", &judges)
            .finish_non_exhaustive()
    }
}
