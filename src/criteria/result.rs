//! Per-criterion per-sample result.

use crate::judging::{Judgement, Undelivered};
use crate::model::ContractViolation;

/// The per-sample outcome of a single criterion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CriterionOutcome {
    /// Every check held.
    Pass,
    /// At least one check did not hold: a failing postcondition, a failed
    /// transform, or a judge that reported a failure.
    Fail,
    /// No check failed, but a judge gave no verdict: it could not judge, or
    /// no usable judgement arrived. Never a failure of the service.
    Undecided,
}

/// What became of one judged check on one sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JudgeCheckOutcome {
    /// The judge decided: pass, fail, or cannot-judge.
    Judged(Judgement),
    /// No usable judgement arrived.
    Undelivered(Undelivered),
    /// The judge was not asked: the trial had already failed for the
    /// criterion, or there was no rubric for this input.
    Skipped,
}

/// One judged check's result on one sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JudgeCheck {
    pub(crate) check_index: usize,
    pub(crate) choice: bool,
    pub(super) selection_failed: bool,
    pub(crate) started: Option<std::time::Instant>,
    pub(super) identity: super::policy::Identity,
    judge: String,
    fingerprint: String,
    outcome: JudgeCheckOutcome,
    attempts: u32,
}

impl JudgeCheck {
    pub(crate) fn new(
        judge: String,
        fingerprint: String,
        outcome: JudgeCheckOutcome,
        attempts: u32,
    ) -> Self {
        Self {
            check_index: 0,
            choice: false,
            selection_failed: false,
            started: None,
            identity: judge.clone().into(),
            judge,
            fingerprint,
            outcome,
            attempts,
        }
    }

    /// The judge, by name.
    #[must_use]
    pub fn judge(&self) -> &str {
        &self.judge
    }

    /// The judge's fingerprint.
    #[must_use]
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// What became of the check.
    #[must_use]
    pub const fn outcome(&self) -> &JudgeCheckOutcome {
        &self.outcome
    }

    /// The requests made: 0 when the judge was not asked.
    #[must_use]
    pub const fn attempts(&self) -> u32 {
        self.attempts
    }

    /// Whether the judge left the trial undecided.
    #[must_use]
    pub fn undecided(&self) -> bool {
        matches!(self.outcome, JudgeCheckOutcome::Undelivered(_))
            || matches!(&self.outcome, JudgeCheckOutcome::Judged(j) if j.verdict() == "cannot-judge")
    }
}

/// One criterion's result on one sample.
///
/// Every check of the criterion is evaluated, so a failed result carries
/// every violation, in declaration order. A judge is the one check not
/// evaluated once the trial has definitely failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CriterionSampleResult {
    pub(super) slack: Option<super::OptionalSlack>,
    pub(super) check_states: Vec<(super::policy::Identity, super::evidence::CheckState)>,
    pub(super) delivery_cause: Option<String>,
    pub(super) failed_transform: bool,
    criterion: String,
    outcome: CriterionOutcome,
    violations: Vec<ContractViolation>,
    judge_checks: Vec<JudgeCheck>,
}

impl CriterionSampleResult {
    /// A clean pass: every check held.
    #[must_use]
    pub fn pass(criterion: impl Into<String>) -> Self {
        Self {
            check_states: Vec::new(),
            slack: None,
            delivery_cause: None,
            failed_transform: false,
            criterion: criterion.into(),
            outcome: CriterionOutcome::Pass,
            violations: Vec::new(),
            judge_checks: Vec::new(),
        }
    }

    /// A failure with one violation.
    #[must_use]
    pub fn fail(criterion: impl Into<String>, reason: ContractViolation) -> Self {
        Self {
            check_states: Vec::new(),
            slack: None,
            delivery_cause: None,
            failed_transform: false,
            criterion: criterion.into(),
            outcome: CriterionOutcome::Fail,
            violations: vec![reason],
            judge_checks: Vec::new(),
        }
    }

    /// The result of a sample's checks: a failure if any check did not
    /// hold; otherwise undecided if a judge gave no verdict; otherwise a pass.
    pub(crate) fn of(
        criterion: String,
        violations: Vec<ContractViolation>,
        judge_checks: Vec<JudgeCheck>,
    ) -> Self {
        let outcome = if !violations.is_empty() {
            CriterionOutcome::Fail
        } else if judge_checks.iter().any(JudgeCheck::undecided) {
            CriterionOutcome::Undecided
        } else {
            CriterionOutcome::Pass
        };
        Self {
            check_states: Vec::new(),
            slack: None,
            delivery_cause: None,
            failed_transform: false,
            criterion,
            outcome,
            violations,
            judge_checks,
        }
    }

    /// The criterion's name.
    #[must_use]
    pub fn criterion(&self) -> &str {
        &self.criterion
    }

    /// The per-sample outcome.
    #[must_use]
    pub const fn outcome(&self) -> CriterionOutcome {
        self.outcome
    }

    /// The first violation, when the criterion failed.
    #[must_use]
    pub fn reason(&self) -> Option<&ContractViolation> {
        self.violations.first()
    }

    /// Every violation, in declaration order.
    #[must_use]
    pub fn violations(&self) -> &[ContractViolation] {
        &self.violations
    }

    /// Each judged check's result, in declaration order.
    #[must_use]
    pub fn judge_checks(&self) -> &[JudgeCheck] {
        &self.judge_checks
    }

    /// `true` iff the outcome is [`CriterionOutcome::Pass`].
    #[must_use]
    pub const fn passed(&self) -> bool {
        matches!(self.outcome, CriterionOutcome::Pass)
    }

    /// `true` iff the outcome is [`CriterionOutcome::Undecided`].
    #[must_use]
    pub const fn undecided(&self) -> bool {
        matches!(self.outcome, CriterionOutcome::Undecided)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judging::DeliveryCause;

    fn check(outcome: JudgeCheckOutcome) -> JudgeCheck {
        JudgeCheck::new("j".into(), "f".into(), outcome, 1)
    }

    #[test]
    fn a_violation_makes_a_failure_whatever_the_judges_said() {
        let result = CriterionSampleResult::of(
            "c".into(),
            vec![ContractViolation::new("a", "x")],
            vec![check(JudgeCheckOutcome::Judged(Judgement::cannot_judge(
                "?",
            )))],
        );
        assert_eq!(result.outcome(), CriterionOutcome::Fail);
    }

    #[test]
    fn a_judge_without_a_verdict_leaves_the_trial_undecided() {
        for outcome in [
            JudgeCheckOutcome::Judged(Judgement::cannot_judge("?")),
            JudgeCheckOutcome::Undelivered(Undelivered::delivery(
                DeliveryCause::ServerError,
                "503",
            )),
        ] {
            let result = CriterionSampleResult::of("c".into(), vec![], vec![check(outcome)]);
            assert!(result.undecided());
        }
    }

    #[test]
    fn decided_and_skipped_judges_leave_a_pass() {
        let result = CriterionSampleResult::of(
            "c".into(),
            vec![],
            vec![
                check(JudgeCheckOutcome::Judged(Judgement::pass())),
                check(JudgeCheckOutcome::Skipped),
            ],
        );
        assert!(result.passed());
    }

    #[test]
    fn every_violation_is_kept_in_order() {
        let result = CriterionSampleResult::of(
            "c".into(),
            vec![
                ContractViolation::new("a", "x"),
                ContractViolation::new("b", "y"),
            ],
            vec![],
        );
        assert_eq!(result.reason().map(ContractViolation::check), Some("a"));
        assert_eq!(result.violations().len(), 2);
    }
}
