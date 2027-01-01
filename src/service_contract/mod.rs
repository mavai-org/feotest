//! The unit of work under test.
//!
//! A service contract represents a named service invocation together with its
//! associated configuration, contract, and operational controls. It is the
//! central organising concept that ties together what is being tested, how
//! success is defined, and under what conditions testing occurs.

use std::fmt;

pub mod declared_input;
pub mod model_configuration;
/// Canonical value of a typed input.
pub type InputIdentity = serde_json::Value;
mod judges;

pub(crate) use judges::JudgeIdentity;

use crate::controls::Cost;
use crate::criteria::{Criteria, InputCheck, RubricSource};
use crate::latency::LatencyCriterion;
use crate::model::{InvokeError, Outcome};
use crate::spec::namer::CovariateProfile;

/// A named, repeatable service invocation together with how its responses are
/// judged.
///
/// A contract carries its identity and metadata, knows how to [`invoke`] the
/// service to produce a raw response, and exposes the [`criteria`] that judge
/// that response. One `impl` block per contract defines the whole thing.
///
/// [`invoke`]: ServiceContract::invoke
/// [`criteria`]: ServiceContract::criteria
// mavai-ref: JVI-SMQ2S1R — do not remove (resolves in mavai-orchestrator)
pub trait ServiceContract: Send + Sync {
    /// The input fed to each invocation.
    type Input: 'static;

    /// The raw response the service returns — malformed or not. Criteria parse
    /// and judge it; a malformed response is a contract failure, not a defect.
    type Output;

    /// Unique identifier for this service contract.
    ///
    /// Used in spec filenames, reports, and CLI output.
    /// Convention: lowercase with dots as separators (e.g., `"shopping.product.search"`).
    fn id(&self) -> &str;

    /// Name of the invoked service in a persisted baseline's identity.
    fn service_name(&self) -> &str {
        self.id()
    }

    /// Bounded description of this service input for the experiment record.
    fn input_excerpt(&self, _input: &Self::Input) -> Option<&str> {
        None
    }

    /// Public deployment binding when qualifying a decision judge as the measured service.
    fn subject_decision_binding(&self) -> Option<(String, serde_json::Value)> {
        None
    }

    /// Informational service configuration accompanying a measured baseline.
    fn baseline_factors(&self) -> std::collections::BTreeMap<String, String> {
        std::collections::BTreeMap::new()
    }

    /// Stable key for one input in a persisted baseline. Text inputs have a
    /// built-in representation. Override this for structured inputs, including
    /// every field that changes the trial. Keys are hashed before persistence.
    #[allow(
        clippy::unused_self,
        reason = "contract implementations may choose domain-specific keys"
    )]
    fn baseline_input_key(&self, input: &Self::Input) -> Option<String> {
        let value = input as &dyn std::any::Any;
        value
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| value.downcast_ref::<&str>().map(|text| (*text).to_owned()))
    }

    /// Stable identity of the entire input population. Override when the
    /// originating measurement framework uses another corpus encoding.
    /// Compute this from the active inputs independently of the stored record.
    fn baseline_inputs_identity(&self, inputs: &[Self::Input]) -> Option<String>
    where
        Self: Sized,
    {
        crate::spec::identity::corpus(self, inputs)
    }

    /// Structured canonical input for a declarative corpus.
    fn typed_input_identity(&self, _input: &Self::Input) -> Option<serde_json::Value> {
        None
    }

    /// Apply declared run controls to a newly planned run.
    fn configure_run(
        &self,
        config: crate::controls::ExecutionConfig,
    ) -> crate::controls::ExecutionConfig {
        config
    }

    /// Default confidence for functional decisions under a fixed sample count.
    fn test_confidence(&self) -> f64 {
        crate::statistics::defaults::DEFAULT_CONFIDENCE
    }

    /// Statistical intent authored in the declaration.
    fn test_intent(&self) -> crate::statistics::rules::TestIntent {
        crate::statistics::rules::TestIntent::Verification
    }

    /// Human-readable description.
    #[allow(
        clippy::unused_self,
        clippy::unnecessary_literal_bound,
        reason = "default trait impl — signature must match trait"
    )]
    fn description(&self) -> &str {
        ""
    }

    /// Number of warm-up invocations to discard before counting.
    ///
    /// Addresses cold-start non-stationarity (caches, connection pools, JIT).
    /// Warmup is additive: `samples=100` + `warmup=5` = 105 total invocations.
    fn warmup(&self) -> u32 {
        0
    }

    /// Covariate declarations for this service contract.
    fn covariates(&self) -> Vec<CovariateDeclaration> {
        vec![]
    }

    /// Resolves covariate values at the current point in time.
    ///
    /// Returns a profile with resolved values for all declared covariates.
    /// The default implementation returns an empty profile. Service contracts that
    /// declare covariates should override this to provide resolved values.
    fn resolve_covariates(&self) -> CovariateProfile {
        CovariateProfile::empty()
    }

    /// Invokes the service once, producing its raw response.
    ///
    /// Returns `Ok(output)` whenever a response, well-formed or malformed,
    /// comes back; the response is judged by [`criteria`](Self::criteria).
    ///
    /// The service call reports the tokens of each model call it makes
    /// through `cost`, with [`Cost::record`].
    ///
    /// # Errors
    ///
    /// [`InvokeError::Undelivered`] when nothing usable came back, with its
    /// delivery cause (a 429, a 5xx, a timeout, an unreachable endpoint):
    /// the sample fails with that cause, and the run goes on.
    /// [`InvokeError::Defect`] when the service cannot be used as
    /// configured: the run stops. A panic in `invoke` is a defect too.
    fn invoke(&self, input: &Self::Input, cost: &mut Cost) -> Result<Self::Output, InvokeError>;

    /// The acceptance criteria for this contract.
    ///
    /// Each criterion is judged independently on every sample's response — no
    /// short-circuit across criteria — yielding a pass rate per criterion.
    fn criteria(&self) -> Criteria<Self::Output>;

    /// The known-correct output for this input, when the contract is backed by
    /// a golden dataset.
    ///
    /// `None` — the default — means the contract supplies no reference value.
    /// A reference-matching criterion (`matching` / `matching_equality`)
    /// declared on a contract that returns `None` for a sample aborts the run
    /// as a defect: the contract promised reference-matching and supplied no
    /// ground truth. The expected value conceptually travels with the input;
    /// override this to project it out.
    fn expected(&self, _input: &Self::Input) -> Option<Self::Output> {
        None
    }

    /// How an input of this contract reads to a judge: what was sent to the
    /// service, as text.
    ///
    /// `None`, the default, means "not stated". A contract whose criteria
    /// name a judge must state it for every input: a run is refused before
    /// its first sample if this gives `None` for any of them.
    fn judged_input(&self, _input: &Self::Input) -> Option<String> {
        None
    }

    /// A rubric drawn from each input, for a judge that compares the
    /// response with one. The compiler checks the closure against this
    /// contract's input type. Where it gives `None` for an input, the judge is
    /// not asked for that input and the check counts skipped.
    ///
    /// The [`RubricSource`] forgets the input type: use it only in this
    /// contract's own criteria.
    fn rubric(
        &self,
        source: impl Fn(&Self::Input) -> Option<String> + Send + Sync + 'static,
    ) -> RubricSource
    where
        Self: Sized,
    {
        RubricSource::of(source)
    }

    /// A deterministic check that sees the input as well as the value under
    /// check, for [`satisfies_per_input`](crate::criteria::CriterionBuild::satisfies_per_input).
    /// The compiler checks the closure against this contract's input type.
    ///
    /// The [`InputCheck`] forgets the input type: use it only in this
    /// contract's own criteria.
    fn per_input<T: 'static>(
        &self,
        check: impl Fn(&Self::Input, &T) -> Outcome + Send + Sync + 'static,
    ) -> InputCheck<T>
    where
        Self: Sized,
    {
        InputCheck::of(check)
    }

    /// The contract's latency commitment, if any.
    ///
    /// A contract declares **at most one** latency criterion: a service has a
    /// single latency profile, so one criterion (bounding any number of
    /// percentiles) holds the whole commitment. `None` — the default — means
    /// the contract makes no latency assertion.
    fn latency(&self) -> Option<LatencyCriterion> {
        None
    }
}

/// Refuses, before the first sample, a contract whose criteria name a judge
/// but which does not say how each of its inputs reads to a judge.
///
/// # Panics
///
/// Panics, naming the criterion, the judge and the first input without a
/// judged reading, when [`ServiceContract::judged_input`] gives `None` for
/// any input.
pub(crate) fn require_judged_input<C: ServiceContract>(
    contract: &C,
    criteria: &Criteria<C::Output>,
    inputs: &[C::Input],
) where
    C::Output: 'static,
{
    let Some((criterion, judge)) = criteria.first_judged() else {
        return;
    };
    if let Some(position) = inputs
        .iter()
        .position(|input| contract.judged_input(input).is_none())
    {
        panic!(
            "criterion '{criterion}' names judge '{judge}', but the contract does not say how \
             input {} of {} reads to a judge: implement ServiceContract::judged_input",
            position + 1,
            inputs.len()
        );
    }
}

/// A service contract that exposes configurable factors.
///
/// Experiments that need to manipulate configuration (explore, optimize)
/// require `T: ServiceContract + Configurable`. Service contracts that do not expose
/// configurable factors simply do not implement this trait.
// mavai-ref: JVI-0CRN8G6 — do not remove (resolves in mavai-orchestrator)
pub trait Configurable: ServiceContract {
    /// Returns the current value of a named factor.
    fn get_factor(&self, name: &str) -> Option<FactorValue>;

    /// Sets a named factor.
    ///
    /// # Errors
    ///
    /// Returns `Err` if the factor name is unknown or the value is invalid.
    fn set_factor(&mut self, name: &str, value: FactorValue) -> Result<(), FactorError>;

    /// Lists the names of all configurable factors.
    fn factor_names(&self) -> Vec<&str>;
}

/// A value that can be assigned to a configurable factor.
#[derive(Debug, Clone, PartialEq)]
pub enum FactorValue {
    /// A string value.
    String(String),
    /// A floating-point value.
    Float(f64),
    /// An integer value.
    Int(i64),
    /// A boolean value.
    Bool(bool),
}

impl fmt::Display for FactorValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::String(s) => write!(f, "{s}"),
            Self::Float(v) => write!(f, "{v}"),
            Self::Int(v) => write!(f, "{v}"),
            Self::Bool(v) => write!(f, "{v}"),
        }
    }
}

/// An error returned when a factor operation fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactorError {
    factor: String,
    reason: String,
}

impl FactorError {
    /// Creates a new factor error.
    #[must_use]
    pub fn new(factor: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            factor: factor.into(),
            reason: reason.into(),
        }
    }

    /// The name of the factor that caused the error.
    #[must_use]
    pub fn factor(&self) -> &str {
        &self.factor
    }

    /// Why the operation failed.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

impl fmt::Display for FactorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "factor '{}': {}", self.factor, self.reason)
    }
}

impl std::error::Error for FactorError {}

/// The category of a covariate, affecting baseline matching semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CovariateCategory {
    /// Hard gate — fails if no match during baseline selection.
    Configuration,
    /// Soft match with temporal-specific warning.
    Temporal,
    /// Soft match with infrastructure warning.
    Infrastructure,
    /// Soft match with operational warning.
    Operational,
    /// Soft match for external service dependencies.
    ExternalDependency,
    /// Soft match for data context.
    DataState,
}

impl CovariateCategory {
    /// Whether this category acts as a hard gate during baseline selection.
    ///
    /// Configuration covariates must match exactly; all others are scored
    /// as soft matches with warnings on mismatch.
    #[must_use]
    pub const fn is_hard_gate(self) -> bool {
        matches!(self, Self::Configuration)
    }
}

impl fmt::Display for CovariateCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration => write!(f, "Configuration"),
            Self::Temporal => write!(f, "Temporal"),
            Self::Infrastructure => write!(f, "Infrastructure"),
            Self::Operational => write!(f, "Operational"),
            Self::ExternalDependency => write!(f, "ExternalDependency"),
            Self::DataState => write!(f, "DataState"),
        }
    }
}

/// A covariate declaration on a service contract.
///
/// Covariates represent contextual factors that drive variance in system
/// behaviour. They are declared on service contracts for baseline matching.
#[derive(Debug, Clone, PartialEq, Eq)]
// mavai-ref: JVI-44AD1Q8 — do not remove (resolves in mavai-orchestrator)
pub struct CovariateDeclaration {
    key: String,
    category: CovariateCategory,
}

impl CovariateDeclaration {
    /// Creates a new covariate declaration.
    #[must_use]
    pub fn new(key: impl Into<String>, category: CovariateCategory) -> Self {
        Self {
            key: key.into(),
            category,
        }
    }

    /// Built-in: sensitivity to day of week.
    #[must_use]
    pub fn day_of_week() -> Self {
        Self::new("day-of-week", CovariateCategory::Temporal)
    }

    /// Built-in: sensitivity to time of day.
    #[must_use]
    pub fn time_of_day() -> Self {
        Self::new("time-of-day", CovariateCategory::Temporal)
    }

    /// Built-in: sensitivity to deployment region.
    #[must_use]
    pub fn region() -> Self {
        Self::new("region", CovariateCategory::Infrastructure)
    }

    /// Built-in: sensitivity to timezone.
    #[must_use]
    pub fn timezone() -> Self {
        Self::new("timezone", CovariateCategory::Infrastructure)
    }

    /// A judge's covariate, `judge:<name>`, a hard gate. A contract whose
    /// criteria name a judge needs no declaration: the run adds this one
    /// itself. A judge's own contract, whose service under test is the
    /// judge, declares it and resolves it to the judge's
    /// [`fingerprint`](crate::judging::Judge::fingerprint), so that its
    /// baselines carry the value the judged contracts' records carry.
    #[must_use]
    pub fn judge(name: &str) -> Self {
        Self::new(
            crate::judging::judge_covariate(name),
            CovariateCategory::Configuration,
        )
    }

    /// The covariate key.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The covariate category.
    #[must_use]
    pub const fn category(&self) -> CovariateCategory {
        self.category
    }
}

impl fmt::Display for CovariateDeclaration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.key, self.category)
    }
}

/// Covariate context for baseline selection.
///
/// Bundles the declarations (what covariates exist) with the resolved
/// profile (what values they have at the current point in time).
#[derive(Debug, Clone)]
// mavai-ref: JVI-GYHECWN — do not remove (resolves in mavai-orchestrator)
pub struct CovariateContext {
    declarations: Vec<CovariateDeclaration>,
    profile: CovariateProfile,
}

impl CovariateContext {
    /// Creates a covariate context from a service contract.
    ///
    /// Extracts declarations and resolves the current profile. Returns
    /// `None` if the service contract declares no covariates.
    ///
    /// Generic over the concrete contract type: the fused [`ServiceContract`]
    /// trait carries associated types and so is not object-safe, but covariate
    /// selection only needs the metadata methods.
    #[must_use]
    pub fn from_contract<C: ServiceContract>(contract: &C) -> Option<Self> {
        let declarations = contract.covariates();
        if declarations.is_empty() {
            return None;
        }
        let profile = contract.resolve_covariates();
        Some(Self {
            declarations,
            profile,
        })
    }

    pub(crate) fn with_contract_assessment<C: ServiceContract>(mut self, contract: &C) -> Self {
        if let Some(value) = contract
            .resolve_covariates()
            .get(crate::spec::ASSESSMENT_KEY)
        {
            if let Some(current) = self.profile.get(crate::spec::ASSESSMENT_KEY) {
                assert_eq!(current, value, "cannot override the assessment fingerprint");
            } else {
                self.profile = self
                    .profile
                    .extended(&[(crate::spec::ASSESSMENT_KEY.into(), value.into())]);
                self.declarations.push(CovariateDeclaration::new(
                    crate::spec::ASSESSMENT_KEY,
                    CovariateCategory::Configuration,
                ));
            }
        }
        self
    }

    /// The covariate declarations.
    #[must_use]
    pub fn declarations(&self) -> &[CovariateDeclaration] {
        &self.declarations
    }

    /// The resolved covariate profile.
    #[must_use]
    pub const fn profile(&self) -> &CovariateProfile {
        &self.profile
    }
}

/// Validates that covariate declarations have unique keys.
///
/// # Panics
///
/// Panics if two or more declarations share the same key.
pub fn validate_covariates(covariates: &[CovariateDeclaration]) {
    let mut seen = std::collections::HashSet::new();
    for cov in covariates {
        assert!(
            seen.insert(cov.key()),
            "duplicate covariate key '{}': each covariate must have a unique name within a service contract",
            cov.key()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::criteria::Criterion;

    /// Judges its responses, and reads every input but "unreadable" to a judge.
    struct Judged {
        judged: bool,
    }

    impl ServiceContract for Judged {
        type Input = String;
        type Output = String;

        fn id(&self) -> &'static str {
            "judged"
        }

        fn invoke(&self, input: &String, _cost: &mut Cost) -> Result<String, InvokeError> {
            Ok(input.clone())
        }

        fn judged_input(&self, input: &String) -> Option<String> {
            (input != "unreadable").then(|| input.clone())
        }

        fn criteria(&self) -> Criteria<String> {
            let build = Criterion::meeting().pass_rate(0.9).name("safe");
            Criteria::of([if self.judged {
                build
                    .judged_by(
                        crate::judging::ScriptedJudge::named("safe-advice")
                            .answering(|_| crate::judging::Judgement::pass()),
                    )
                    .build()
            } else {
                build.satisfies("holds", |_: &String| Ok(())).build()
            }])
        }
    }

    fn inputs(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|&t| t.to_owned()).collect()
    }

    #[test]
    fn a_judge_covariate_is_a_hard_gate_keyed_by_the_judge() {
        let declaration = CovariateDeclaration::judge("safe-advice");
        assert_eq!(declaration.key(), "judge:safe-advice");
        assert!(declaration.category().is_hard_gate());
    }

    #[test]
    #[should_panic(
        expected = "criterion 'safe' names judge 'safe-advice', but the contract \
                               does not say how input 2 of 3 reads to a judge"
    )]
    fn a_judged_contract_is_refused_when_an_input_has_no_judged_reading() {
        let contract = Judged { judged: true };
        require_judged_input(
            &contract,
            &contract.criteria(),
            &inputs(&["a", "unreadable", "c"]),
        );
    }

    #[test]
    fn a_contract_is_let_through_when_every_input_reads_or_no_judge_is_named() {
        let judged = Judged { judged: true };
        require_judged_input(&judged, &judged.criteria(), &inputs(&["a", "b"]));
        let plain = Judged { judged: false };
        require_judged_input(&plain, &plain.criteria(), &inputs(&["unreadable"]));
    }

    /// A single always-pass criterion for fixtures that exercise the trait's
    /// metadata/identity surface rather than response judging.
    fn trivial_criteria() -> Criteria<String> {
        Criteria::of([Criterion::meeting()
            .pass_rate(0.5)
            .name("response received")
            .satisfies("response received", |_: &String| Ok(()))
            .build()])
    }

    struct TestServiceContract;

    impl ServiceContract for TestServiceContract {
        type Input = String;
        type Output = String;

        fn id(&self) -> &'static str {
            "test.use-case"
        }

        fn description(&self) -> &'static str {
            "A test service contract"
        }

        fn warmup(&self) -> u32 {
            5
        }

        fn invoke(&self, input: &String, _cost: &mut Cost) -> Result<String, InvokeError> {
            Ok(input.clone())
        }

        fn criteria(&self) -> Criteria<String> {
            trivial_criteria()
        }
    }

    #[test]
    fn service_contract_provides_identity() {
        let uc = TestServiceContract;
        assert_eq!(uc.id(), "test.use-case");
        assert_eq!(uc.description(), "A test service contract");
        assert_eq!(uc.warmup(), 5);
    }

    #[test]
    fn default_warmup_is_zero() {
        struct Minimal;
        impl ServiceContract for Minimal {
            type Input = String;
            type Output = String;

            fn id(&self) -> &'static str {
                "minimal"
            }

            fn invoke(&self, input: &String, _cost: &mut Cost) -> Result<String, InvokeError> {
                Ok(input.clone())
            }

            fn criteria(&self) -> Criteria<String> {
                trivial_criteria()
            }
        }
        assert_eq!(Minimal.warmup(), 0);
        assert_eq!(Minimal.description(), "");
        assert_eq!(Minimal.covariates().len(), 0);
        assert!(Minimal.latency().is_none());
    }

    #[test]
    fn latency_criterion_is_optional_and_overridable() {
        use crate::latency::{LatencyCriterion, Percentile};
        use std::time::Duration;

        struct WithLatency;
        impl ServiceContract for WithLatency {
            type Input = String;
            type Output = String;

            fn id(&self) -> &'static str {
                "with-latency"
            }
            fn invoke(&self, input: &String, _cost: &mut Cost) -> Result<String, InvokeError> {
                Ok(input.clone())
            }
            fn criteria(&self) -> Criteria<String> {
                trivial_criteria()
            }
            fn latency(&self) -> Option<LatencyCriterion> {
                Some(
                    LatencyCriterion::meeting()
                        .at_most(Percentile::P95, Duration::from_millis(500))
                        .at_most(Percentile::P99, Duration::from_millis(1500)),
                )
            }
        }

        // The default leaves a contract with no latency commitment.
        assert!(TestServiceContract.latency().is_none());

        let latency = WithLatency.latency().expect("latency criterion declared");
        assert_eq!(
            latency.thresholds().get(Percentile::P95),
            Some(Duration::from_millis(500))
        );
        assert_eq!(
            latency.thresholds().get(Percentile::P99),
            Some(Duration::from_millis(1500))
        );
    }

    #[test]
    fn factor_value_display() {
        assert_eq!(FactorValue::String("gpt-4o".into()).to_string(), "gpt-4o");
        assert_eq!(FactorValue::Float(0.7).to_string(), "0.7");
        assert_eq!(FactorValue::Int(42).to_string(), "42");
        assert_eq!(FactorValue::Bool(true).to_string(), "true");
    }

    #[test]
    fn factor_error_display() {
        let err = FactorError::new("temperature", "must be between 0 and 1");
        assert_eq!(
            err.to_string(),
            "factor 'temperature': must be between 0 and 1"
        );
    }

    struct ConfigurableServiceContract {
        model: String,
    }

    impl ServiceContract for ConfigurableServiceContract {
        type Input = String;
        type Output = String;

        fn id(&self) -> &'static str {
            "configurable"
        }

        fn invoke(&self, input: &String, _cost: &mut Cost) -> Result<String, InvokeError> {
            Ok(input.clone())
        }

        fn criteria(&self) -> Criteria<String> {
            trivial_criteria()
        }
    }

    impl Configurable for ConfigurableServiceContract {
        fn get_factor(&self, name: &str) -> Option<FactorValue> {
            match name {
                "model" => Some(FactorValue::String(self.model.clone())),
                _ => None,
            }
        }

        fn set_factor(&mut self, name: &str, value: FactorValue) -> Result<(), FactorError> {
            match name {
                "model" => {
                    if let FactorValue::String(s) = value {
                        self.model = s;
                        Ok(())
                    } else {
                        Err(FactorError::new("model", "expected string"))
                    }
                }
                _ => Err(FactorError::new(name, "unknown factor")),
            }
        }

        fn factor_names(&self) -> Vec<&str> {
            vec!["model"]
        }
    }

    #[test]
    fn configurable_get_and_set() {
        let mut uc = ConfigurableServiceContract {
            model: "gpt-4o".into(),
        };
        assert_eq!(
            uc.get_factor("model"),
            Some(FactorValue::String("gpt-4o".into()))
        );

        uc.set_factor("model", FactorValue::String("claude-sonnet".into()))
            .unwrap();
        assert_eq!(
            uc.get_factor("model"),
            Some(FactorValue::String("claude-sonnet".into()))
        );
    }

    #[test]
    fn configurable_rejects_unknown_factor() {
        let mut uc = ConfigurableServiceContract {
            model: "gpt-4o".into(),
        };
        let result = uc.set_factor("unknown", FactorValue::String("x".into()));
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().factor(), "unknown");
    }

    #[test]
    fn covariate_declaration() {
        let cov = CovariateDeclaration::new("llm_model", CovariateCategory::ExternalDependency);
        assert_eq!(cov.key(), "llm_model");
        assert_eq!(cov.category(), CovariateCategory::ExternalDependency);
    }

    #[test]
    fn built_in_covariate_helpers() {
        let dow = CovariateDeclaration::day_of_week();
        assert_eq!(dow.key(), "day-of-week");
        assert_eq!(dow.category(), CovariateCategory::Temporal);

        let tod = CovariateDeclaration::time_of_day();
        assert_eq!(tod.key(), "time-of-day");
        assert_eq!(tod.category(), CovariateCategory::Temporal);

        let reg = CovariateDeclaration::region();
        assert_eq!(reg.key(), "region");
        assert_eq!(reg.category(), CovariateCategory::Infrastructure);

        let tz = CovariateDeclaration::timezone();
        assert_eq!(tz.key(), "timezone");
        assert_eq!(tz.category(), CovariateCategory::Infrastructure);
    }

    #[test]
    fn covariate_category_display() {
        assert_eq!(
            CovariateCategory::Configuration.to_string(),
            "Configuration"
        );
        assert_eq!(CovariateCategory::Temporal.to_string(), "Temporal");
        assert_eq!(
            CovariateCategory::Infrastructure.to_string(),
            "Infrastructure"
        );
        assert_eq!(CovariateCategory::Operational.to_string(), "Operational");
        assert_eq!(
            CovariateCategory::ExternalDependency.to_string(),
            "ExternalDependency"
        );
        assert_eq!(CovariateCategory::DataState.to_string(), "DataState");
    }

    #[test]
    fn covariate_declaration_display() {
        let cov = CovariateDeclaration::new("llm_model", CovariateCategory::ExternalDependency);
        assert_eq!(cov.to_string(), "llm_model (ExternalDependency)");
    }

    #[test]
    fn validate_covariates_accepts_unique_keys() {
        let covs = vec![
            CovariateDeclaration::day_of_week(),
            CovariateDeclaration::region(),
            CovariateDeclaration::new("llm_model", CovariateCategory::ExternalDependency),
        ];
        validate_covariates(&covs); // should not panic
    }

    #[test]
    fn validate_covariates_accepts_empty() {
        validate_covariates(&[]); // should not panic
    }

    #[test]
    #[should_panic(expected = "duplicate covariate key 'region'")]
    fn validate_covariates_rejects_duplicates() {
        let covs = vec![
            CovariateDeclaration::region(),
            CovariateDeclaration::new("region", CovariateCategory::Operational),
        ];
        validate_covariates(&covs);
    }

    #[test]
    fn service_contract_with_covariates() {
        struct WithCovariates;
        impl ServiceContract for WithCovariates {
            type Input = String;
            type Output = String;

            fn id(&self) -> &'static str {
                "with-covariates"
            }
            fn covariates(&self) -> Vec<CovariateDeclaration> {
                vec![
                    CovariateDeclaration::day_of_week(),
                    CovariateDeclaration::time_of_day(),
                    CovariateDeclaration::new("llm_model", CovariateCategory::ExternalDependency),
                ]
            }
            fn invoke(&self, input: &String, _cost: &mut Cost) -> Result<String, InvokeError> {
                Ok(input.clone())
            }
            fn criteria(&self) -> Criteria<String> {
                trivial_criteria()
            }
        }

        let uc = WithCovariates;
        let covs = uc.covariates();
        assert_eq!(covs.len(), 3);
        assert_eq!(covs[0].key(), "day-of-week");
        assert_eq!(covs[1].key(), "time-of-day");
        assert_eq!(covs[2].key(), "llm_model");
        validate_covariates(&covs);
    }

    #[test]
    fn configuration_is_hard_gate() {
        assert!(CovariateCategory::Configuration.is_hard_gate());
    }

    #[test]
    fn non_configuration_categories_are_not_hard_gates() {
        assert!(!CovariateCategory::Temporal.is_hard_gate());
        assert!(!CovariateCategory::Infrastructure.is_hard_gate());
        assert!(!CovariateCategory::Operational.is_hard_gate());
        assert!(!CovariateCategory::ExternalDependency.is_hard_gate());
        assert!(!CovariateCategory::DataState.is_hard_gate());
    }

    #[test]
    fn covariate_context_from_service_contract_with_covariates() {
        struct WithCovs;
        impl ServiceContract for WithCovs {
            type Input = String;
            type Output = String;

            fn id(&self) -> &'static str {
                "ctx-test"
            }
            fn covariates(&self) -> Vec<CovariateDeclaration> {
                vec![CovariateDeclaration::region()]
            }
            fn resolve_covariates(&self) -> CovariateProfile {
                CovariateProfile::builder().put("region", "EU").build()
            }
            fn invoke(&self, input: &String, _cost: &mut Cost) -> Result<String, InvokeError> {
                Ok(input.clone())
            }
            fn criteria(&self) -> Criteria<String> {
                trivial_criteria()
            }
        }

        let ctx = CovariateContext::from_contract(&WithCovs).unwrap();
        assert_eq!(ctx.declarations().len(), 1);
        assert_eq!(ctx.profile().get("region"), Some("EU"));
    }

    #[test]
    fn covariate_context_none_for_no_covariates() {
        assert!(CovariateContext::from_contract(&TestServiceContract).is_none());
    }
}
