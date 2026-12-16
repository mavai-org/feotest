//! Judgement: each criterion's tally becomes a decision under its rule.
//!
//! A declared requirement is decided by `compliance/exact-binomial` under
//! verification and by `compliance/smoke-exact-binomial` under smoke, the
//! latter at its trials plus the samples not run, so that a run stopped
//! early is decided by what its plan settled; a baseline-derived criterion by
//! `regression/fisher`, its cutoff derived at the run's own size. The Wilson lower bound and the standard error are
//! descriptive context in both — they decide nothing. A zero-failures
//! criterion is observational and decided by no rule.

use crate::criteria::{CriteriaCounts, CriterionCounts, CriterionTarget};
use crate::model::ThresholdOrigin;
use crate::ptest::approach::{CriterionBaselineTally, SizingDesign};
use crate::statistics::decision::{
    evaluate_compliance, evaluate_regression, evaluate_smoke_compliance,
};
use crate::statistics::regression::{
    MDD_POWER, design_power, minimum_detectable_degradation, resolved_power,
};
use crate::statistics::rules::TestIntent;
use crate::statistics::types::ConfidenceLevel;
use crate::verdict::{CriterionRow, DesignDisclosure, StatisticalAnalysis, Verdict};

/// What judging one criterion needs beyond its tally.
#[derive(Debug, Clone, Copy)]
pub(super) struct CriterionContext<'a> {
    /// The criterion's name.
    pub(super) name: &'a str,
    /// Its target.
    pub(super) target: &'a CriterionTarget,
    /// The confidence its decision is taken at.
    pub(super) confidence: ConfidenceLevel,
    /// Its baseline tally, for a baseline-derived criterion.
    pub(super) baseline: Option<&'a CriterionBaselineTally>,
    /// The origin a declared requirement is recorded with.
    pub(super) normative_origin: ThresholdOrigin,
    /// The design the run was sized for, when it was sized.
    pub(super) design: Option<SizingDesign>,
    /// The test's intent, which selects a declared requirement's rule.
    pub(super) intent: TestIntent,
    /// The planned samples the run did not execute: zero unless it stopped
    /// early.
    pub(super) samples_not_run: u32,
}

/// Builds one criterion's verdict row. A zero-failures criterion is
/// observational — `Pass` iff it recorded no failures, `Inconclusive` with
/// no trials; any other criterion with no in-scope trials is
/// `Inconclusive`; otherwise its rule decides. A
/// baseline-derived criterion with no baseline tally — reachable only when
/// the run makes the functional dimension advisory — has no rule to decide
/// it and is `Inconclusive`.
///
/// Trials a judge left undecided are decided both ways: the rule is applied
/// with them counted as fails and as passes (for a baseline-derived
/// criterion, at the two extremes over the baseline's undecided trials and
/// the test's). If the two agree, that is the verdict; if not, the row is
/// `Inconclusive`, decided by judge failures. The row's analysis is the one
/// least favourable to the service.
pub(super) fn criterion_row(
    context: &CriterionContext<'_>,
    counts: &CriteriaCounts,
) -> CriterionRow {
    let tally = counts.get(context.name);
    let pass = tally.map_or(0, CriterionCounts::pass);
    let fail = tally.map_or(0, CriterionCounts::fail);
    let undecided = tally.map_or(0, CriterionCounts::undecided);
    let distribution: Vec<(String, u32)> = tally.map_or_else(Vec::new, |t| {
        t.failure_distribution()
            .iter()
            .map(|(check, count)| (check.clone(), *count))
            .collect()
    });
    let total = pass + fail + undecided;
    let row = |verdict: Verdict, analysis: Option<StatisticalAnalysis>, split: bool| {
        CriterionRow::new(
            context.name,
            pass,
            fail,
            distribution.clone(),
            analysis,
            verdict,
        )
        .with_undecided(undecided, split)
    };
    match context.target {
        CriterionTarget::ZeroFailures => {
            let (verdict, split) = both_ways(
                observational_verdict(pass, fail + undecided),
                observational_verdict(pass + undecided, fail),
            );
            row(verdict, None, split).observational()
        }
        _ if total == 0 => row(Verdict::Inconclusive, None, false),
        CriterionTarget::NormativeRate(rate) => {
            let (least, analysis) = judge_compliance(pass, total, *rate, context);
            let (most, _) = judge_compliance(pass + undecided, total, *rate, context);
            let (verdict, split) = both_ways(least, most);
            row(verdict, Some(analysis), split)
        }
        CriterionTarget::EmpiricalRate => {
            context.baseline.map_or_else(
                || row(Verdict::Inconclusive, None, false),
                |baseline| {
                    // Least favourable: the test's undecided trials count as
                    // fails, the baseline's as passes; most favourable, the
                    // reverse.
                    let strongest = CriterionBaselineTally {
                        successes: baseline.successes + baseline.undecided,
                        ..baseline.clone()
                    };
                    let (least, analysis) = judge_regression(pass, total, &strongest, context);
                    let (most, _) = judge_regression(pass + undecided, total, baseline, context);
                    let (verdict, split) = both_ways(least, most);
                    row(verdict, Some(analysis), split)
                },
            )
        }
    }
}

/// The both-ways rule: the verdict when the two counts agree, otherwise
/// `Inconclusive`, decided by judge failures (the `true`).
fn both_ways(undecided_as_fails: Verdict, undecided_as_passes: Verdict) -> (Verdict, bool) {
    if undecided_as_fails == undecided_as_passes {
        (undecided_as_fails, false)
    } else {
        (Verdict::Inconclusive, true)
    }
}

/// The observational verdict of Statistical Companion §1.4.5: PASS iff no
/// trial failed, FAIL on any failed trial, INCONCLUSIVE only with no trials.
const fn observational_verdict(pass: u32, fail: u32) -> Verdict {
    match (pass, fail) {
        (0, 0) => Verdict::Inconclusive,
        (_, 0) => Verdict::Pass,
        _ => Verdict::Fail,
    }
}

/// Decides a declared requirement by the rule the intent selects:
/// `compliance/exact-binomial` under verification,
/// `compliance/smoke-exact-binomial` under smoke.
fn judge_compliance(
    pass: u32,
    total: u32,
    requirement: f64,
    context: &CriterionContext<'_>,
) -> (Verdict, StatisticalAnalysis) {
    let alpha = context.confidence.alpha();
    let confidence = context.confidence.value();
    match context.intent {
        TestIntent::Verification => {
            let decision = evaluate_compliance(pass, total, requirement, alpha);
            let analysis =
                StatisticalAnalysis::compliance(&decision, confidence, context.normative_origin);
            (decision.verdict(), analysis)
        }
        TestIntent::Smoke => {
            let decision = evaluate_smoke_compliance(
                pass,
                total,
                total + context.samples_not_run,
                requirement,
                alpha,
            );
            let analysis = StatisticalAnalysis::smoke_compliance(
                &decision,
                confidence,
                context.normative_origin,
            );
            (decision.verdict(), analysis)
        }
    }
}

/// Decides a baseline-derived criterion by `regression/fisher`, and states
/// what the design can detect.
fn judge_regression(
    pass: u32,
    total: u32,
    baseline: &CriterionBaselineTally,
    context: &CriterionContext<'_>,
) -> (Verdict, StatisticalAnalysis) {
    let alpha = context.confidence.alpha();
    let decision = evaluate_regression(pass, total, baseline.successes, baseline.trials, alpha);
    let disclosure = design_disclosure(baseline, total, alpha, context.design);
    let analysis =
        StatisticalAnalysis::regression(&decision, context.confidence.value(), disclosure);
    (decision.verdict(), analysis)
}

/// What the regression design can detect: the minimum detectable
/// degradation always (the inversion of the design power at 80%), and the
/// design and resolved powers at the design alternative rate when the run
/// was sized for one.
fn design_disclosure(
    baseline: &CriterionBaselineTally,
    test_samples: u32,
    alpha: f64,
    design: Option<SizingDesign>,
) -> DesignDisclosure {
    let baseline_rate = baseline.rate();
    let minimum_detectable_degradation = minimum_detectable_degradation(
        baseline.trials,
        test_samples,
        alpha,
        baseline_rate,
        MDD_POWER,
    );
    let Some(design) = design else {
        return DesignDisclosure {
            minimum_detectable_degradation,
            ..DesignDisclosure::default()
        };
    };
    let rate = design.alternative.rate_for(baseline_rate);
    DesignDisclosure {
        minimum_detectable_degradation,
        design_alternative_rate: Some(rate),
        design_power: Some(design_power(
            baseline.trials,
            test_samples,
            alpha,
            baseline_rate,
            rate,
        )),
        resolved_test_power: Some(resolved_power(
            baseline.successes,
            baseline.trials,
            test_samples,
            alpha,
            rate,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::criteria::{CriterionSampleResult, JudgeCheck, JudgeCheckOutcome};
    use crate::model::{ContractViolation, DeliveryCause, Undelivered};
    use crate::ptest::approach::DesignAlternative;
    use crate::statistics::rules::DecisionRule;
    use crate::verdict::{CriterionMode, RuleEvidence};

    fn counts_of(criterion: &str, passes: u32, fails: u32) -> CriteriaCounts {
        let mut counts = CriteriaCounts::new();
        for _ in 0..passes {
            counts.record_sample(&[CriterionSampleResult::pass(criterion)]);
        }
        for _ in 0..fails {
            counts.record_sample(&[CriterionSampleResult::fail(
                criterion,
                ContractViolation::new("check", "reason"),
            )]);
        }
        counts
    }

    /// A tally with undecided trials too: each one a judge that delivered
    /// nothing.
    fn counts_with(passes: u32, fails: u32, undecided: u32) -> CriteriaCounts {
        let mut counts = counts_of("c", passes, fails);
        for _ in 0..undecided {
            let check = JudgeCheck::new(
                "judge".to_owned(),
                "fingerprint".to_owned(),
                JudgeCheckOutcome::Undelivered(Undelivered::delivery(
                    DeliveryCause::ServerError,
                    "busy",
                )),
                1,
            );
            counts.record_sample(&[CriterionSampleResult::of(
                "c".to_owned(),
                Vec::new(),
                vec![check],
            )]);
        }
        counts
    }

    fn context<'a>(
        target: &'a CriterionTarget,
        baseline: Option<&'a CriterionBaselineTally>,
    ) -> CriterionContext<'a> {
        CriterionContext {
            name: "c",
            target,
            confidence: ConfidenceLevel::new(0.95),
            baseline,
            normative_origin: ThresholdOrigin::Sla,
            design: None,
            intent: TestIntent::Verification,
            samples_not_run: 0,
        }
    }

    #[test]
    fn a_requirement_is_decided_by_the_exact_binomial_rule() {
        let target = CriterionTarget::NormativeRate(0.90);
        let row = criterion_row(&context(&target, None), &counts_of("c", 49, 1));
        assert_eq!(row.verdict(), Verdict::Pass);
        let analysis = row.statistical_analysis().unwrap();
        assert_eq!(
            analysis.decision_rule(),
            DecisionRule::ComplianceExactBinomial
        );
        assert_eq!(analysis.threshold_origin(), ThresholdOrigin::Sla);
        assert!((analysis.threshold() - 0.90).abs() < f64::EPSILON);
    }

    #[test]
    fn under_smoke_a_requirement_is_decided_by_the_smoke_rule() {
        let target = CriterionTarget::NormativeRate(0.95);
        let mut smoke = context(&target, None);
        smoke.intent = TestIntent::Smoke;
        let row = criterion_row(&smoke, &counts_of("c", 50, 0));
        assert_eq!(row.verdict(), Verdict::Pass);
        let analysis = row.statistical_analysis().unwrap();
        assert_eq!(
            analysis.decision_rule(),
            DecisionRule::ComplianceSmokeExactBinomial
        );
        assert_eq!(analysis.required_pass(), Some(45));
        let short = criterion_row(&smoke, &counts_of("c", 44, 6));
        assert_eq!(short.verdict(), Verdict::Fail);
    }

    #[test]
    fn under_smoke_a_run_stopped_early_is_decided_at_its_planned_size() {
        let target = CriterionTarget::NormativeRate(0.99);
        let mut smoke = context(&target, None);
        smoke.intent = TestIntent::Smoke;
        smoke.samples_not_run = 3;
        let row = criterion_row(&smoke, &counts_of("c", 97, 0));
        assert_eq!(row.verdict(), Verdict::Pass);
        assert_eq!(
            row.statistical_analysis().unwrap().required_pass(),
            Some(97)
        );
        smoke.samples_not_run = 70;
        let short = criterion_row(&smoke, &counts_of("c", 26, 4));
        assert_eq!(short.verdict(), Verdict::Fail);
    }

    #[test]
    fn a_baseline_derived_criterion_is_decided_by_the_fisher_cutoff() {
        let target = CriterionTarget::EmpiricalRate;
        let baseline = CriterionBaselineTally {
            criterion_name: "c".to_owned(),
            successes: 951,
            trials: 1000,
            undecided: 0,
        };
        let row = criterion_row(&context(&target, Some(&baseline)), &counts_of("c", 91, 9));
        assert_eq!(row.verdict(), Verdict::Pass);
        let analysis = row.statistical_analysis().unwrap();
        assert_eq!(analysis.decision_rule(), DecisionRule::RegressionFisher);
        assert!((analysis.threshold() - 0.91).abs() < 1e-12);
        let RuleEvidence::Regression(evidence) = analysis.evidence() else {
            panic!("a regression decision carries regression evidence");
        };
        assert_eq!(evidence.cutoff, 91);
        assert!(evidence.minimum_detectable_degradation.is_some());
        assert!(evidence.design_power.is_none());
    }

    #[test]
    fn a_sized_run_discloses_design_and_resolved_power() {
        let target = CriterionTarget::EmpiricalRate;
        let baseline = CriterionBaselineTally {
            criterion_name: "c".to_owned(),
            successes: 951,
            trials: 1000,
            undecided: 0,
        };
        let mut sized = context(&target, Some(&baseline));
        sized.design = Some(SizingDesign {
            alternative: DesignAlternative::Absolute(0.925),
            target_power: 0.8,
        });
        let row = criterion_row(&sized, &counts_of("c", 950, 50));
        let RuleEvidence::Regression(evidence) = row.statistical_analysis().unwrap().evidence()
        else {
            panic!("a regression decision carries regression evidence");
        };
        assert_eq!(evidence.design_alternative_rate, Some(0.925));
        assert!(evidence.design_power.is_some());
        assert!(evidence.resolved_test_power.is_some());
    }

    #[test]
    fn a_zero_failures_criterion_is_observational() {
        let target = CriterionTarget::ZeroFailures;
        let row = criterion_row(&context(&target, None), &counts_of("c", 10, 0));
        assert_eq!(row.verdict(), Verdict::Pass);
        assert!(row.statistical_analysis().is_none());
        assert_eq!(row.mode(), CriterionMode::Observational);
    }

    #[test]
    fn a_zero_failures_criterion_fails_on_any_failure() {
        let target = CriterionTarget::ZeroFailures;
        let row = criterion_row(&context(&target, None), &counts_of("c", 2989, 11));
        assert_eq!(row.verdict(), Verdict::Fail);
        assert_eq!(row.mode(), CriterionMode::Observational);
    }

    #[test]
    fn a_zero_failures_criterion_with_no_trials_is_inconclusive_and_observational() {
        let target = CriterionTarget::ZeroFailures;
        let row = criterion_row(&context(&target, None), &CriteriaCounts::new());
        assert_eq!(row.verdict(), Verdict::Inconclusive);
        assert_eq!(row.mode(), CriterionMode::Observational);
    }

    #[test]
    fn observational_verdict_follows_the_three_outcome_rule() {
        assert_eq!(observational_verdict(0, 0), Verdict::Inconclusive);
        assert_eq!(observational_verdict(200, 0), Verdict::Pass);
        assert_eq!(observational_verdict(0, 1), Verdict::Fail);
        assert_eq!(observational_verdict(999, 1), Verdict::Fail);
    }

    #[test]
    fn a_criterion_with_no_trials_is_inconclusive() {
        let target = CriterionTarget::NormativeRate(0.9);
        let row = criterion_row(&context(&target, None), &CriteriaCounts::new());
        assert_eq!(row.verdict(), Verdict::Inconclusive);
    }

    #[test]
    fn a_baseline_derived_criterion_without_a_baseline_is_inconclusive() {
        let target = CriterionTarget::EmpiricalRate;
        let row = criterion_row(&context(&target, None), &counts_of("c", 91, 9));
        assert_eq!(row.verdict(), Verdict::Inconclusive);
        assert!(row.statistical_analysis().is_none());
    }

    /// mavai-R's judged-criterion verdict cases (`inst/cases/
    /// judged_criterion_verdict.json`, 0.17.1): passed, failed, undecided,
    /// the baseline's passed, failed and undecided for a regression case,
    /// and the verdict, `true` when decided by judge failures.
    #[allow(
        clippy::type_complexity,
        reason = "a table of the reference cases, read once"
    )]
    const VERDICT_CASES: [(&str, Mode, (u32, u32, u32), (u32, u32, u32), Verdict, bool); 14] = [
        (
            "compliance_no_undecided_pass",
            Mode::Compliance,
            (198, 2, 0),
            (0, 0, 0),
            Verdict::Pass,
            false,
        ),
        (
            "compliance_undecided_both_pass",
            Mode::Compliance,
            (197, 0, 3),
            (0, 0, 0),
            Verdict::Pass,
            false,
        ),
        (
            "compliance_undecided_both_fail",
            Mode::Compliance,
            (190, 7, 3),
            (0, 0, 0),
            Verdict::Fail,
            false,
        ),
        (
            "compliance_undecided_disagree_inconclusive",
            Mode::Compliance,
            (195, 1, 4),
            (0, 0, 0),
            Verdict::Inconclusive,
            true,
        ),
        (
            "compliance_boundary_one_undecided",
            Mode::Compliance,
            (195, 4, 1),
            (0, 0, 0),
            Verdict::Inconclusive,
            true,
        ),
        (
            "observational_no_undecided_pass",
            Mode::Observational,
            (200, 0, 0),
            (0, 0, 0),
            Verdict::Pass,
            false,
        ),
        (
            "observational_failed_trial_fails_both_ways",
            Mode::Observational,
            (196, 1, 3),
            (0, 0, 0),
            Verdict::Fail,
            false,
        ),
        (
            "observational_undecided_only_inconclusive",
            Mode::Observational,
            (197, 0, 3),
            (0, 0, 0),
            Verdict::Inconclusive,
            true,
        ),
        (
            "observational_zero_trials",
            Mode::Observational,
            (0, 0, 0),
            (0, 0, 0),
            Verdict::Inconclusive,
            false,
        ),
        (
            "regression_no_undecided_either_side",
            Mode::Regression,
            (188, 12, 0),
            (475, 25, 0),
            Verdict::Pass,
            false,
        ),
        (
            "regression_extremes_agree_pass",
            Mode::Regression,
            (192, 4, 4),
            (470, 25, 5),
            Verdict::Pass,
            false,
        ),
        (
            "regression_extremes_agree_fail",
            Mode::Regression,
            (160, 36, 4),
            (470, 25, 5),
            Verdict::Fail,
            false,
        ),
        (
            "regression_extremes_disagree_inconclusive",
            Mode::Regression,
            (178, 10, 12),
            (460, 25, 15),
            Verdict::Inconclusive,
            true,
        ),
        (
            "regression_baseline_undecided_only",
            Mode::Regression,
            (184, 16, 0),
            (440, 20, 40),
            Verdict::Inconclusive,
            true,
        ),
    ];

    #[derive(Clone, Copy)]
    enum Mode {
        Compliance,
        Observational,
        Regression,
    }

    #[test]
    fn undecided_trials_are_decided_both_ways_as_the_reference_cases_say() {
        for (name, mode, (pass, fail, undecided), (b_pass, b_fail, b_undecided), verdict, split) in
            VERDICT_CASES
        {
            let target = match mode {
                Mode::Compliance => CriterionTarget::NormativeRate(0.95),
                Mode::Observational => CriterionTarget::ZeroFailures,
                Mode::Regression => CriterionTarget::EmpiricalRate,
            };
            let baseline = CriterionBaselineTally {
                criterion_name: "c".to_owned(),
                successes: b_pass,
                trials: b_pass + b_fail + b_undecided,
                undecided: b_undecided,
            };
            let row = criterion_row(
                &context(&target, Some(&baseline)),
                &counts_with(pass, fail, undecided),
            );
            assert_eq!(row.verdict(), verdict, "{name}");
            assert_eq!(
                row.cause(),
                split.then_some(crate::verdict::DECIDED_BY_JUDGE_FAILURES),
                "{name}"
            );
            assert_eq!(row.undecided(), undecided, "{name}");
            assert_eq!(row.total(), pass + fail + undecided, "{name}");
        }
    }
}
