//! Builders for criteria.
//!
//! A criterion is authored by choosing a target origin
//! ([`Criterion::meeting`](crate::criteria::Criterion::meeting) for a normative
//! rate, [`Criterion::empirical`](crate::criteria::Criterion::empirical) for a
//! baseline-derived one), then a kind (`pass_rate` / `zero_failures`), then a
//! name, optionally a `transforming` step, and one or more `satisfies`
//! postconditions. The chain ends in `build()`, which collapses the criterion
//! into a type-erased [`Criterion`] ready to drop into
//! [`Criteria::of`](crate::criteria::Criteria::of).
//!
//! The `transforming` step changes the value the postconditions judge, so it
//! is type-state: postconditions added after it judge the transformed value,
//! and Rust enforces that ordering at compile time. Postcondition order among
//! themselves is preserved; everything else is set by independent calls.

use super::{CheckPolicy, OptionalSlack, policy::Identity};
use std::marker::PhantomData;
use std::sync::Arc;

use crate::criteria::checks::{
    Applicable, Check, Tally, require_rubric_use, run_checks, skip_judges,
};
use crate::criteria::criterion::{Criterion, CriterionTarget, Evaluate, Parts};
use crate::criteria::judged::{InputCheck, JudgedPart, Judging};
use crate::criteria::result::CriterionSampleResult;
use crate::judging::Judge;
use crate::model::{ContractViolation, Outcome};

/// A transform from the output `O` to a value `T` the postconditions judge.
type Transform<O, T> = Box<dyn Fn(&O) -> Result<T, ContractViolation> + Send + Sync>;

/// A matcher judging the actual output against the expected value:
/// `(expected, actual) -> Outcome`.
type Matcher<O> = Box<dyn Fn(&O, &O) -> Outcome + Send + Sync>;

impl<O: 'static> Criterion<O> {
    /// Begins a **normative** criterion — a target asserted from a document.
    #[must_use]
    pub const fn meeting() -> NormativeCriterion<O> {
        NormativeCriterion::new()
    }

    /// Begins an **empirical** criterion — a target derived from a baseline.
    #[must_use]
    pub const fn empirical() -> EmpiricalCriterion<O> {
        EmpiricalCriterion::new()
    }
}

/// Entry builder for a **normative** criterion — a target asserted from a
/// document. Returned by [`Criterion::meeting`](crate::criteria::Criterion::meeting).
pub struct NormativeCriterion<O> {
    marker: PhantomData<O>,
}

impl<O: 'static> NormativeCriterion<O> {
    pub(crate) const fn new() -> Self {
        Self {
            marker: PhantomData,
        }
    }

    /// A criterion that must meet an explicit pass rate.
    ///
    /// # Panics
    ///
    /// Panics if `rate` is not in the open interval `(0, 1)`.
    #[must_use]
    pub fn pass_rate(self, rate: f64) -> CriterionBuild<O> {
        assert!(
            rate > 0.0 && rate < 1.0,
            "pass rate must be in (0, 1), got {rate}"
        );
        CriterionBuild::new(CriterionTarget::NormativeRate(rate))
    }

    /// An observational criterion that must show zero failures.
    #[must_use]
    pub const fn zero_failures(self) -> CriterionBuild<O> {
        CriterionBuild::new(CriterionTarget::ZeroFailures)
    }
}

/// Entry builder for an **empirical** criterion — a target derived from a
/// measured baseline. Returned by
/// [`Criterion::empirical`](crate::criteria::Criterion::empirical).
pub struct EmpiricalCriterion<O> {
    marker: PhantomData<O>,
}

impl<O: 'static> EmpiricalCriterion<O> {
    pub(crate) const fn new() -> Self {
        Self {
            marker: PhantomData,
        }
    }

    /// A criterion whose pass-rate target is derived from a baseline.
    #[must_use]
    pub const fn pass_rate(self) -> CriterionBuild<O> {
        CriterionBuild::new(CriterionTarget::EmpiricalRate)
    }

    /// An observational criterion that must show zero failures.
    #[must_use]
    pub const fn zero_failures(self) -> CriterionBuild<O> {
        CriterionBuild::new(CriterionTarget::ZeroFailures)
    }
}

/// Builder-state marker: no `satisfies` postcondition yet, so the
/// reference-matching terminals (`matching` / `matching_equality`) are still
/// reachable. The initial state of every [`CriterionBuild`].
pub struct Open;

/// Builder-state marker: a `satisfies` postcondition is present.
///
/// The criterion now judges intrinsic properties of the output, and the
/// reference-matching terminals are no longer offered. A matching criterion is
/// terminal and exclusive; the type-state makes mixing the two a compile error.
pub struct Constrained;

/// Builder for a criterion whose postconditions judge the output `O` directly.
///
/// Add a name and `satisfies` postconditions, optionally switch to a
/// transformed value with `transforming`, then `build`. The checks are
/// evaluated in the order they are added, every one of them, except that a
/// judge is not asked once a check before it has failed the trial: the
/// order changes no verdict, only what is spent on judges. Before the first
/// `satisfies`, the criterion may instead be turned into a reference-matching
/// one with `matching` / `matching_equality`; these terminals are reachable
/// only in the [`Open`] state, so the two styles cannot be mixed on one
/// criterion (a compile error, not a runtime check).
// mavai-ref: JVI-BD4F1AB — do not remove (resolves in mavai-orchestrator)
pub struct CriterionBuild<O, S = Open> {
    slack: Option<OptionalSlack>,
    target: CriterionTarget,
    name: Option<String>,
    confidence: Option<f64>,
    postconditions: Vec<Check<O>>,
    _state: PhantomData<S>,
}

impl<O: 'static> CriterionBuild<O, Open> {
    const fn new(target: CriterionTarget) -> Self {
        Self {
            target,
            name: None,
            confidence: None,
            postconditions: Vec::new(),
            slack: None,
            _state: PhantomData,
        }
    }

    /// Judges the actual output against the per-sample expected value with a
    /// custom matcher. The matcher receives `(expected, actual)` and returns
    /// `Ok(())` on equivalence or `Err(ContractViolation)` on mismatch; the
    /// violation's check name flows into the failure distribution.
    ///
    /// Terminal and exclusive: a reference-matching criterion is purely an
    /// equivalence judgement, so it carries no `satisfies` / `transforming`
    /// clauses. The builder enforces this through its type-state — `matching`
    /// is offered only before any `satisfies`, and the returned
    /// [`MatchingBuild`] offers only `name` / `build` — so mixing the two
    /// styles is a compile error. Pair a match with an intrinsic check by
    /// bundling a separate criterion in
    /// [`Criteria::of`](crate::criteria::Criteria::of).
    #[must_use]
    pub fn matching(
        self,
        matcher: impl Fn(&O, &O) -> Outcome + Send + Sync + 'static,
    ) -> MatchingBuild<O> {
        MatchingBuild {
            target: self.target,
            name: self.name,
            confidence: self.confidence,
            matcher: Box::new(matcher),
        }
    }

    /// Shorthand for [`matching`](Self::matching) with an equality matcher.
    ///
    /// On mismatch the sample fails as
    /// `ContractViolation::new("not-equal", "expected … but got …")`.
    #[must_use]
    pub fn matching_equality(self) -> MatchingBuild<O>
    where
        O: PartialEq + std::fmt::Debug,
    {
        self.matching(|expected: &O, actual: &O| {
            if expected == actual {
                Ok(())
            } else {
                Err(ContractViolation::new(
                    "not-equal",
                    format!("expected {expected:?} but got {actual:?}"),
                ))
            }
        })
    }
}

impl<O: 'static, S> CriterionBuild<O, S> {
    /// Names the criterion. Required before `build`.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Sets the confidence level (`1 − alpha`) this criterion is decided at,
    /// overriding the test's for this criterion alone — as when a
    /// requirement and a baseline over the same postconditions are judged
    /// at different levels.
    ///
    /// # Panics
    ///
    /// Panics if `confidence` is not in the open interval `(0, 1)`.
    #[must_use]
    pub fn confidence(mut self, confidence: f64) -> Self {
        assert!(
            confidence > 0.0 && confidence < 1.0,
            "criterion confidence must be in (0, 1), got {confidence}"
        );
        self.confidence = Some(confidence);
        self
    }

    /// Set the allowance for optional deterministic checks on each input.
    #[must_use]
    pub fn optional_slack(mut self, slack: OptionalSlack) -> Self {
        self.slack = Some(slack);
        self
    }

    /// Add a deterministic check with its declaration identity and input scope.
    #[must_use]
    pub fn satisfies_scoped(
        self,
        name: impl Into<String>,
        policy: CheckPolicy,
        check: impl Fn(&O) -> Outcome + Send + Sync + 'static,
    ) -> CriterionBuild<O, Constrained> {
        self.constrained(Check::Scoped {
            name: name.into(),
            policy,
            check: Box::new(check),
        })
    }

    /// Check a shared transformation. Its first result, including a failure,
    /// is reused by every criterion evaluating this response.
    #[must_use]
    pub fn satisfies_view<V: 'static>(
        self,
        name: impl Into<String>,
        policy: CheckPolicy,
        view: super::SharedView<O, V>,
        predicate: impl Fn(&V) -> Outcome + Send + Sync + 'static,
    ) -> CriterionBuild<O, Constrained> {
        self.constrained(Check::View {
            name: name.into(),
            policy,
            check: super::view::check(view, predicate),
        })
    }

    /// Check a criterion-owned operand selected by the current input.
    ///
    /// # Panics
    /// Evaluating this check requires a sample with the contract input.
    #[must_use]
    pub fn satisfies_bound(
        self,
        name: impl Into<String>,
        policy: CheckPolicy,
        predicate: InputCheck<O>,
    ) -> CriterionBuild<O, Constrained> {
        self.constrained(Check::Bound {
            name: name.into(),
            policy,
            check: Box::new(move |output, reach| {
                Ok(predicate.observed(
                    reach.input.expect("bound check requires sample input"),
                    output,
                ))
            }),
        })
    }

    /// Check a shared view using an operand selected by the current input.
    ///
    /// # Panics
    /// Evaluating this check requires a sample with the contract input.
    #[must_use]
    pub fn satisfies_bound_view<V: 'static>(
        self,
        name: impl Into<String>,
        policy: CheckPolicy,
        view: super::SharedView<O, V>,
        predicate: InputCheck<V>,
    ) -> CriterionBuild<O, Constrained> {
        self.constrained(Check::Bound {
            name: name.into(),
            policy,
            check: Box::new(move |output, reach| {
                let value = view.value(output, &mut reach.views)?;
                Ok(predicate.observed(
                    reach.input.expect("bound check requires sample input"),
                    &value,
                ))
            }),
        })
    }

    /// Adds a named postcondition judging the output `O`.
    ///
    /// The first `satisfies` moves the builder into the [`Constrained`] state,
    /// past which the reference-matching terminals are no longer offered.
    #[must_use]
    pub fn satisfies(
        self,
        name: impl Into<String>,
        check: impl Fn(&O) -> Outcome + Send + Sync + 'static,
    ) -> CriterionBuild<O, Constrained> {
        self.constrained(Check::plain(name, check))
    }

    /// Adds a deterministic check that sees the input as well as the
    /// output, made by the contract with
    /// [`ServiceContract::per_input`](crate::service_contract::ServiceContract::per_input).
    #[must_use]
    pub fn satisfies_per_input(
        self,
        name: impl Into<String>,
        check: InputCheck<O>,
    ) -> CriterionBuild<O, Constrained> {
        self.constrained(Check::PerInput {
            name: name.into(),
            check,
        })
    }

    /// Asks `judge` about the whole response, which is text.
    ///
    /// The judge is sent the input as the contract's
    /// [`judged_input`](crate::service_contract::ServiceContract::judged_input)
    /// gives it and the response. It is not asked once a check before it has
    /// failed the trial; a trial it cannot decide is undecided.
    ///
    /// Declaration order is evaluation order: the checks of a criterion run
    /// in the order these calls are written, and a judge is asked on every
    /// trial that no check before it has failed. Write the checks that cost
    /// nothing before the judge, and it is asked, and paid for, only on the
    /// responses that passed them. The order never changes a verdict.
    #[must_use]
    pub fn judged_by(self, judge: Arc<dyn Judge>) -> CriterionBuild<O, Constrained>
    where
        O: AsRef<str>,
    {
        self.judged(Judging::by(judge).whole_response())
    }

    /// Asks a judge about a chosen part of the response, with a rubric, or
    /// both: see [`Judging`]. As with [`judged_by`](Self::judged_by),
    /// declaration order is evaluation order, and decides what the judge
    /// costs.
    #[must_use]
    pub fn judged(self, judging: JudgedPart<O>) -> CriterionBuild<O, Constrained> {
        self.constrained(Check::Judged(judging))
    }

    fn constrained(self, check: Check<O>) -> CriterionBuild<O, Constrained> {
        let mut postconditions = self.postconditions;
        postconditions.push(check);
        CriterionBuild {
            slack: self.slack,
            target: self.target,
            name: self.name,
            confidence: self.confidence,
            postconditions,
            _state: PhantomData,
        }
    }

    /// Switches the criterion to judge a transformed value `T`.
    ///
    /// The transform receives the output and returns the value the subsequent
    /// `satisfies` postconditions judge, or a [`ContractViolation`] if it
    /// cannot — a failed transform fails the whole criterion for that sample
    /// (counted in its denominator), it does not abort the run. Postconditions
    /// already added (on `O`) are retained and checked before the transform.
    #[must_use]
    pub fn transforming<T: 'static>(
        self,
        transform: impl Fn(&O) -> Result<T, ContractViolation> + Send + Sync + 'static,
    ) -> TransformingBuild<O, T> {
        TransformingBuild {
            slack: self.slack,
            target: self.target,
            name: self.name,
            confidence: self.confidence,
            pre: self.postconditions,
            transform: Box::new(transform),
            postconditions: Vec::new(),
        }
    }

    /// Collapses the chain into a type-erased [`Criterion`].
    ///
    /// # Panics
    ///
    /// Panics if no name was set (`name(..)`), and if a judge is given a
    /// rubric its instruction does not read, or none where it needs one.
    #[must_use]
    pub fn build(self) -> Criterion<O> {
        let name = require_name(self.name);
        require_rubric_use(&self.postconditions);
        let described = Described::of(&self.postconditions);
        let checks = self.postconditions;
        let report_name = name.clone();
        let declared_slack = self.slack.clone();
        let evaluate: Evaluate<O> = Box::new(move |output, _expected, reach| {
            let checks = Applicable::new(&checks, reach.input);
            let mut tally = Tally::new(declared_slack.clone(), checks.optional_count());
            run_checks(&report_name, &checks, output, reach, &mut tally)?;
            Ok(tally.into_result(&report_name))
        });
        Criterion::new(
            self.target,
            described.into_parts(name, self.confidence, self.slack, evaluate),
        )
    }
}

/// Builder for a criterion that transforms the output into `T` before judging.
/// Reached via [`CriterionBuild::transforming`].
pub struct TransformingBuild<O, T> {
    slack: Option<OptionalSlack>,
    target: CriterionTarget,
    name: Option<String>,
    confidence: Option<f64>,
    pre: Vec<Check<O>>,
    transform: Transform<O, T>,
    postconditions: Vec<Check<T>>,
}

impl<O: 'static, T: 'static> TransformingBuild<O, T> {
    /// Names the criterion. Required before `build`.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Sets the confidence level (`1 − alpha`) this criterion is decided at,
    /// overriding the test's for this criterion alone — as when a
    /// requirement and a baseline over the same postconditions are judged
    /// at different levels.
    ///
    /// # Panics
    ///
    /// Panics if `confidence` is not in the open interval `(0, 1)`.
    #[must_use]
    pub fn confidence(mut self, confidence: f64) -> Self {
        assert!(
            confidence > 0.0 && confidence < 1.0,
            "criterion confidence must be in (0, 1), got {confidence}"
        );
        self.confidence = Some(confidence);
        self
    }

    /// Adds a named postcondition judging the transformed value `T`.
    #[must_use]
    pub fn satisfies(
        mut self,
        name: impl Into<String>,
        check: impl Fn(&T) -> Outcome + Send + Sync + 'static,
    ) -> Self {
        self.postconditions.push(Check::plain(name, check));
        self
    }

    /// Adds a deterministic check that sees the input as well as the
    /// transformed value, made by the contract with
    /// [`ServiceContract::per_input`](crate::service_contract::ServiceContract::per_input).
    #[must_use]
    pub fn satisfies_per_input(mut self, name: impl Into<String>, check: InputCheck<T>) -> Self {
        self.postconditions.push(Check::PerInput {
            name: name.into(),
            check,
        });
        self
    }

    /// Check the transformed value using an explicit identity and input scope.
    #[must_use]
    pub fn satisfies_scoped(
        mut self,
        name: impl Into<String>,
        policy: CheckPolicy,
        check: impl Fn(&T) -> Outcome + Send + Sync + 'static,
    ) -> Self {
        self.postconditions.push(Check::Scoped {
            name: name.into(),
            policy,
            check: Box::new(check),
        });
        self
    }
    /// Asks the judge about the whole transformed value. See [`CriterionBuild::judged_by`].
    #[must_use]
    pub fn judged_by(self, judge: Arc<dyn Judge>) -> Self
    where
        T: AsRef<str>,
    {
        self.judged(Judging::by(judge).whole_response())
    }

    /// Asks a judge about a chosen part of the transformed value, with a
    /// rubric, or both: see [`Judging`].
    #[must_use]
    pub fn judged(mut self, judging: JudgedPart<T>) -> Self {
        self.postconditions.push(Check::Judged(judging));
        self
    }

    /// Collapses the chain into a type-erased [`Criterion`]; the transformed
    /// type `T` does not escape.
    ///
    /// # Panics
    ///
    /// Panics if no name was set (`name(..)`), and if a judge is given a
    /// rubric its instruction does not read, or none where it needs one.
    #[must_use]
    pub fn build(self) -> Criterion<O> {
        let name = require_name(self.name);
        require_rubric_use(&self.pre);
        require_rubric_use(&self.postconditions);
        let mut described = Described::of(&self.pre);
        described.extend(&self.postconditions);

        let pre_checks = self.pre;
        let post_checks = self.postconditions;
        let transform = self.transform;
        let report_name = name.clone();

        let declared_slack = self.slack.clone();
        let evaluate: Evaluate<O> = Box::new(move |output, _expected, reach| {
            let pre_checks = Applicable::new(&pre_checks, reach.input);
            let post_checks = Applicable::new(&post_checks, reach.input);
            let mut tally = Tally::new(
                declared_slack.clone(),
                pre_checks.optional_count() + post_checks.optional_count(),
            );
            run_checks(&report_name, &pre_checks, output, reach, &mut tally)?;
            match transform(output) {
                Err(violation) => {
                    tally.failed_transform = !tally.has_violations();
                    tally.violate(violation);
                    skip_judges(&post_checks, &mut tally);
                }
                Ok(value) => run_checks(&report_name, &post_checks, &value, reach, &mut tally)?,
            }
            Ok(tally.into_result(&report_name))
        });
        Criterion::new(
            self.target,
            described.into_parts(name, self.confidence, self.slack, evaluate),
        )
    }
}

/// Builder for a reference-matching criterion.
///
/// It judges the output against the per-sample expected value through a matcher,
/// rather than via free-form postconditions. Reached via
/// [`CriterionBuild::matching`] / [`CriterionBuild::matching_equality`] and
/// **terminal** — only `name` and `build` remain, so a matching criterion
/// cannot also carry `satisfies` / `transforming` clauses.
// mavai-ref: JVI-3P2SEQ4 — do not remove (resolves in mavai-orchestrator)
pub struct MatchingBuild<O> {
    target: CriterionTarget,
    name: Option<String>,
    confidence: Option<f64>,
    matcher: Matcher<O>,
}

impl<O: 'static> MatchingBuild<O> {
    /// Names the criterion. Required before `build`.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Sets the confidence level (`1 − alpha`) this criterion is decided at,
    /// overriding the test's for this criterion alone — as when a
    /// requirement and a baseline over the same postconditions are judged
    /// at different levels.
    ///
    /// # Panics
    ///
    /// Panics if `confidence` is not in the open interval `(0, 1)`.
    #[must_use]
    pub fn confidence(mut self, confidence: f64) -> Self {
        assert!(
            confidence > 0.0 && confidence < 1.0,
            "criterion confidence must be in (0, 1), got {confidence}"
        );
        self.confidence = Some(confidence);
        self
    }

    /// Collapses the chain into a type-erased [`Criterion`].
    ///
    /// # Panics
    ///
    /// Panics if no name was set (`name(..)`).
    #[must_use]
    pub fn build(self) -> Criterion<O> {
        let name = require_name(self.name);
        let post_names = vec![name.clone()];
        let matcher = self.matcher;
        let report_name = name.clone();
        let evaluate: Evaluate<O> = Box::new(move |output, expected, _reach| {
            let Some(expected) = expected else {
                panic!(
                    "criterion '{report_name}' is a reference-matching criterion but the contract supplied no expected value for this sample; override ServiceContract::expected or replace matching(..) with satisfies(..)"
                );
            };
            Ok(match matcher(expected, output) {
                Ok(()) => CriterionSampleResult::pass(&report_name),
                Err(violation) => CriterionSampleResult::fail(&report_name, violation),
            })
        });
        let parts = Parts {
            name,
            confidence: self.confidence,
            deterministic: post_names
                .iter()
                .map(|n: &String| (n.clone().into(), CheckPolicy::default()))
                .collect(),
            slack: None,
            postconditions: post_names,
            judges: Vec::new(),
            judge_policies: Vec::new(),
            reads_input: false,
            evaluate,
        };
        Criterion::new(self.target, parts)
    }
}

/// What a criterion's checks say about it: their names, its judges, and
/// whether any reads the input.
#[derive(Default)]
struct Described {
    deterministic: Vec<(Identity, CheckPolicy)>,
    names: Vec<String>,
    judges: Vec<Arc<dyn Judge>>,
    judge_policies: Vec<(usize, CheckPolicy)>,
    reads_input: bool,
}

impl Described {
    fn of<V>(checks: &[Check<V>]) -> Self {
        let mut described = Self::default();
        described.extend(checks);
        described
    }

    fn extend<V>(&mut self, checks: &[Check<V>]) {
        for check in checks {
            self.names.push(check.name());
            if check.judge().is_none() {
                let policy = check.policy();
                self.deterministic
                    .push((policy.identity(check.name()), policy));
            }
            if let Some(judge) = check.judge() {
                self.judges.push(judge.clone());
                self.judge_policies
                    .push((self.names.len() - 1, check.policy()));
            }
            self.reads_input |= check.reads_input();
        }
    }

    fn into_parts<O>(
        self,
        name: String,
        confidence: Option<f64>,
        slack: Option<OptionalSlack>,
        evaluate: Evaluate<O>,
    ) -> Parts<O> {
        Parts {
            name,
            confidence,
            postconditions: self.names,
            deterministic: self.deterministic,
            slack,
            judges: self.judges,
            judge_policies: self.judge_policies,
            reads_input: self.reads_input,
            evaluate,
        }
    }
}

fn require_name(name: Option<String>) -> String {
    name.unwrap_or_else(|| panic!("a criterion requires a name — call name(..)"))
}
