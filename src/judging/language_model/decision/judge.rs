//! Decision-model role admission, immutable binding and per-exchange scoring.
use super::{ChoiceConfig, Failed, decode, field, object, profile_entry, text};
use crate::{
    controls::{Cost, TokenLedger, Usage},
    judging::{
        ChoiceJudgement, ChoiceLabel, Judge, JudgeFailure, JudgeRequest, Judged, Judgement,
        fingerprint_of,
    },
    model::{Defect, DeliveryCause, InvokeError, Undelivered},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// A single choice question bound to the three judge verdicts.
pub struct ChoiceJudge {
    name: String,
    config: ChoiceConfig,
    endpoint: String,
    revision: Option<String>,
    identity: Value,
    fingerprint: String,
    agent: ureq::Agent,
    answered: AtomicBool,
    pacing: Duration,
    previous: Mutex<Option<Instant>>,
}

impl ChoiceJudge {
    /// Bind the public declaration to its runtime deployment.
    ///
    /// # Errors
    /// Refuses an invalid judge label set or malformed runtime profile.
    pub fn new(name: &str, config: ChoiceConfig, pacing_ms: u64) -> Result<Arc<Self>, Defect> {
        let entry = profile_entry(config.provider)?;
        Self::bind(name, config, pacing_ms, &entry)
    }

    fn bind(
        name: &str,
        config: ChoiceConfig,
        pacing_ms: u64,
        entry: &Value,
    ) -> Result<Arc<Self>, Defect> {
        let labels: std::collections::BTreeSet<_> =
            config.labels.iter().map(|&(key, _)| key).collect();
        if config.labels.len() != 3 || labels != ["pass", "fail", "cannot-judge"].into() {
            return Err(Defect::new(
                "a choice judge requires pass, fail and cannot-judge",
            ));
        }
        let endpoint = entry["url"]
            .as_str()
            .ok_or_else(|| Defect::new("missing System One endpoint"))?;
        if entry.get("pinned-revisions").is_some_and(|pins| {
            !pins
                .as_array()
                .is_some_and(|xs| xs.iter().all(|x| x.as_str().is_some_and(|v| !v.is_empty())))
        }) {
            return Err(Defect::new(
                "pinned-revisions must list immutable identifiers",
            ));
        }
        let revisions = entry.get("model-revisions");
        if revisions.is_some_and(|v| {
            !v.as_object().is_some_and(|m| {
                m.values()
                    .all(|r| r.as_str().is_some_and(|r| !r.is_empty()))
            })
        }) {
            return Err(Defect::new(
                "model-revisions must map names to immutable revisions",
            ));
        }
        let revision = entry["model-revisions"][config.model].as_str().or_else(|| {
            entry["pinned-revisions"]
                .as_array()
                .is_some_and(|values| values.iter().any(|r| r == config.model))
                .then_some(config.model)
        });
        let deployment = super::public_deployment(entry)?;
        let identity = json!({"type":"decision-model","role":"judge","request-layout":"mavai-decision-judge-state/1","selection":"unique-maximum/1","deployment":deployment,"revision":revision,"model":config.model,"provider":config.provider,"questions":config.question("labels"),"deadline-ms":config.deadline_ms});
        let fingerprint = if deployment.is_some() && revision.is_some() {
            fingerprint_of(&identity)
        } else {
            "unresolved".into()
        };
        Ok(Arc::new(Self {
            name: name.to_owned(),
            config,
            endpoint: endpoint.into(),
            revision: revision.map(str::to_owned),
            identity,
            fingerprint,
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_millis(config.deadline_ms))
                .build(),
            answered: AtomicBool::new(false),
            pacing: Duration::from_millis(pacing_ms),
            previous: Mutex::new(None),
        }))
    }

    fn state(request: &JudgeRequest) -> String {
        let mut exchange = json!({"input":request.input(),"response":request.response()});
        if let Some(rubric) = request.rubric() {
            exchange["rubric"] = json!(rubric);
        }
        crate::judging::canonical_text(&exchange)
    }

    fn pace(&self) {
        if !self.pacing.is_zero() {
            let mut previous = self
                .previous
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(t) = *previous {
                std::thread::sleep(self.pacing.saturating_sub(t.elapsed()));
            }
            *previous = Some(Instant::now());
        }
    }

    fn classify_failure(&self, fail: Failed, attempts: u32) -> JudgeFailure {
        match fail {
            Failed::Rejected { status, detail }
                if matches!(status, 401 | 403 | 404) || !self.answered.load(Ordering::Acquire) =>
            {
                Defect::new(format!(
                    "choice judge rejected with HTTP {status}: {detail}"
                ))
                .with_status(status)
                .into()
            }
            Failed::Rejected { status, .. } => unusable(
                &format!("choice judge rejected with HTTP {status}"),
                attempts,
            ),
            Failed::Undelivered { undelivered, .. } => undelivered.after_attempts(attempts).into(),
        }
    }

    fn invoke(&self, request: &JudgeRequest) -> Result<(String, Usage, u32), JudgeFailure> {
        self.pace();
        let (reply, attempts) =
            self.config
                .send(&Self::state(request), &self.agent, &self.endpoint);
        let raw = reply.map_err(|f| self.classify_failure(f, attempts))?;
        let envelope = object(&raw).map_err(|e| unusable(e, attempts))?;
        if text(&envelope, "model").is_ok_and(|v| v != self.config.model)
            || self.revision.as_ref().is_some_and(|r| {
                envelope.contains_key("revision") && text(&envelope, "revision").as_ref() != Ok(r)
            })
        {
            return Err(
                Defect::new("decision judge returned a different model or revision").into(),
            );
        }
        let (answer, _, it, ot) = decode(&raw, &self.config).map_err(|e| unusable(e, attempts))?;
        self.answered.store(true, Ordering::Release);
        Ok((
            answer,
            Usage::of(self.config.provider, self.config.model, it, ot),
            attempts,
        ))
    }

    /// Invoke the choice judge as a qualification subject, retaining its canonical answer.
    ///
    /// # Errors
    /// Propagates delivery failures and configuration defects.
    pub fn calibration(
        &self,
        request: &JudgeRequest,
        cost: &mut Cost,
    ) -> Result<String, InvokeError> {
        let (answer, usage, _) = self.invoke(request)?;
        cost.record(usage);
        Ok(answer)
    }
}

fn unusable(reason: &str, attempts: u32) -> JudgeFailure {
    Undelivered::delivery(DeliveryCause::UnusableResponse, reason)
        .after_attempts(attempts)
        .into()
}

fn judgement(answer: &str, question: &str) -> Result<ChoiceJudgement, &'static str> {
    let response = object(answer)?;
    let answers = object(field(&response, "answers")?)?;
    let choice = object(field(&answers, question)?)?;
    match text(&choice, "status")?.as_str() {
        "abstained" => Ok(ChoiceJudgement::Abstained),
        "tie" => Ok(ChoiceJudgement::Tie),
        "selected" => {
            let key = text(&choice, "label")?;
            let label = match key.as_str() {
                "pass" => ChoiceLabel::Pass,
                "fail" => ChoiceLabel::Fail,
                "cannot-judge" => ChoiceLabel::CannotJudge,
                _ => return Err("unexpected selected label"),
            };
            let scores = object(field(&choice, "probabilities")?)?;
            Ok(ChoiceJudgement::Selected {
                label,
                probability: super::probability(field(&scores, &key)?)?
                    .normalized()
                    .to_plain_string(),
            })
        }
        _ => Err("unknown choice status"),
    }
}

impl Judge for ChoiceJudge {
    fn name(&self) -> &str {
        &self.name
    }
    fn is_choice(&self) -> bool {
        true
    }
    fn decision_binding(&self) -> Option<Value> {
        let mut binding =
            json!({"state":if self.fingerprint=="unresolved" {"unresolved"} else {"verified"}});
        for key in ["deployment", "revision"] {
            if let Some(v) = self.identity[key].as_str() {
                binding[key] = json!(v);
            }
        }
        Some(binding)
    }
    fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
    fn configuration(&self) -> Vec<(String, String)> {
        vec![
            (
                "identity".into(),
                crate::judging::canonical_text(&self.identity),
            ),
            ("attempts".into(), self.config.attempts.to_string()),
            ("delay-ms".into(), self.config.delay_ms.to_string()),
            ("pacing-ms".into(), self.pacing.as_millis().to_string()),
        ]
    }
    fn attempts_allowed(&self) -> u32 {
        self.config.attempts
    }
    fn judge(
        &self,
        request: &JudgeRequest,
        tokens: &mut TokenLedger,
    ) -> Result<Judged, JudgeFailure> {
        let (answer, usage, attempts) = self.invoke(request)?;
        tokens.record(&self.name, usage);
        let result = judgement(&answer, self.config.question).map_err(|e| unusable(e, attempts))?;
        Ok(Judged::after(Judgement::Choice(result), attempts))
    }
}

#[cfg(test)]
mod tests;
