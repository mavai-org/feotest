//! System One choice requests and lossless decision-response normalisation.
use std::{collections::BTreeMap, fmt, str::FromStr, time::Duration};

use bigdecimal::BigDecimal;
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};
use serde_json::{Value, json, value::RawValue};

use super::transport::{Failed, RetryPolicy, post_text, with_retry};
use crate::{
    controls::{Cost, Usage},
    model::{Defect, DeliveryCause, InvokeError, Undelivered},
};

/// A compiled choice declaration. Labels and instructions are sent with every state.
#[derive(Clone, Copy)]
pub struct ChoiceConfig {
    /// Public provider profile.
    pub provider: &'static str,
    /// Model revision.
    pub model: &'static str,
    /// Name of the single question.
    pub question: &'static str,
    /// Task instructions.
    pub instructions: &'static str,
    /// Label meanings.
    pub labels: &'static [(&'static str, &'static str)],
    /// Client deadline in milliseconds.
    pub deadline_ms: u64,
    /// Maximum total attempts.
    pub attempts: u32,
    /// Fixed retry delay.
    pub delay_ms: u64,
}

fn profile_entry(provider: &str) -> Result<Value, Defect> {
    let raw = std::env::var("MAVAI_SYSTEM_ONE_PROFILES")
        .map_err(|_| Defect::new("missing System One deployment profiles"))?;
    let mut profiles: Value = serde_json::from_str(&raw)
        .map_err(|_| Defect::new("invalid System One deployment profiles"))?;
    profiles
        .get_mut(provider)
        .filter(|v| v.is_object())
        .map(Value::take)
        .ok_or_else(|| Defect::new("missing System One deployment profile"))
}

fn public_deployment(entry: &Value) -> Result<Option<&str>, Defect> {
    match entry.get("deployment") {
        None => Ok(None),
        Some(Value::String(name)) if name.is_empty() => Ok(None),
        Some(Value::String(name))
            if name.len() <= 128
                && name
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphanumeric())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b)) =>
        {
            Ok(Some(name))
        }
        _ => Err(Defect::new("invalid System One deployment identifier")),
    }
}

fn profile(provider: &str, pinned: Option<&str>) -> Result<(String, String), Defect> {
    let entry = profile_entry(provider)?;
    if let Some(model) = pinned {
        let revisions = entry["pinned-revisions"].as_array();
        if !revisions.is_some_and(|list| list.iter().any(|v| v.as_str() == Some(model))) {
            return Err(Defect::new(
                "decision measurement requires a pinned revision",
            ));
        }
    }
    let name = public_deployment(&entry)?
        .ok_or_else(|| Defect::new("missing System One deployment identifier"))?;
    let url = entry["url"]
        .as_str()
        .ok_or_else(|| Defect::new("missing System One endpoint"))?;
    Ok((name.into(), url.into()))
}

/// Public identity of the configured deployment.
///
/// # Errors
/// Returns a defect for a missing or malformed provider profile.
pub fn deployment_id(provider: &str) -> Result<String, Defect> {
    profile(provider, None).map(|p| p.0)
}

struct Members(BTreeMap<String, Box<RawValue>>);
impl<'de> Deserialize<'de> for Members {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Members;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object with unique keys")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Members, A::Error> {
                let mut result = BTreeMap::new();
                while let Some((key, value)) = map.next_entry()? {
                    if result.insert(key, value).is_some() {
                        return Err(A::Error::custom("duplicate JSON member"));
                    }
                }
                Ok(Members(result))
            }
        }
        deserializer.deserialize_map(Object)
    }
}
type Fields = BTreeMap<String, Box<RawValue>>;
fn object(raw: &str) -> Result<Fields, &'static str> {
    serde_json::from_str::<Members>(raw)
        .map(|m| m.0)
        .map_err(|_| "invalid choice object")
}
fn field<'a>(m: &'a Fields, key: &str) -> Result<&'a str, &'static str> {
    m.get(key).map(|r| r.get()).ok_or("missing choice field")
}
fn text(m: &Fields, key: &str) -> Result<String, &'static str> {
    serde_json::from_str(field(m, key)?).map_err(|_| "expected a string")
}
fn probability(raw: &str) -> Result<BigDecimal, &'static str> {
    let p = BigDecimal::from_str(raw).map_err(|_| "invalid probability")?;
    if !(BigDecimal::from(0)..=BigDecimal::from(1)).contains(&p) {
        return Err("probability out of range");
    }
    Ok(p)
}
#[derive(serde::Serialize)]
struct Decision<'a> {
    status: &'static str,
    label: Option<&'a str>,
    probabilities: Fields,
}
#[derive(serde::Serialize)]
struct Response<'a> {
    answers: BTreeMap<&'a str, Decision<'a>>,
}

fn decode(raw: &str, c: &ChoiceConfig) -> Result<(String, &'static str, u64, u64), &'static str> {
    let envelope = object(raw)?;
    if text(&envelope, "model")? != c.model {
        return Err("different model revision");
    }
    let usage = object(field(&envelope, "usage")?)?;
    let count = |k| {
        field(&usage, k)?
            .parse::<u64>()
            .map_err(|_| "invalid token count")
    };
    let answers = object(field(&envelope, "answers")?)?;
    if answers.len() != 1 {
        return Err("expected one answer");
    }
    let answer = object(field(&answers, c.question)?)?;
    if text(&answer, "type")? != "choice" {
        return Err("expected choice");
    }
    probability(field(&answer, "confidence")?)?;
    let scores = object(field(&answer, "probabilities")?)?;
    if scores.len() != c.labels.len() {
        return Err("wrong label coverage");
    }
    let mut values = BTreeMap::new();
    for &(key, _) in c.labels {
        values.insert(key, probability(field(&scores, key)?)?);
    }
    let total: BigDecimal = values.values().sum();
    if (total - BigDecimal::from(1)).abs() > BigDecimal::new(1.into(), 6) {
        return Err("invalid probability sum");
    }
    let max = values.values().max().ok_or("no labels")?;
    let choice = text(&answer, "choice")?;
    if values.get(choice.as_str()) != Some(max) {
        return Err("inconsistent winner");
    }
    let selected = values.values().filter(|p| *p == max).count() == 1;
    let decision = Decision {
        status: if selected { "selected" } else { "tie" },
        label: selected.then_some(choice.as_str()),
        probabilities: scores,
    };
    let status = decision.status;
    let response = serde_json::to_string(&Response {
        answers: BTreeMap::from([(c.question, decision)]),
    })
    .map_err(|_| "invalid choice")?;
    Ok((
        response,
        status,
        count("input_tokens")?,
        count("output_tokens")?,
    ))
}

impl ChoiceConfig {
    fn question(&self, labels_field: &str) -> Value {
        let labels: BTreeMap<_, _> = self.labels.iter().copied().collect();
        json!({self.question:{"type":"choice","instructions":self.instructions,labels_field:labels}})
    }

    fn send(&self, state: &str, agent: &ureq::Agent, url: &str) -> (Result<String, Failed>, u32) {
        let body = json!({"model":self.model,"state":state,"questions":self.question("criteria")})
            .to_string();
        let policy = RetryPolicy {
            attempts: self.attempts,
            delay: Duration::from_millis(self.delay_ms),
        };
        with_retry(Some(policy), || {
            post_text(
                agent,
                url,
                &[("Content-Type", "application/json".into())],
                &body,
                Duration::from_millis(self.deadline_ms),
            )
        })
    }
}

/// Build the generated contract's typed text invocation.
pub fn choice_service(c: ChoiceConfig) -> impl Fn(&str, &mut Cost) -> Result<String, InvokeError> {
    let deployment = profile(c.provider, None);
    let pinned = profile(c.provider, Some(c.model));
    let deadline = Duration::from_millis(c.deadline_ms);
    let agent = ureq::AgentBuilder::new().timeout(deadline).build();
    move |state, cost| {
        let configured = if cost.capture_decision {
            &pinned
        } else {
            &deployment
        };
        let (_, url) = configured.as_ref().map_err(Clone::clone)?;
        let (reply, attempts) = c.send(state, &agent, url);
        let raw = reply.map_err(|f| match f {
            Failed::Rejected { status, detail } => {
                InvokeError::Defect(Defect::new(detail).with_status(status))
            }
            Failed::Undelivered { undelivered, .. } => {
                InvokeError::Undelivered(undelivered.after_attempts(attempts))
            }
        })?;
        let (answer, status, input, output) = decode(&raw, &c).map_err(|e| {
            Undelivered::delivery(DeliveryCause::UnusableResponse, e).after_attempts(attempts)
        })?;
        if cost.capture_decision {
            cost.decision = Some(crate::judging::decision_capture::Exchange {
                status,
                attempts,
                usage: Some((input, output)),
            });
        }
        cost.record(Usage::of(c.provider, c.model, input, output));
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_every_system_one_wire_vector() {
        let corpus: Value = serde_json::from_str(include_str!(
            "../../../tests/conformance/decision-choice.json"
        ))
        .unwrap();
        let config = ChoiceConfig {
            provider: "fixture",
            model: "router-a-v1",
            question: "route",
            instructions: "",
            labels: &[("billing", ""), ("technical", ""), ("account", "")],
            deadline_ms: 500,
            attempts: 1,
            delay_ms: 0,
        };
        for case in corpus["cases"].as_array().unwrap() {
            let Some(raw) = case["responseJson"].as_str() else {
                // Explicit abstention is an abstract event, outside this wire protocol.
                assert_eq!(case["event"], "explicit-abstention");
                continue;
            };
            let result = decode(raw, &config);
            if let Some(expected) = case["canonicalJson"].as_str() {
                let (canonical, _, _, _) = result.expect("accepted wire response");
                assert_eq!(
                    serde_json::from_str::<Value>(&canonical).unwrap(),
                    serde_json::from_str::<Value>(expected).unwrap(),
                    "{}",
                    case["id"]
                );
            } else {
                assert!(result.is_err(), "{}", case["id"]);
            }
        }
    }
}

mod judge;
pub use judge::ChoiceJudge;
