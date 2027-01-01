//! The judges' part of a run's identity.
//!
//! Every judge a contract's criteria name is part of what was measured, so
//! each is a configuration covariate of the run, `judge:<name>`, its value
//! the judge's fingerprint. A baseline measured with one judge never
//! matches a run with another. The fingerprint covers what determines a
//! judgement's content and leaves out what only decides whether one
//! arrives (retry, pacing, budget): those are recorded as provenance beside it and
//! never compared, so tuning them invalidates no baseline.

use crate::criteria::Criteria;
use crate::judging::judge_covariate;
use crate::spec::namer::CovariateProfile;

use super::{CovariateCategory, CovariateContext, CovariateDeclaration};

/// The judges a contract's criteria name, as identity and as provenance.
#[derive(Debug, Clone, Default)]
pub struct JudgeIdentity {
    /// `judge:<name>` → fingerprint, in order of first naming.
    covariates: Vec<(String, String)>,
    pub(crate) bindings: std::collections::BTreeMap<String, serde_json::Value>,
    /// `judge:<name>:<key>` → value: each judge's full configuration.
    provenance: Vec<(String, String)>,
}

impl JudgeIdentity {
    /// The identity of every judge `criteria` name, once each.
    pub fn of<O: 'static>(criteria: &Criteria<O>) -> Self {
        let mut identity = Self::default();
        for judge in criteria.judges() {
            let key = judge_covariate(judge.name());
            if identity.covariates.iter().any(|(known, _)| *known == key) {
                continue;
            }
            if let Some(binding) = judge.decision_binding() {
                identity.bindings.insert(judge.name().to_owned(), binding);
            }
            identity.provenance.extend(
                judge
                    .configuration()
                    .into_iter()
                    .map(|(entry, value)| (format!("{key}:{entry}"), value)),
            );
            identity
                .covariates
                .push((key, judge.fingerprint().to_owned()));
        }
        identity
    }

    /// Whether the criteria name no judge.
    pub fn is_empty(&self) -> bool {
        self.covariates.is_empty()
    }

    /// The covariate keys, `judge:<name>`.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.covariates.iter().map(|(key, _)| key.as_str())
    }

    /// The covariates, `judge:<name>` → fingerprint.
    pub fn covariates(&self) -> &[(String, String)] {
        &self.covariates
    }

    /// The provenance entries, `judge:<name>:<key>` → value.
    pub fn provenance(&self) -> &[(String, String)] {
        &self.provenance
    }

    /// `context` with the judges' covariates added as hard gates; a
    /// context of the judges alone when the contract declares no covariate.
    pub fn extend(&self, context: Option<CovariateContext>) -> Option<CovariateContext> {
        if self.is_empty() {
            return context;
        }
        let (mut declarations, profile) = context.map_or_else(
            || (Vec::new(), CovariateProfile::empty()),
            |context| (context.declarations, context.profile),
        );
        declarations.extend(
            self.keys()
                .map(|key| CovariateDeclaration::new(key, CovariateCategory::Configuration)),
        );
        Some(CovariateContext {
            declarations,
            profile: profile.extended(&self.covariates),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::criteria::Criterion;
    use crate::judging::{Judgement, ScriptedJudge};
    use std::sync::Arc;

    fn criteria() -> Criteria<String> {
        let safe = ScriptedJudge::named("safe").answering(|_| Judgement::pass());
        let kind = ScriptedJudge::named("kind").answering(|_| Judgement::pass());
        Criteria::of([
            Criterion::meeting()
                .pass_rate(0.9)
                .name("safe")
                .judged_by(Arc::clone(&safe))
                .judged_by(kind)
                .build(),
            Criterion::meeting()
                .pass_rate(0.9)
                .name("safe-again")
                .judged_by(safe)
                .build(),
        ])
    }

    #[test]
    fn one_covariate_per_judge_keyed_by_name_with_its_fingerprint() {
        let identity = JudgeIdentity::of(&criteria());
        let keys: Vec<&str> = identity.keys().collect();
        assert_eq!(keys, ["judge:safe", "judge:kind"]);
        assert_eq!(identity.covariates()[0].1.len(), 12);
        assert_eq!(
            identity.provenance(),
            [
                ("judge:safe:type".to_owned(), "scripted".to_owned()),
                ("judge:kind:type".to_owned(), "scripted".to_owned()),
            ]
        );
    }

    #[test]
    fn the_judges_join_a_declared_context_as_hard_gates() {
        let declared = CovariateContext {
            declarations: vec![CovariateDeclaration::region()],
            profile: CovariateProfile::builder().put("region", "EU").build(),
        };
        let context = JudgeIdentity::of(&criteria())
            .extend(Some(declared))
            .expect("a context");
        let gates: Vec<(&str, bool)> = context
            .declarations()
            .iter()
            .map(|d| (d.key(), d.category().is_hard_gate()))
            .collect();
        assert_eq!(
            gates,
            [
                ("region", false),
                ("judge:safe", true),
                ("judge:kind", true)
            ]
        );
        assert_eq!(context.profile().get("region"), Some("EU"));
        assert!(context.profile().get("judge:safe").is_some());
    }

    #[test]
    fn criteria_without_a_judge_leave_the_context_as_it_was() {
        let criteria: Criteria<String> = Criteria::of([Criterion::meeting()
            .pass_rate(0.9)
            .name("plain")
            .satisfies("holds", |_: &String| Ok(()))
            .build()]);
        let identity = JudgeIdentity::of(&criteria);
        assert!(identity.is_empty());
        assert!(identity.extend(None).is_none());
    }
}
