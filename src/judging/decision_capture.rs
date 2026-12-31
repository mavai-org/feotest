//! Bounded transport and criterion evidence from the same sampled invocation.
use crate::experiment::SampleEvaluation;
use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub struct Exchange {
    pub status: &'static str,
    pub attempts: u32,
    pub usage: Option<(u64, u64)>,
}

pub fn row(
    index: u32,
    criterion_name: &str,
    sample: &SampleEvaluation,
    exchange: Option<Exchange>,
) -> Value {
    let mut outcome;
    let (attempts, usage) = if let Some(failed) = &sample.undelivered {
        outcome = json!({"status":"delivery-failed","cause":failed.cause_label()});
        (failed.attempts(), None)
    } else {
        let call = exchange.expect("expected decision exchange");
        outcome = json!({"status":call.status});
        (
            call.attempts,
            call.usage
                .map(|(i, o)| json!({"inputTokens":i,"outputTokens":o})),
        )
    };
    let criterion = sample
        .results
        .iter()
        .find(|r| r.criterion() == criterion_name)
        .expect("expected measured criterion");
    outcome["passed"] = json!(criterion.passed());
    json!({"inputIndex":index,"elapsedMs":sample.elapsed.as_millis(),
            "outcome":outcome,"attempts":attempts,"usage":usage,"costMicrousd":null})
}
