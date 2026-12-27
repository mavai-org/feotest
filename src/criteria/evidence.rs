//! Per-input evidence for the baseline record. Each failed trial has one
//! primary attribution, while every check retains its own standing.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::{CriterionOutcome, CriterionSampleResult, JudgeCheckOutcome};
use crate::judging::Judgement;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum CheckState {
    Passed,
    Failed,
    Skipped,
    CannotJudge,
    Undelivered,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Evidence {
    slack: Option<super::OptionalSlack>,
    checks: BTreeMap<(u32, super::policy::Identity), Counts>,
    failures: BTreeMap<(u32, String, String, Option<String>), u32>,
    undecided: BTreeMap<String, u32>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
    #[serde(default, skip_serializing_if = "crate::spec::baseline::is_zero")]
    pub cannot_judge: u32,
    #[serde(default, skip_serializing_if = "crate::spec::baseline::is_zero")]
    pub judge_undelivered: u32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Standings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optional_slack: Option<String>,
    pub rows: Vec<Standing>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Standing {
    #[serde(skip)]
    pub input_origin: bool,
    pub input_index: u32,
    pub check: String,
    pub optional: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    pub observed_fraction: f64,
    #[serde(flatten)]
    pub counts: Counts,
}

impl Counts {
    const fn record(&mut self, state: CheckState) {
        let n = match state {
            CheckState::Passed => &mut self.passed,
            CheckState::Failed => &mut self.failed,
            CheckState::Skipped => &mut self.skipped,
            CheckState::CannotJudge => &mut self.cannot_judge,
            CheckState::Undelivered => &mut self.judge_undelivered,
        };
        *n += 1;
    }
}

impl Evidence {
    pub const fn new() -> Self {
        Self {
            checks: BTreeMap::new(),
            slack: None,
            failures: BTreeMap::new(),
            undecided: BTreeMap::new(),
        }
    }
    pub fn record(&mut self, result: &CriterionSampleResult, index: u32) {
        self.slack.clone_from(&result.slack);
        for (name, state) in &result.check_states {
            self.checks
                .entry((index, name.clone()))
                .or_default()
                .record(*state);
        }
        for judge in result.judge_checks() {
            let state = match judge.outcome() {
                JudgeCheckOutcome::Skipped if judge.selection_failed => CheckState::Failed,
                JudgeCheckOutcome::Skipped => CheckState::Skipped,
                JudgeCheckOutcome::Undelivered(_) => CheckState::Undelivered,
                JudgeCheckOutcome::Judged(Judgement::Pass { .. }) => CheckState::Passed,
                JudgeCheckOutcome::Judged(Judgement::Fail { .. }) => CheckState::Failed,
                JudgeCheckOutcome::Judged(Judgement::CannotJudge { .. }) => CheckState::CannotJudge,
            };
            self.checks
                .entry((index, judge.identity.clone()))
                .or_default()
                .record(state);
        }
        if let Some(failure) = result.reason() {
            let reason = if result.failed_transform {
                "transform/no-value"
            } else {
                "condition"
            };
            let (condition, kind, reason) = result.delivery_cause.as_ref().map_or_else(
                || {
                    (
                        failure.check().to_owned(),
                        "evaluated",
                        Some(reason.to_owned()),
                    )
                },
                |cause| (cause.clone(), "delivery", None),
            );
            *self
                .failures
                .entry((
                    index,
                    crate::spec::keys::bounded_identity(&condition),
                    kind.into(),
                    reason,
                ))
                .or_default() += 1;
        }
        if result.outcome() == CriterionOutcome::Undecided {
            let cause = if result
                .judge_checks()
                .iter()
                .any(|j| matches!(j.outcome(), JudgeCheckOutcome::Undelivered(_)))
            {
                "judge-undelivered"
            } else {
                "cannot-judge"
            };
            *self.undecided.entry(cause.into()).or_default() += 1;
        }
    }
    pub fn fields(&self) -> BTreeMap<String, serde_yaml::Value> {
        use serde_json::json;
        let mut fields = BTreeMap::new();
        if !self.failures.is_empty() {
            let rows: Vec<_> = self
                .failures
                .iter()
                .map(|((index, condition, kind, reason), count)| {
                    let mut entry =
                        json!({"inputIndex":index,"condition":condition,"kind":kind,"count":count});
                    if let Some(reason) = reason {
                        entry["reason"] = json!(reason);
                    }
                    entry
                })
                .collect();
            fields.insert(
                "failureDistribution".into(),
                serde_yaml::to_value(rows).expect("failure rows encode"),
            );
        }
        if !self.undecided.is_empty() {
            fields.insert(
                "undecidedByCause".into(),
                serde_yaml::to_value(&self.undecided).expect("counts encode"),
            );
        }
        if let Some(standings) = self.standings() {
            fields.insert("standings".into(), standings);
        }
        fields
    }

    pub(crate) fn standings(&self) -> Option<serde_yaml::Value> {
        self.check_standings()
            .map(|rows| serde_yaml::to_value(serde_json::json!(rows)).expect("standings encode"))
    }

    pub(crate) fn check_standings(&self) -> Option<Standings> {
        if self.checks.is_empty() {
            return None;
        }
        let rows = self
            .checks
            .iter()
            .map(|((index, identity), counts)| {
                let total = counts.passed
                    + counts.failed
                    + counts.skipped
                    + counts.cannot_judge
                    + counts.judge_undelivered;
                Standing {
                    input_index: *index,
                    input_origin: identity.input_origin,
                    check: crate::spec::keys::bounded_identity(&identity.name),
                    optional: identity.optional,
                    origin: identity.origin.clone(),
                    observed_fraction: f64::from(counts.passed) / f64::from(total),
                    counts: counts.clone(),
                }
            })
            .collect();
        Some(Standings {
            rows,
            optional_slack: self.slack.as_ref().map(ToString::to_string),
        })
    }
}
