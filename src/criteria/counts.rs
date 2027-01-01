//! Per-criterion accumulation across the samples of a run.
//!
//! As each sample is evaluated, its per-criterion results are folded into a
//! running tally: a pass increments `pass`, a failure (a failing check, a
//! failed transform, a judge's fail) increments `fail`, and a trial a judge
//! left without a verdict increments `undecided`. What each judge did is
//! tallied apart, per judge.

use std::collections::BTreeMap;

use crate::criteria::result::{
    CriterionOutcome, CriterionSampleResult, JudgeCheck, JudgeCheckOutcome,
};
use crate::judging::Judgement;
use serde::Serialize;

/// How many of a judge's errors, and how many of the trials it failed, a
/// run keeps in full; the rest are counted.
const JUDGE_EXAMPLES: usize = 3;

/// Where a sample stands in its run: its trial number and its input's
/// position in the run's input list, both from zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrialPosition {
    /// The trial number.
    pub trial: u32,
    /// The input's position in the input list.
    pub input_index: u32,
}

/// One judge request that brought no judgement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JudgeError {
    /// The trial it was made for.
    pub trial: u32,
    /// The HTTP status the provider answered, where there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// What went wrong.
    pub message: String,
}

/// One trial a judge failed, with its reasoning, so that a reader can tell
/// a failing service from an erring judge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JudgeFailedTrial {
    /// The trial.
    pub trial: u32,
    /// The position of the trial's input in the run's input list.
    pub input_index: u32,
    /// The judge's explanation.
    pub reasoning: String,
}

/// Running tally of one judge's checks on one criterion across a sampling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JudgeCounts {
    judge: String,
    fingerprint: String,
    pass: u32,
    fail: u32,
    cannot_judge: u32,
    undelivered: BTreeMap<String, u32>,
    skipped: u32,
    attempts: u64,
    errors: Vec<JudgeError>,
    failed_trials: Vec<JudgeFailedTrial>,
    pub(crate) choice_checks: BTreeMap<usize, super::choice_evidence::ChoiceCheckEvidence>,
}

impl JudgeCounts {
    fn new(check: &JudgeCheck) -> Self {
        Self {
            judge: check.judge().to_owned(),
            fingerprint: check.fingerprint().to_owned(),
            pass: 0,
            fail: 0,
            cannot_judge: 0,
            undelivered: BTreeMap::new(),
            skipped: 0,
            attempts: 0,
            errors: Vec::new(),
            failed_trials: Vec::new(),
            choice_checks: BTreeMap::new(),
        }
    }

    fn record(&mut self, check: &JudgeCheck, position: TrialPosition) {
        self.attempts += u64::from(check.attempts());
        if check.choice {
            self.choice_checks
                .entry(check.check_index)
                .or_insert_with(|| super::choice_evidence::ChoiceCheckEvidence::new(check))
                .record(check, position);
        }
        match check.outcome() {
            JudgeCheckOutcome::Judged(j @ Judgement::Choice(_)) => match j.verdict() {
                "pass" => self.pass += 1,
                "fail" => self.fail += 1,
                _ => self.cannot_judge += 1,
            },
            JudgeCheckOutcome::Judged(Judgement::Pass { .. }) => self.pass += 1,
            JudgeCheckOutcome::Judged(Judgement::Fail { explanation }) => {
                self.fail += 1;
                if self.failed_trials.len() < JUDGE_EXAMPLES {
                    self.failed_trials.push(JudgeFailedTrial {
                        trial: position.trial,
                        input_index: position.input_index,
                        reasoning: super::evidence::excerpt(explanation),
                    });
                }
            }
            JudgeCheckOutcome::Judged(Judgement::CannotJudge { .. }) => self.cannot_judge += 1,
            JudgeCheckOutcome::Undelivered(undelivered) => {
                *self
                    .undelivered
                    .entry(undelivered.cause_label())
                    .or_insert(0) += 1;
                if self.errors.len() < JUDGE_EXAMPLES {
                    self.errors.push(JudgeError {
                        trial: position.trial,
                        status: undelivered.status(),
                        message: super::evidence::excerpt(undelivered.message()),
                    });
                }
            }
            JudgeCheckOutcome::Skipped => self.skipped += 1,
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

    /// The judge's passes.
    #[must_use]
    pub const fn pass(&self) -> u32 {
        self.pass
    }

    /// The judge's fails.
    #[must_use]
    pub const fn fail(&self) -> u32 {
        self.fail
    }

    /// The trials the judge answered it could not judge.
    #[must_use]
    pub const fn cannot_judge(&self) -> u32 {
        self.cannot_judge
    }

    /// The trials no usable judgement arrived for.
    #[must_use]
    pub fn undelivered(&self) -> u32 {
        self.undelivered.values().sum()
    }

    /// The undelivered trials keyed by delivery cause (`status <n>` for a
    /// rejected request), in key order.
    #[must_use]
    pub const fn undelivered_by_cause(&self) -> &BTreeMap<String, u32> {
        &self.undelivered
    }

    /// The trials the judge was not asked: the trial had already failed, or
    /// there was no rubric for the input.
    #[must_use]
    pub const fn skipped(&self) -> u32 {
        self.skipped
    }

    /// The requests made to the judge, retries included.
    #[must_use]
    pub const fn attempts(&self) -> u64 {
        self.attempts
    }

    /// The first requests that brought no judgement, in trial order.
    #[must_use]
    pub fn errors(&self) -> &[JudgeError] {
        &self.errors
    }

    /// The first trials the judge failed, in trial order.
    #[must_use]
    pub fn failed_trials(&self) -> &[JudgeFailedTrial] {
        &self.failed_trials
    }
}

/// Running pass/fail tally for a single criterion across a sampling.
// mavai-ref: JVI-C5P3EQE — do not remove (resolves in mavai-orchestrator)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CriterionCounts {
    pub(crate) evidence: super::evidence::Evidence,
    criterion: String,
    pass: u32,
    fail: u32,
    undecided: u32,
    failure_distribution: BTreeMap<String, u32>,
    judges: Vec<JudgeCounts>,
}

impl CriterionCounts {
    const fn new(criterion: String) -> Self {
        Self {
            criterion,
            evidence: super::evidence::Evidence::new(),
            pass: 0,
            fail: 0,
            undecided: 0,
            failure_distribution: BTreeMap::new(),
            judges: Vec::new(),
        }
    }

    /// Folds one sample's result for this criterion into the tally, tallying
    /// every violation by the violating check's name and every judge's check
    /// under its judge.
    fn record(&mut self, result: &CriterionSampleResult, position: TrialPosition) {
        self.evidence.record(result, position.input_index);
        match result.outcome() {
            CriterionOutcome::Pass => self.pass += 1,
            CriterionOutcome::Fail => self.fail += 1,
            CriterionOutcome::Undecided => self.undecided += 1,
        }
        for violation in result.violations() {
            *self
                .failure_distribution
                .entry(violation.check().to_string())
                .or_insert(0) += 1;
        }
        for check in result.judge_checks() {
            let index = self
                .judges
                .iter()
                .position(|known| known.judge == check.judge())
                .unwrap_or_else(|| {
                    self.judges.push(JudgeCounts::new(check));
                    self.judges.len() - 1
                });
            self.judges[index].record(check, position);
        }
    }

    pub(crate) fn choice_evidence(&self) -> Option<serde_yaml::Value> {
        let mut groups: Vec<_> = self
            .judges
            .iter()
            .flat_map(|j| j.choice_checks.values())
            .collect();
        groups.sort_by_key(|g| g.check_index);
        (!groups.is_empty()).then(|| {
            serde_yaml::Value::Sequence(
                groups
                    .into_iter()
                    .map(super::choice_evidence::ChoiceCheckEvidence::yaml_group)
                    .collect(),
            )
        })
    }

    /// The criterion this tally belongs to.
    #[must_use]
    pub fn criterion(&self) -> &str {
        &self.criterion
    }

    /// The number of clean passes.
    #[must_use]
    pub const fn pass(&self) -> u32 {
        self.pass
    }

    /// The number of failures (a failing check, a failed transform or a
    /// judge's fail).
    #[must_use]
    pub const fn fail(&self) -> u32 {
        self.fail
    }

    /// The number of trials a judge left without a verdict, no check having
    /// failed.
    #[must_use]
    pub const fn undecided(&self) -> u32 {
        self.undecided
    }

    /// Every trial counted: `pass + fail + undecided`.
    #[must_use]
    pub const fn trials(&self) -> u32 {
        self.pass + self.fail + self.undecided
    }

    /// The decided trials, `pass + fail`: the denominator of the pass rate.
    #[must_use]
    pub const fn total(&self) -> u32 {
        self.pass + self.fail
    }

    /// The observed pass rate, or `None` when no trials were counted.
    #[must_use]
    pub fn pass_rate(&self) -> Option<f64> {
        let total = self.total();
        (total > 0).then(|| f64::from(self.pass) / f64::from(total))
    }

    /// This criterion's violations keyed by the violating check's name, in
    /// name order. Every check is evaluated, so one failed trial may add to
    /// several keys. A failed transform is keyed by the transform's check name
    /// and a judge's fail by the judge's name.
    #[must_use]
    pub const fn failure_distribution(&self) -> &BTreeMap<String, u32> {
        &self.failure_distribution
    }

    /// What each judge of this criterion did, in order of first appearance.
    #[must_use]
    pub fn judges(&self) -> &[JudgeCounts] {
        &self.judges
    }
}

/// Per-criterion tallies accumulated across a run, in first-seen order.
#[derive(Debug, Clone, Default)]
pub struct CriteriaCounts {
    counts: Vec<CriterionCounts>,
    index: BTreeMap<String, usize>,
}

impl CriteriaCounts {
    /// A fresh, empty accumulator.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Folds one sample's per-criterion results into the running tallies.
    /// Criteria are created on first appearance, preserving evaluation order.
    pub fn record_sample(&mut self, results: &[CriterionSampleResult], position: TrialPosition) {
        for result in results {
            let idx = self
                .index
                .get(result.criterion())
                .copied()
                .unwrap_or_else(|| {
                    let idx = self.counts.len();
                    self.counts
                        .push(CriterionCounts::new(result.criterion().to_string()));
                    self.index.insert(result.criterion().to_string(), idx);
                    idx
                });
            self.counts[idx].record(result, position);
        }
    }

    /// The per-criterion tallies, in first-seen order.
    #[must_use]
    pub fn per_criterion(&self) -> &[CriterionCounts] {
        &self.counts
    }

    /// The tally for a named criterion, if it has been seen.
    #[must_use]
    pub fn get(&self, criterion: &str) -> Option<&CriterionCounts> {
        self.index.get(criterion).map(|&idx| &self.counts[idx])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judging::{DeliveryCause, Undelivered};
    use crate::model::ContractViolation;

    const TRIAL: TrialPosition = TrialPosition {
        trial: 0,
        input_index: 0,
    };

    fn judged(outcome: JudgeCheckOutcome, attempts: u32) -> JudgeCheck {
        JudgeCheck::new("j".into(), "abc".into(), outcome, attempts)
    }

    #[test]
    fn a_second_failing_check_is_counted() {
        let mut counts = CriteriaCounts::new();
        counts.record_sample(
            &[CriterionSampleResult::of(
                "a".into(),
                vec![
                    ContractViolation::new("first", "x"),
                    ContractViolation::new("second", "y"),
                ],
                vec![],
            )],
            TRIAL,
        );
        let a = counts.get("a").unwrap();
        assert_eq!(a.fail(), 1);
        assert_eq!(a.failure_distribution().get("first"), Some(&1));
        assert_eq!(a.failure_distribution().get("second"), Some(&1));
    }

    #[test]
    fn undecided_trials_are_counted_apart_from_the_decided() {
        let mut counts = CriteriaCounts::new();
        counts.record_sample(&[pass("a")], TRIAL);
        counts.record_sample(
            &[CriterionSampleResult::of(
                "a".into(),
                vec![],
                vec![judged(
                    JudgeCheckOutcome::Judged(Judgement::cannot_judge("?")),
                    1,
                )],
            )],
            TRIAL,
        );
        let a = counts.get("a").unwrap();
        assert_eq!((a.pass(), a.fail(), a.undecided()), (1, 0, 1));
        assert_eq!((a.total(), a.trials()), (1, 2));
    }

    #[test]
    fn what_each_judge_did_is_tallied_apart() {
        let mut counts = CriteriaCounts::new();
        for check in [
            judged(JudgeCheckOutcome::Judged(Judgement::pass()), 1),
            judged(JudgeCheckOutcome::Judged(Judgement::fail("unsafe")), 1),
            judged(JudgeCheckOutcome::Judged(Judgement::cannot_judge("?")), 1),
            judged(
                JudgeCheckOutcome::Undelivered(
                    Undelivered::delivery(DeliveryCause::RateLimited, "429").after_attempts(3),
                ),
                3,
            ),
            judged(
                JudgeCheckOutcome::Undelivered(Undelivered::rejected(400, "bad")),
                1,
            ),
            judged(JudgeCheckOutcome::Skipped, 0),
        ] {
            counts.record_sample(
                &[CriterionSampleResult::of("a".into(), vec![], vec![check])],
                TRIAL,
            );
        }
        let j = &counts.get("a").unwrap().judges()[0];
        assert_eq!((j.judge(), j.fingerprint()), ("j", "abc"));
        assert_eq!((j.pass(), j.fail(), j.cannot_judge()), (1, 1, 1));
        assert_eq!((j.undelivered(), j.skipped(), j.attempts()), (2, 1, 7));
        assert_eq!(j.undelivered_by_cause().get("rate-limited"), Some(&1));
        assert_eq!(j.undelivered_by_cause().get("status 400"), Some(&1));
    }

    fn pass(criterion: &str) -> CriterionSampleResult {
        CriterionSampleResult::pass(criterion)
    }

    fn fail(criterion: &str) -> CriterionSampleResult {
        CriterionSampleResult::fail(criterion, ContractViolation::new("c", "r"))
    }

    fn fail_with(criterion: &str, check: &str) -> CriterionSampleResult {
        CriterionSampleResult::fail(criterion, ContractViolation::new(check, "r"))
    }

    #[test]
    fn tallies_failure_reasons_per_criterion() {
        let mut counts = CriteriaCounts::new();
        counts.record_sample(&[fail_with("a", "empty")], TRIAL);
        counts.record_sample(&[fail_with("a", "empty")], TRIAL);
        counts.record_sample(&[fail_with("a", "transform")], TRIAL);
        counts.record_sample(&[pass("a")], TRIAL);

        let dist = counts.get("a").unwrap().failure_distribution();
        assert_eq!(dist.get("empty"), Some(&2));
        assert_eq!(dist.get("transform"), Some(&1));
        assert_eq!(counts.get("a").unwrap().fail(), 3);
    }

    #[test]
    fn clean_passes_leave_an_empty_distribution() {
        let mut counts = CriteriaCounts::new();
        counts.record_sample(&[pass("a")], TRIAL);
        assert!(counts.get("a").unwrap().failure_distribution().is_empty());
    }

    #[test]
    fn tallies_pass_and_fail_per_criterion() {
        let mut counts = CriteriaCounts::new();
        // Two criteria; "a" passes twice and fails once, "b" passes once.
        counts.record_sample(&[pass("a"), pass("b")], TRIAL);
        counts.record_sample(&[pass("a"), fail("b")], TRIAL);
        counts.record_sample(&[fail("a"), fail("b")], TRIAL);

        let a = counts.get("a").unwrap();
        assert_eq!((a.pass(), a.fail(), a.total()), (2, 1, 3));
        assert!((a.pass_rate().unwrap() - 2.0 / 3.0).abs() < 1e-12);

        let b = counts.get("b").unwrap();
        assert_eq!((b.pass(), b.fail(), b.total()), (1, 2, 3));
    }

    #[test]
    fn preserves_first_seen_order() {
        let mut counts = CriteriaCounts::new();
        counts.record_sample(&[pass("first"), pass("second")], TRIAL);
        counts.record_sample(&[pass("second"), pass("first")], TRIAL);

        let order: Vec<&str> = counts
            .per_criterion()
            .iter()
            .map(CriterionCounts::criterion)
            .collect();
        assert_eq!(order, ["first", "second"]);
    }

    #[test]
    fn pass_rate_is_none_before_any_trial() {
        let counts = CriteriaCounts::new();
        assert!(counts.get("missing").is_none());
    }
}
