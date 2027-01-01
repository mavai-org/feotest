//! What one judge did in one criterion over a run.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::criteria::{JudgeCounts, JudgeError, JudgeFailedTrial};
use crate::judging::Judge;
use crate::model::DeliveryCause;

/// What one judge did in one criterion over a run: its counts, its first
/// errors, and its reasoning on the first trials it failed.
///
/// A judge the criterion names and the run never asked is recorded too,
/// with every count zero. The judge's tokens are in the record's cost, not
/// here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JudgeActivity {
    name: String,
    fingerprint: String,
    passed: u32,
    failed: u32,
    cannot_judge: u32,
    undelivered: u32,
    skipped: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    retries: Option<u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    undelivered_by_cause: BTreeMap<String, u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    errors: Vec<JudgeError>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    failed_trials: Vec<JudgeFailedTrial>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) choice_checks: Vec<crate::criteria::choice_evidence::ChoiceCheckEvidence>,
}

impl JudgeActivity {
    /// The activity of `judge`, from its tally in a criterion; `None` when
    /// no sample reached the criterion.
    pub(crate) fn of(judge: &dyn Judge, counts: Option<&JudgeCounts>) -> Self {
        let retried = judge.attempts_allowed() > 1;
        let Some(counts) = counts else {
            return Self {
                name: judge.name().to_owned(),
                fingerprint: judge.fingerprint().to_owned(),
                passed: 0,
                failed: 0,
                cannot_judge: 0,
                undelivered: 0,
                skipped: 0,
                retries: retried.then_some(0),
                undelivered_by_cause: BTreeMap::new(),
                errors: Vec::new(),
                failed_trials: Vec::new(),
                choice_checks: Vec::new(),
            };
        };
        let asked = counts.pass() + counts.fail() + counts.cannot_judge() + counts.undelivered();
        Self {
            name: judge.name().to_owned(),
            fingerprint: judge.fingerprint().to_owned(),
            passed: counts.pass(),
            failed: counts.fail(),
            cannot_judge: counts.cannot_judge(),
            undelivered: counts.undelivered(),
            skipped: counts.skipped(),
            retries: retried.then(|| counts.attempts().saturating_sub(u64::from(asked))),
            // A rejected request has a status and no delivery cause: it is
            // in the undelivered count and among the errors, not here.
            undelivered_by_cause: counts
                .undelivered_by_cause()
                .iter()
                .filter(|(label, _)| DeliveryCause::names(label))
                .map(|(label, count)| (label.clone(), *count))
                .collect(),
            errors: counts.errors().to_vec(),
            failed_trials: counts.failed_trials().to_vec(),
            choice_checks: counts.choice_checks.values().cloned().collect(),
        }
    }

    /// The judge's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The judge's fingerprint: the value of the run's `judge:<name>`
    /// covariate.
    #[must_use]
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// The trials it passed.
    #[must_use]
    pub const fn passed(&self) -> u32 {
        self.passed
    }

    /// The trials it failed.
    #[must_use]
    pub const fn failed(&self) -> u32 {
        self.failed
    }

    /// The trials it answered it could not judge.
    #[must_use]
    pub const fn cannot_judge(&self) -> u32 {
        self.cannot_judge
    }

    /// The trials no usable judgement arrived for.
    #[must_use]
    pub const fn undelivered(&self) -> u32 {
        self.undelivered
    }

    /// The trials it was not asked.
    #[must_use]
    pub const fn skipped(&self) -> u32 {
        self.skipped
    }

    /// The requests made beyond the first on each trial; `None` when the
    /// judge declares no retry.
    #[must_use]
    pub const fn retries(&self) -> Option<u64> {
        self.retries
    }

    /// The failed deliveries by cause. A request the provider rejected has
    /// no delivery cause, so these can sum to less than
    /// [`undelivered`](Self::undelivered).
    #[must_use]
    pub const fn undelivered_by_cause(&self) -> &BTreeMap<String, u32> {
        &self.undelivered_by_cause
    }

    /// The first requests that brought no judgement, in trial order.
    #[must_use]
    pub fn errors(&self) -> &[JudgeError] {
        &self.errors
    }

    /// How many errors [`errors`](Self::errors) leaves out.
    #[must_use]
    pub fn errors_elided(&self) -> u32 {
        elided(self.undelivered, self.errors.len())
    }

    /// The first trials the judge failed, with its reasoning.
    #[must_use]
    pub fn failed_trials(&self) -> &[JudgeFailedTrial] {
        &self.failed_trials
    }

    /// How many failed trials [`failed_trials`](Self::failed_trials) leaves
    /// out.
    #[must_use]
    pub fn failed_elided(&self) -> u32 {
        if self.choice_checks.is_empty() {
            elided(self.failed, self.failed_trials.len())
        } else {
            0
        }
    }
}

/// What is left of `total` once `kept` are shown.
fn elided(total: u32, kept: usize) -> u32 {
    u32::try_from(kept).map_or(0, |kept| total.saturating_sub(kept))
}
