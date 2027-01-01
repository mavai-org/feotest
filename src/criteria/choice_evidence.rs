//! Counts and the first three evaluated observations of a declared choice check.

use std::collections::BTreeMap;

use serde::Serialize;

use super::{JudgeCheck, JudgeCheckOutcome, TrialPosition};
use crate::judging::Judgement;
use crate::model::DeliveryCause;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChoiceCheckEvidence {
    judge: String,
    fingerprint: String,
    pub check_index: usize,
    pub total: u32,
    pub counts: BTreeMap<String, u32>,
    pub examples: Vec<Example>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Example {
    pub trial: u32,
    pub input_index: u32,
    pub evidence: Observation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Observation {
    kind: &'static str,
    outcome: &'static str,
    pub cause: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_probability"
    )]
    pub probability: Option<String>,
}

// Serde JSON can preserve the original numeric lexeme. YAML needs its own
// scalar representation, supplied by yaml_group before the document is written.
#[expect(
    clippy::ref_option,
    reason = "serde calls serialize_with with a reference to the field"
)]
fn write_probability<S: serde::Serializer>(
    value: &Option<String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(decimal) => serde_json::value::RawValue::from_string(decimal.clone())
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer),
        None => serializer.serialize_none(),
    }
}

impl ChoiceCheckEvidence {
    pub fn yaml_group(&self) -> serde_yaml::Value {
        let mut group = serde_yaml::to_value(self).expect("choice evidence serialises");
        for (index, example) in self.examples.iter().enumerate() {
            if let Some(decimal) = &example.evidence.probability {
                let number = decimal.parse::<f64>().expect("validated probability");
                let scalar = if number.to_string() == *decimal {
                    serde_yaml::Value::Number(number.into())
                } else {
                    // The YAML value type only represents binary64. Keep a typed
                    // marker on the decimal text until the final scalar emitter.
                    serde_yaml::Value::Tagged(Box::new(serde_yaml::value::TaggedValue {
                        tag: serde_yaml::value::Tag::new(DECIMAL_TAG),
                        value: serde_yaml::Value::String(decimal.clone()),
                    }))
                };
                group["examples"][index]["evidence"]["probability"] = scalar;
            }
        }
        group
    }

    pub fn new(check: &JudgeCheck) -> Self {
        Self {
            judge: check.judge().to_owned(),
            fingerprint: check.fingerprint().to_owned(),
            check_index: check.check_index,
            counts: BTreeMap::new(),
            total: 0,
            examples: Vec::new(),
        }
    }

    pub fn record(&mut self, check: &JudgeCheck, position: TrialPosition) {
        let (cause, label, probability) = match check.outcome() {
            JudgeCheckOutcome::Judged(Judgement::Choice(choice)) => {
                (choice.cause(), choice.label(), choice.probability())
            }
            JudgeCheckOutcome::Undelivered(error) => (
                error
                    .cause()
                    .unwrap_or(DeliveryCause::UnusableResponse)
                    .as_str(),
                None,
                None,
            ),
            JudgeCheckOutcome::Skipped => ("skipped", None, None),
            JudgeCheckOutcome::Judged(_) => {
                unreachable!("choice judge returned a language judgement")
            }
        };
        self.total += 1;
        *self
            .counts
            .entry(label.unwrap_or(cause).to_owned())
            .or_default() += 1;
        if self.examples.len() < 3 && !matches!(check.outcome(), JudgeCheckOutcome::Skipped) {
            let outcome = match label {
                Some("pass") => "pass",
                Some("fail") => "fail",
                _ => "undecided",
            };
            self.examples.push(Example {
                trial: position.trial + 1,
                input_index: position.input_index,
                evidence: Observation {
                    kind: "choice",
                    outcome,
                    cause: cause.to_owned(),
                    label: label.map(str::to_owned),
                    probability: probability.map(str::to_owned),
                },
            });
        }
    }
}

const DECIMAL_TAG: &str = "mavai-precise-decimal";

/// Replace only marked scalar nodes, preserving raw decimal values and the
/// representation of arbitrary user text elsewhere in the document.
pub fn emit_exact_decimals(mut yaml: String) -> Result<String, serde_yaml::Error> {
    use granit_parser::{Event, Parser};
    use serde::ser::Error as _;
    if !yaml.contains(DECIMAL_TAG) {
        return Ok(yaml);
    }
    let mut scalars = Vec::new();
    let mut parser = Parser::new_from_str(&yaml).keep_tags(true);
    while let Some(event) = parser.next_event() {
        let (event, span) = event.map_err(serde_yaml::Error::custom)?;
        if let Event::Scalar(value, _, _, Some(tag)) = event {
            if tag.handle != "!" || tag.suffix != DECIMAL_TAG {
                continue;
            }
            let start = span.tag_start.and_then(|m| m.byte_offset());
            let end = span.end.byte_offset();
            let range = start
                .zip(end)
                .map(|(lo, hi)| lo..hi)
                .ok_or_else(|| serde_yaml::Error::custom("decimal scalar without byte offsets"))?;
            // Only an actual JSON number may be emitted as a plain scalar.
            serde_json::from_str::<serde_json::Number>(&value)
                .map_err(serde_yaml::Error::custom)?;
            scalars.push((range, value.into_owned()));
        }
    }
    for (range, decimal) in scalars.into_iter().rev() {
        yaml.replace_range(range, &decimal);
    }
    Ok(yaml)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_tie_is_a_numeric_scalar_with_all_significant_digits_in_persisted_evidence() {
        let decimal = "0.40000000000000000001";
        let observation = Observation {
            kind: "choice",
            outcome: "pass",
            cause: "selected".into(),
            label: Some("pass".into()),
            probability: Some(decimal.into()),
        };
        let json = serde_json::to_string(&observation).unwrap();
        assert!(json.ends_with(&format!(r#","probability":{decimal}}}"#)));
        let group = ChoiceCheckEvidence {
            judge: "référence".into(),
            fingerprint: "728d7989f7aa".into(),
            check_index: 0,
            total: 1,
            counts: [("pass".into(), 1)].into(),
            examples: vec![Example {
                trial: 1,
                input_index: 0,
                evidence: observation,
            }],
        };
        let mut document = group.yaml_group();
        let text = "ligne 1\nprobability: !mavai-precise-decimal 'unchanged'";
        document["note"] = text.into();
        let yaml = emit_exact_decimals(serde_yaml::to_string(&document).unwrap()).unwrap();
        assert!(
            yaml.contains(&format!("probability: {decimal}\n")),
            "{yaml}"
        );
        let parsed: serde_yaml::Value = serde_yaml::from_str(&yaml).unwrap();
        assert!(parsed["examples"][0]["evidence"]["probability"].is_number());
        assert_eq!(parsed["note"].as_str(), Some(text));
    }
}
