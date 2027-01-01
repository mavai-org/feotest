//! Criterion decomposition: a contract's functional dimension partitioned
//! into named criteria, each judged independently on every sample.
//!
//! A criterion is the unit of judgement. Each carries its own target and its
//! own checks, and every criterion is evaluated on every sample — no
//! short-circuit across criteria — so the run yields a pass rate per criterion
//! rather than one aggregate figure. Within a criterion every check is
//! evaluated too, in declaration order, and each failure is recorded.
//!
//! A check is a postcondition on the response ([`CriterionBuild::satisfies`]),
//! a check that also sees the input ([`CriterionBuild::satisfies_per_input`]),
//! or a judge ([`CriterionBuild::judged_by`], [`CriterionBuild::judged`]). A
//! criterion's per-sample outcome ([`CriterionOutcome`]) is a pass, a fail
//! carrying its violations, or undecided: no check failed but a judge gave no
//! verdict. A judge is not asked once the trial has failed. A failed
//! transform is a fail.
//!
//! ```
//! use feotest::criteria::{Criteria, Criterion};
//! use feotest::model::ContractViolation;
//!
//! let criteria = Criteria::<String>::of([
//!     Criterion::meeting().pass_rate(0.99)
//!         .name("non-empty")
//!         .satisfies("response not empty", |r: &String| {
//!             if r.is_empty() {
//!                 Err(ContractViolation::new("empty", "no content"))
//!             } else {
//!                 Ok(())
//!             }
//!         })
//!         .build(),
//! ]);
//!
//! let results = criteria.evaluate(&"hello".to_string(), None);
//! assert!(results[0].passed());
//! ```

mod builder;
mod checks;
pub(crate) mod choice_evidence;
mod counts;
mod criterion;
pub(crate) mod evidence;
#[cfg(feature = "declarative-json")]
pub mod json;
#[cfg(feature = "declarative-json")]
mod json_selection;
mod judged;
mod policy;
mod result;
mod view;
pub use policy::{CheckPolicy, OptionalSlack, Percentage};
pub use view::SharedView;

pub use builder::{
    Constrained, CriterionBuild, EmpiricalCriterion, MatchingBuild, NormativeCriterion, Open,
    TransformingBuild,
};
pub use counts::{
    CriteriaCounts, CriterionCounts, JudgeCounts, JudgeError, JudgeFailedTrial, TrialPosition,
};
pub use criterion::{Criterion, CriterionTarget, Sample};
pub use judged::{InputCheck, JudgedPart, Judging, RubricSource};
pub use result::{CriterionOutcome, CriterionSampleResult, JudgeCheck, JudgeCheckOutcome};

use std::collections::HashSet;
use std::sync::Arc;

use crate::controls::TokenLedger;
use crate::judging::{Judge, JudgeDefect};
use crate::model::{ContractViolation, Undelivered};

/// The criteria of a contract: a non-empty, name-unique set of criteria
/// evaluated independently on every sample.
pub struct Criteria<O> {
    criteria: Vec<Criterion<O>>,
    opportunistic_empirical: bool,
}

impl<O: 'static> Criteria<O> {
    /// Assembles the criteria of a contract.
    ///
    /// # Panics
    ///
    /// Panics if there are no criteria, or if two share a name.
    #[must_use]
    pub fn of<const K: usize>(criteria: [Criterion<O>; K]) -> Self {
        assert!(K > 0, "a contract requires at least one criterion");
        let mut seen = HashSet::with_capacity(K);
        for criterion in &criteria {
            assert!(
                seen.insert(criterion.name()),
                "duplicate criterion name '{}': criteria must be uniquely named",
                criterion.name()
            );
        }
        Self {
            criteria: criteria.into(),
            opportunistic_empirical: false,
        }
    }

    /// In test mode admit empirical criteria only when matching measurements exist.
    #[must_use]
    pub const fn with_opportunistic_empirical(mut self) -> Self {
        self.opportunistic_empirical = true;
        self
    }

    pub(crate) const fn is_empirical_opportunistic(&self) -> bool {
        self.opportunistic_empirical
    }

    pub(crate) fn admit_empirical(
        &mut self,
        measured: impl Fn(&str) -> bool,
        warnings: &mut Vec<crate::model::Warning>,
    ) {
        if self.opportunistic_empirical {
            self.criteria.retain(|c| {
                if matches!(c.target(), CriterionTarget::EmpiricalRate) && !measured(c.name()) {
                    warnings.push(crate::model::Warning::new("EMPIRICAL_CRITERION_SKIPPED",
                        format!("Skipped {}: measure this contract and input corpus before testing this criterion.", c.name())));
                    return false;
                }
                true
            });
            assert!(
                !self.criteria.is_empty(),
                "no admissible test criterion: measure a matching baseline first"
            );
        }
    }

    pub(crate) fn contract_ref_of(&self, name: &str) -> Option<&str> {
        self.criteria
            .iter()
            .find(|c| c.name() == name)?
            .contract_ref
            .as_deref()
    }

    /// Evaluates every criterion against one sample's output and the optional
    /// per-sample expected value, independently, yielding one result per
    /// criterion in declaration order. Postcondition criteria ignore
    /// `expected`; a reference-matching criterion routes it through its matcher.
    ///
    /// # Panics
    ///
    /// Panics if a reference-matching criterion is present and `expected` is
    /// `None`, or if a criterion has a check that reads the input (see
    /// [`Criterion::evaluate`]); [`evaluate_sample`](Self::evaluate_sample)
    /// evaluates those.
    #[must_use]
    pub fn evaluate(&self, output: &O, expected: Option<&O>) -> Vec<CriterionSampleResult> {
        let mut tokens = TokenLedger::new();
        let mut reach = criterion::Reach {
            views: view::Cache::new(),
            input: None,
            judged_input: None,
            tokens: &mut tokens,
        };
        self.criteria
            .iter()
            .map(|criterion| {
                criterion
                    .with_reach(output, expected, &mut reach)
                    .expect("a response-only criterion asks no judge")
            })
            .collect()
    }

    /// Evaluates every criterion on one sample, independently, yielding one
    /// result per criterion in declaration order. Judges record the tokens
    /// they spend in `tokens`.
    ///
    /// # Errors
    ///
    /// Returns the [`JudgeDefect`] of a judge that cannot be used as configured;
    /// the run stops.
    ///
    /// # Panics
    ///
    /// As [`Criterion::evaluate_sample`].
    pub fn evaluate_sample(
        &self,
        sample: &Sample<'_, O>,
        tokens: &mut TokenLedger,
    ) -> Result<Vec<CriterionSampleResult>, JudgeDefect> {
        let mut reach = sample.reach(tokens);
        self.criteria
            .iter()
            .map(|criterion| {
                criterion.with_reach(sample.output(), sample.expected_value(), &mut reach)
            })
            .collect()
    }

    /// Every criterion's result on a sample whose service delivered
    /// nothing usable: a failure keyed by the delivery cause, with no judge
    /// asked.
    pub(crate) fn undelivered(
        &self,
        undelivered: &Undelivered,
        input: &dyn std::any::Any,
    ) -> Vec<CriterionSampleResult> {
        let violation = ContractViolation::new(
            format!("undelivered: {}", undelivered.cause_label()),
            undelivered.message(),
        );
        self.criteria
            .iter()
            .map(|criterion| {
                let skipped = criterion
                    .judges()
                    .iter()
                    .zip(&criterion.judge_policies)
                    .filter(|(_, (_, p))| p.applies(Some(input)))
                    .map(|(judge, (index, p))| {
                        let mut row = checks::skipped(judge.as_ref());
                        row.check_index = *index;
                        row.identity = p.identity(judge.name().into());
                        row
                    })
                    .collect();
                let mut result = CriterionSampleResult::of(
                    criterion.name().to_owned(),
                    vec![violation.clone()],
                    skipped,
                );
                result.delivery_cause = Some(undelivered.cause_label());
                result.slack.clone_from(&criterion.slack);
                for (identity, policy) in &criterion.deterministic {
                    if policy.applies(Some(input)) {
                        result.check_states.push((
                            policy.sample_identity(identity.name.clone(), Some(input)),
                            evidence::CheckState::Skipped,
                        ));
                    }
                }
                result
            })
            .collect()
    }

    /// Resolve every declared slot before sampling. A conditionally present
    /// judge needs independent assessment proof for its applicability.
    #[must_use]
    pub fn judge_bindings<I: 'static>(
        &self,
        inputs: &[I],
        assessment_proven: bool,
    ) -> crate::spec::JudgeBindings {
        use crate::spec::{JudgeBindings, JudgeSite};
        let mut sites = Vec::new();
        let mut instruments = std::collections::BTreeMap::new();
        for criterion in &self.criteria {
            for (judge, (slot, policy)) in criterion.judges().iter().zip(&criterion.judge_policies)
            {
                if instruments
                    .insert(judge.name(), judge.fingerprint())
                    .is_some_and(|old| old != judge.fingerprint())
                {
                    return JudgeBindings::descriptive("heterogeneous-site");
                }
                let count = inputs
                    .iter()
                    .filter(|input| policy.applies(Some(*input)))
                    .count();
                if count == 0 {
                    return JudgeBindings::descriptive("unresolved-declaration");
                }
                if count != inputs.len() && !assessment_proven {
                    return JudgeBindings::descriptive("unproved-applicability");
                }
                sites.push(JudgeSite {
                    criterion: criterion.name().into(),
                    slot: *slot,
                    optional: policy.optional,
                    judge: judge.name().into(),
                    fingerprint: judge.fingerprint().into(),
                });
            }
        }
        JudgeBindings::declared(sites)
    }

    /// The first criterion that names a judge, with the name of the first
    /// judge it names.
    #[must_use]
    pub fn first_judged(&self) -> Option<(&str, &str)> {
        self.criteria
            .iter()
            .find_map(|c| c.judges().first().map(|judge| (c.name(), judge.name())))
    }

    /// Every judge the criteria name, once each, in order of first naming.
    #[must_use]
    pub fn judges(&self) -> Vec<Arc<dyn Judge>> {
        let mut judges: Vec<Arc<dyn Judge>> = Vec::new();
        for judge in self.criteria.iter().flat_map(Criterion::judges) {
            if !judges.iter().any(|known| Arc::ptr_eq(known, judge)) {
                judges.push(Arc::clone(judge));
            }
        }
        judges
    }

    /// The number of criteria.
    #[must_use]
    pub fn len(&self) -> usize {
        self.criteria.len()
    }

    /// Always `false` — a `Criteria` is non-empty by construction.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.criteria.is_empty()
    }

    /// The criteria names, in declaration order.
    #[must_use]
    pub fn names(&self) -> Vec<&str> {
        self.criteria.iter().map(Criterion::name).collect()
    }

    /// Each criterion's name paired with the target it is judged against, in
    /// declaration order. The verdict layer uses these to resolve a per-
    /// criterion threshold.
    #[must_use]
    pub fn targets(&self) -> Vec<(&str, &CriterionTarget)> {
        self.criteria
            .iter()
            .map(|c| (c.name(), c.target()))
            .collect()
    }

    /// The judges of the criterion named `name`, in declaration order;
    /// empty for a name no criterion carries.
    pub(crate) fn judges_of(&self, name: &str) -> &[Arc<dyn Judge>] {
        self.criteria
            .iter()
            .find(|c| c.name() == name)
            .map_or(&[], Criterion::judges)
    }

    /// The absolute degraded rate the empirical criterion names for power calculations.
    #[must_use]
    pub fn design_alternative_of(&self, name: &str) -> Option<f64> {
        self.criteria
            .iter()
            .find(|c| c.name() == name)
            .and_then(|c| c.design_alternative_rate)
    }

    pub(crate) fn origin_of(&self, name: &str) -> Option<crate::model::ThresholdOrigin> {
        self.criteria
            .iter()
            .find(|c| c.name() == name)
            .and_then(|c| c.origin)
    }

    /// The confidence level a criterion declared for its own decision, if
    /// any; `None` for a criterion that takes the test's confidence (or a
    /// name no criterion carries).
    #[must_use]
    pub fn confidence_of(&self, name: &str) -> Option<f64> {
        self.criteria
            .iter()
            .find(|c| c.name() == name)
            .and_then(Criterion::confidence)
    }
}

impl<O> std::fmt::Debug for Criteria<O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Criteria")
            .field("criteria", &self.criteria)
            .field("opportunistic_empirical", &self.opportunistic_empirical)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ContractViolation;

    #[allow(
        clippy::unnecessary_wraps,
        reason = "must match the satisfies postcondition signature Fn(&O) -> Outcome"
    )]
    fn passes(_: &String) -> crate::model::Outcome {
        Ok(())
    }

    fn fails(check: &'static str) -> impl Fn(&String) -> crate::model::Outcome {
        move |_: &String| Err(ContractViolation::new(check, "forced failure"))
    }

    #[test]
    #[should_panic(expected = "no admissible test criterion: measure a matching baseline first")]
    fn a_declarative_test_requires_at_least_one_admissible_criterion() {
        let mut criteria = Criteria::<String>::of([Criterion::empirical()
            .pass_rate()
            .name("unmeasured")
            .satisfies("present", passes)
            .build()])
        .with_opportunistic_empirical();
        criteria.admit_empirical(|_| false, &mut Vec::new());
    }

    #[test]
    fn evaluates_every_criterion_without_short_circuit() {
        // The first criterion fails; the second must still be evaluated.
        let criteria = Criteria::<String>::of([
            Criterion::meeting()
                .pass_rate(0.9)
                .name("first")
                .satisfies("a", fails("a"))
                .build(),
            Criterion::meeting()
                .pass_rate(0.9)
                .name("second")
                .satisfies("b", passes)
                .build(),
        ]);

        let results = criteria.evaluate(&"x".to_string(), None);

        assert_eq!(results.len(), 2);
        assert_eq!(results[0].criterion(), "first");
        assert!(!results[0].passed());
        assert_eq!(results[1].criterion(), "second");
        assert!(results[1].passed());
    }

    #[test]
    fn failing_postcondition_yields_fail_with_reason() {
        let criteria = Criteria::<String>::of([Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .satisfies("not-empty", fails("not-empty"))
            .build()]);

        let results = criteria.evaluate(&"x".to_string(), None);

        assert_eq!(results[0].outcome(), CriterionOutcome::Fail);
        assert_eq!(results[0].reason().unwrap().check(), "not-empty");
    }

    #[test]
    fn multiple_satisfies_all_must_pass() {
        // A criterion with several postconditions passes only if every clause
        // passes; a later-clause failure surfaces as that clause's reason.
        let criteria = Criteria::<String>::of([Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .satisfies("first", passes)
            .satisfies("second", passes)
            .satisfies("third", passes)
            .build()]);
        assert!(criteria.evaluate(&"x".to_string(), None)[0].passed());

        let with_late_failure = Criteria::<String>::of([Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .satisfies("first", passes)
            .satisfies("second", passes)
            .satisfies("third", fails("third"))
            .build()]);
        let results = with_late_failure.evaluate(&"x".to_string(), None);
        assert!(!results[0].passed());
        assert_eq!(results[0].reason().unwrap().check(), "third");
    }

    #[test]
    fn clean_pass_carries_no_reason() {
        let criteria = Criteria::<String>::of([Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .satisfies("ok", passes)
            .build()]);

        let results = criteria.evaluate(&"x".to_string(), None);

        assert_eq!(results[0].outcome(), CriterionOutcome::Pass);
        assert!(results[0].reason().is_none());
    }

    #[test]
    fn first_failing_postcondition_within_a_criterion_wins() {
        let criteria = Criteria::<String>::of([Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .satisfies("first", fails("first"))
            .satisfies("second", fails("second"))
            .build()]);

        let results = criteria.evaluate(&"x".to_string(), None);

        assert_eq!(results[0].reason().unwrap().check(), "first");
    }

    #[test]
    fn failed_transform_is_a_fail_not_a_third_state() {
        // The transform cannot parse the output, so the criterion fails for
        // that sample (counted), carrying the transform's reason — never a
        // panic or an inconclusive per-sample state.
        let criteria = Criteria::<String>::of([Criterion::empirical()
            .pass_rate()
            .transforming(|s: &String| {
                s.parse::<u32>()
                    .map_err(|_| ContractViolation::new("transform", "not an integer"))
            })
            .name("parses")
            .satisfies("positive", |n: &u32| {
                if *n > 0 {
                    Ok(())
                } else {
                    Err(ContractViolation::new("non-positive", "zero"))
                }
            })
            .build()]);

        let failed = criteria.evaluate(&"not-a-number".to_string(), None);
        assert_eq!(failed[0].outcome(), CriterionOutcome::Fail);
        assert_eq!(failed[0].reason().unwrap().check(), "transform");

        let passed = criteria.evaluate(&"42".to_string(), None);
        assert!(passed[0].passed());
    }

    #[test]
    fn transformed_postcondition_judges_the_transformed_value() {
        let criteria = Criteria::<String>::of([Criterion::empirical()
            .pass_rate()
            .transforming(|s: &String| {
                s.parse::<u32>()
                    .map_err(|_| ContractViolation::new("transform", "not an integer"))
            })
            .name("parses")
            .satisfies("positive", |n: &u32| {
                if *n > 0 {
                    Ok(())
                } else {
                    Err(ContractViolation::new("non-positive", "zero"))
                }
            })
            .build()]);

        let results = criteria.evaluate(&"0".to_string(), None);
        assert_eq!(results[0].reason().unwrap().check(), "non-positive");
    }

    #[test]
    fn targets_and_postcondition_names_are_recorded() {
        let normative = Criterion::meeting()
            .pass_rate(0.99)
            .name("n")
            .satisfies("p", passes)
            .build();
        assert_eq!(normative.target(), &CriterionTarget::NormativeRate(0.99));
        assert_eq!(normative.postconditions(), ["p"]);

        let empirical = Criterion::<String>::empirical()
            .pass_rate()
            .name("e")
            .satisfies("p", passes)
            .build();
        assert_eq!(empirical.target(), &CriterionTarget::EmpiricalRate);

        let zero = Criterion::<String>::meeting()
            .zero_failures()
            .name("z")
            .satisfies("p", passes)
            .build();
        assert_eq!(zero.target(), &CriterionTarget::ZeroFailures);
    }

    #[test]
    #[should_panic(expected = "duplicate criterion name 'dup'")]
    fn rejects_duplicate_criterion_names() {
        let _ = Criteria::<String>::of([
            Criterion::meeting()
                .pass_rate(0.9)
                .name("dup")
                .satisfies("a", passes)
                .build(),
            Criterion::meeting()
                .pass_rate(0.9)
                .name("dup")
                .satisfies("b", passes)
                .build(),
        ]);
    }

    #[test]
    #[should_panic(expected = "at least one criterion")]
    fn rejects_empty_criteria() {
        let _ = Criteria::<String>::of([]);
    }

    #[test]
    #[should_panic(expected = "requires a name")]
    fn build_requires_a_name() {
        let _ = Criterion::<String>::meeting()
            .pass_rate(0.9)
            .satisfies("a", passes)
            .build();
    }

    #[test]
    #[should_panic(expected = "pass rate must be in (0, 1)")]
    fn rejects_out_of_range_pass_rate() {
        let _ = Criterion::<String>::meeting().pass_rate(1.5);
    }

    #[test]
    fn equality_match_passes_when_output_equals_expected() {
        let criteria = Criteria::<String>::of([Criterion::meeting()
            .pass_rate(0.9)
            .name("matches-reference")
            .matching_equality()
            .build()]);

        let results = criteria.evaluate(&"bonjour".to_string(), Some(&"bonjour".to_string()));

        assert!(results[0].passed());
        assert!(results[0].reason().is_none());
    }

    #[test]
    fn equality_match_fails_with_stable_check_name_on_mismatch() {
        let criteria = Criteria::<String>::of([Criterion::meeting()
            .pass_rate(0.9)
            .name("matches-reference")
            .matching_equality()
            .build()]);

        let results = criteria.evaluate(&"hallo".to_string(), Some(&"bonjour".to_string()));

        assert_eq!(results[0].outcome(), CriterionOutcome::Fail);
        let reason = results[0].reason().unwrap();
        assert_eq!(reason.check(), "not-equal");
        // The reason carries the diff (expected vs got).
        assert!(reason.reason().contains("bonjour"));
        assert!(reason.reason().contains("hallo"));
    }

    #[test]
    fn custom_matcher_violation_name_and_message_reach_the_result() {
        let criteria = Criteria::<String>::of([Criterion::meeting()
            .pass_rate(0.9)
            .name("matches-reference")
            .matching(|expected: &String, actual: &String| {
                if expected.eq_ignore_ascii_case(actual) {
                    Ok(())
                } else {
                    Err(ContractViolation::new(
                        "case-insensitive-mismatch",
                        "differs beyond letter case",
                    ))
                }
            })
            .build()]);

        // Case-only difference passes the custom matcher.
        let passed = criteria.evaluate(&"BONJOUR".to_string(), Some(&"bonjour".to_string()));
        assert!(passed[0].passed());

        // A genuine difference fails, carrying the matcher's own name/message.
        let failed = criteria.evaluate(&"hallo".to_string(), Some(&"bonjour".to_string()));
        let reason = failed[0].reason().unwrap();
        assert_eq!(reason.check(), "case-insensitive-mismatch");
        assert_eq!(reason.reason(), "differs beyond letter case");
    }

    #[test]
    fn matching_and_satisfies_criteria_bundle_and_evaluate_independently() {
        // A reference-matching criterion is exclusive on its own criterion, but
        // bundles with an intrinsic-property criterion via Criteria::of. Both
        // are judged on the same sample, independently.
        let criteria = Criteria::<String>::of([
            Criterion::meeting()
                .pass_rate(0.99)
                .name("non-empty")
                .satisfies("not empty", |r: &String| {
                    if r.is_empty() {
                        Err(ContractViolation::new("empty", "blank"))
                    } else {
                        Ok(())
                    }
                })
                .build(),
            Criterion::meeting()
                .pass_rate(0.9)
                .name("matches-reference")
                .matching_equality()
                .build(),
        ]);

        // Non-empty but wrong: intrinsic passes, match fails.
        let results = criteria.evaluate(&"hallo".to_string(), Some(&"bonjour".to_string()));
        assert_eq!(results.len(), 2);
        assert!(results[0].passed(), "non-empty criterion passes");
        assert!(!results[1].passed(), "matching criterion fails");
        assert_eq!(results[1].reason().unwrap().check(), "not-equal");
    }

    #[test]
    #[should_panic(expected = "matches-reference")]
    fn matching_criterion_without_expected_value_is_a_defect() {
        let criteria = Criteria::<String>::of([Criterion::meeting()
            .pass_rate(0.9)
            .name("matches-reference")
            .matching_equality()
            .build()]);

        // No expected value for a reference-matching criterion is a defect.
        let _ = criteria.evaluate(&"bonjour".to_string(), None);
    }
}
