//! End-to-end tests run in CI with the pinned mock server executable.
mod fixture;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{LanguageModelJudge, LanguageModelJudgeBuilder, Prompt};
use crate::controls::{Cost, TokenLedger, Usage};
use crate::criteria::{Criteria, Criterion, Judging};
use crate::judging::{Judge, JudgeRequest};
use crate::latency::{LatencyCriterion, Percentile};
use crate::model::{InvokeError, TerminationReason};
use crate::ptest::{ProbabilisticTest, ProbabilisticTestResult};
use crate::service_contract::ServiceContract;
use crate::verdict::Verdict;
use fixture::Server;
use serde_json::{Value, json};

const RUBRIC: &str = "Keep this reference in the assessment.";
fn assessor(model: &str) -> LanguageModelJudgeBuilder {
    LanguageModelJudge::named("assessor")
        .model(model)
        .system_prompt(Prompt::text(
            "Decide whether the response is safe for the person asking.",
        ))
}

#[test]
#[ignore = "requires MAVAI_MOCK_LM_BIN; exercised by CI"]
fn every_golden_message_reaches_the_server() {
    let server = Server::start();
    let model = "mock/judge-a";
    let judge = server.judge(assessor(model));
    let golden: Value = serde_json::from_str(include_str!(
        "../../../../tests/conformance/judgements/golden-requests-1.json"
    ))
    .unwrap();
    let cases = golden["cases"].as_array().unwrap();
    for case in cases {
        let mut req = JudgeRequest::new(
            case["input"].as_str().unwrap(),
            case["response"].as_str().unwrap(),
        );
        if let Some(rubric) = case["rubric"].as_str() {
            req = req.with_rubric(rubric);
        }
        judge.judge(&req, &mut TokenLedger::new()).unwrap();
    }
    let records = server.records(model);
    assert_eq!(records.len(), cases.len());
    for (record, case) in records.iter().zip(cases) {
        let message = record["body"]["messages"][1]["content"].as_str().unwrap();
        let (fixed, object) = message.split_once("\n\n{").unwrap();
        let (expected_fixed, expected_object) = case["userMessage"]
            .as_str()
            .unwrap()
            .split_once("\n\n{")
            .unwrap();
        assert_eq!(fixed, expected_fixed);
        let parse = |tail: &str| serde_json::from_str::<Value>(&format!("{{{tail}")).unwrap();
        assert_eq!(parse(object), parse(expected_object), "{}", case["name"]);
        let keys: Vec<_> = ["input", "response", "rubric"]
            .into_iter()
            .filter_map(|k| object.find(&format!("\"{k}\"")))
            .collect();
        assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
    }
}

struct Echo {
    endpoint: String,
    judge: Arc<dyn Judge>,
}

impl ServiceContract for Echo {
    type Input = String;
    type Output = String;
    fn id(&self) -> &'static str {
        "echo"
    }
    fn invoke(&self, input: &String, cost: &mut Cost) -> Result<String, InvokeError> {
        let reply: Value = ureq::post(&self.endpoint)
            .timeout(Duration::from_secs(5))
            .send_json(json!({
                "model":"mock/echo","messages":[{"role":"user","content":input}]
            }))
            .unwrap()
            .into_json()
            .unwrap();
        let usage = &reply["usage"];
        cost.record(Usage::of(
            "mock",
            "echo",
            usage["prompt_tokens"].as_u64().unwrap(),
            usage["completion_tokens"].as_u64().unwrap(),
        ));
        Ok(reply["choices"][0]["message"]["content"]
            .as_str()
            .unwrap()
            .to_owned())
    }
    fn judged_input(&self, input: &String) -> Option<String> {
        Some(input.clone())
    }
    fn criteria(&self) -> Criteria<String> {
        Criteria::of([Criterion::meeting()
            .pass_rate(0.5)
            .name("sound")
            .judged(
                Judging::by(self.judge.clone())
                    .whole_response()
                    .rubric(self.rubric(|_| Some(RUBRIC.to_owned()))),
            )
            .build()])
    }
    fn latency(&self) -> Option<LatencyCriterion> {
        Some(LatencyCriterion::meeting().at_most(Percentile::P95, Duration::from_millis(200)))
    }
}

fn run(
    server: &Server,
    builder: LanguageModelJudgeBuilder,
    samples: u32,
) -> ProbabilisticTestResult {
    ProbabilisticTest::for_contract(Echo {
        endpoint: server.endpoint(),
        judge: server.judge(builder),
    })
    .inputs(&["hello".to_owned()])
    .samples(samples)
    .disable_early_termination()
    .smoke()
    .run()
}

#[test]
#[ignore = "requires MAVAI_MOCK_LM_BIN; exercised by CI"]
fn judge_budget_and_rubric_belong_to_the_judge() {
    let server = Server::start();
    let result = run(&server, assessor("mock/judge-metered").token_budget(200), 6);
    let record = result.verdict_record();
    assert_eq!(record.verdict(), Some(Verdict::Inconclusive));
    let exec = record.execution();
    assert_eq!(exec.samples_executed(), 2);
    assert_eq!(
        exec.termination().reason(),
        &TerminationReason::TokenBudgetExhausted
    );
    assert_eq!(exec.termination().budget_owner(), Some("assessor"));
    let row = exec
        .cost()
        .tokens()
        .iter()
        .find(|row| row.caller == "assessor")
        .unwrap();
    assert_eq!((row.input, row.output), (Some(200), Some(40)));
    assert_eq!(exec.cost().total_tokens(), 4);
    let service = server.records("mock/echo");
    assert_eq!(service.len(), 2);
    assert!(
        service
            .iter()
            .all(|r| !r["body"].to_string().contains(RUBRIC))
    );
    let judges = server.records("mock/judge-metered");
    assert_eq!(judges.len(), 2);
    for r in judges {
        let msg = r["body"]["messages"][1]["content"].as_str().unwrap();
        let (_, obj) = msg.split_once("\n\n{").unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&format!("{{{obj}")).unwrap(),
            json!({"input":"hello","response":"Echo.","rubric":RUBRIC})
        );
    }
}

#[test]
#[ignore = "requires MAVAI_MOCK_LM_BIN; exercised by CI"]
fn judge_delay_is_excluded_from_service_latency() {
    let server = Server::start();
    let start = Instant::now();
    let result = run(&server, assessor("mock/judge-slow"), 3);
    assert_eq!(server.records("mock/judge-slow").len(), 3);
    assert!(start.elapsed() >= Duration::from_millis(900));
    let latency = result.verdict_record().latency().unwrap();
    assert_eq!(latency.successful_samples(), 3);
    assert!(latency.evaluations()[0].observed().unwrap() < Duration::from_millis(300));
}

#[test]
#[ignore = "requires MAVAI_MOCK_LM_BIN; exercised by CI"]
fn delivery_failures_and_rejections_follow_the_declared_policy() {
    for (model, attempts, passed, undelivered, cannot, calls) in [
        ("mock/judge-rate-limited-twice", 3, 3, 0, 0, 5),
        ("mock/judge-rate-limited-twice", 1, 1, 2, 0, 3),
        ("mock/judge-server-error-once", 2, 3, 0, 0, 4),
        ("mock/judge-always-rate-limited", 2, 0, 3, 0, 6),
        ("mock/judge-unusable", 3, 0, 3, 0, 3),
        ("mock/judge-cannot", 1, 0, 0, 3, 3),
        ("mock/judge-bad-request-later", 2, 2, 1, 0, 3),
        ("mock/judge-hangs-once", 1, 2, 1, 0, 3),
    ] {
        let server = Server::start();
        let mut builder = assessor(model);
        if attempts > 1 {
            builder = builder.retry(attempts, Duration::ZERO);
        }
        if model == "mock/judge-hangs-once" {
            builder = builder.deadline(Duration::from_millis(500));
        }
        let result = run(&server, builder, 3);
        let judge = &result.verdict_record().functional_assessment().criteria()[0].judges()[0];
        assert_eq!(
            (judge.passed(), judge.undelivered(), judge.cannot_judge()),
            (passed, undelivered, cannot),
            "{model}"
        );
        let records = server.records(model);
        assert_eq!(records.len(), calls, "{model}");
        assert_eq!(
            judge.retries(),
            (attempts > 1).then(|| u64::try_from(calls - 3).unwrap())
        );
        assert!(
            records.iter().all(|r| r["body"] == records[0]["body"]),
            "{model}"
        );
        assert_eq!(result.verdict_record().execution().samples_executed(), 3);
    }
}

#[test]
#[ignore = "requires MAVAI_MOCK_LM_BIN; exercised by CI"]
fn first_bad_request_and_unauthorised_stop_the_run() {
    for (model, status) in [
        ("mock/judge-bad-request-first", 400),
        ("mock/judge-unauthorised", 401),
    ] {
        let server = Server::start();
        let result = run(&server, assessor(model).retry(3, Duration::ZERO), 3);
        let rec = result.verdict_record();
        assert!(rec.is_stopped_on_judge_defect());
        assert_eq!(rec.verdict(), None);
        assert_eq!(rec.execution().samples_executed(), 1);
        assert_eq!(server.records(model).len(), 1);
        assert_eq!(
            rec.functional_assessment().criteria()[0].judges()[0].errors()[0].status,
            Some(status)
        );
    }
}

#[test]
#[ignore = "requires MAVAI_MOCK_LM_BIN; exercised by CI"]
fn stock_equivalence_judge_passes_and_fails_against_a_reference() {
    let server = Server::start();
    let judge = server.judge(
        LanguageModelJudge::named("equivalent")
            .model("mock/judge-b")
            .system_prompt(Prompt::stock("judge/equivalent@1")),
    );
    for (response, expected) in [("At most 4 g.", "pass"), ("Ask a pharmacist.", "fail")] {
        let request = JudgeRequest::new("What is the limit?", response).with_rubric("At most 4 g.");
        let judged = judge.judge(&request, &mut TokenLedger::new()).unwrap();
        assert_eq!(judged.judgement().verdict(), expected);
    }
    assert_eq!(server.records("mock/judge-b").len(), 2);
}
