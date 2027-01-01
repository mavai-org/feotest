//! Clean consumer of typed Rust emitted from the shared museum declarations.
use feotest::{
    controls::{Cost, TokenLedger},
    criteria::{CriterionOutcome, Sample},
    experiment::MeasureExperiment,
    judging::{ChoiceConfig, ChoiceJudge, Judge, JudgeRequest},
    model::InvokeError,
    ptest::ProbabilisticTest,
    service_contract::ServiceContract,
};
use std::{cell::Cell, path::Path};
macro_rules! module {
    ($n:ident) => {
        #[allow(dead_code)]
        mod $n {
            include!(concat!(env!("OUT_DIR"), "/choice_", stringify!($n), ".rs"));
        }
    };
}
module!(museum);
module!(qualify);
module!(population);
module!(mixed);
module!(order_0);
module!(order_1);
module!(order_2);
module!(order_3);
thread_local! {static TICKET:Cell<Option<usize>>=const{Cell::new(None)};}
fn desk(_: f64) -> impl Fn(&str, &mut Cost) -> Result<String, InvokeError> {
    |input, _| {
        Ok(TICKET.with(|t| match t.get() {
            None => {
                if input.starts_with("Wann") {
                    "Heute um \"sechs\".\nÀ bientôt!".into()
                } else {
                    "Every Monday.".into()
                }
            }
            Some(i) => {
                t.set(Some(i + 1));
                format!(
                    "sample-{}",
                    [
                        "pass", "fail", "tie", "pass", "pass", "pass", "pass", "pass", "pass",
                        "pass"
                    ][i % 10]
                )
            }
        }))
    }
}
fn rows<C: ServiceContract<Output = String>>(
    c: C,
    inputs: &[C::Input],
) -> Vec<Vec<CriterionOutcome>> {
    let criteria = c.criteria();
    inputs
        .iter()
        .map(|i| {
            let res = c.invoke(i, &mut Cost::new(c.service_name())).unwrap();
            let sample = Sample::new(i, &res).judged_input(c.judged_input(i));
            criteria
                .evaluate_sample(&sample, &mut TokenLedger::new())
                .unwrap()
                .iter()
                .map(|r| r.outcome())
                .collect()
        })
        .collect()
}
fn native() {
    let config = ChoiceConfig {
        provider: "fixture",
        model: "mock/museum-v1",
        question: "agreement",
        instructions: "Assess agreement with the reference.",
        labels: &[
            ("pass", "Conveys the reference answer."),
            ("fail", "Omits or contradicts the reference answer."),
            ("cannot-judge", "Insufficient evidence to assess agreement."),
        ],
        deadline_ms: 30000,
        attempts: 1,
        delay_ms: 0,
    };
    let judge = ChoiceJudge::new("reference-checker", config, 0).unwrap();
    assert_eq!(judge.fingerprint(), "728d7989f7aa");
    let exchanges: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../oracle/corpus/decision-judge/requests.json"
    ))
    .unwrap();
    for i in [0, 3] {
        let e = &exchanges[i]["exchange"];
        let r = JudgeRequest::new(
            e["input"].as_str().unwrap(),
            e["response"].as_str().unwrap(),
        )
        .with_rubric(e["rubric"].as_str().unwrap());
        assert_eq!(
            judge
                .judge(&r, &mut TokenLedger::new())
                .unwrap()
                .judgement()
                .verdict(),
            if i == 0 { "pass" } else { "fail" }
        );
    }
}
fn main() {
    use CriterionOutcome::{Fail, Pass, Undecided};
    let root = std::env::args_os().nth(1).unwrap();
    let root = Path::new(&root);
    native();
    assert_eq!(
        rows(museum::Contract::new(), &museum::inputs()),
        [[Pass], [Fail]]
    );
    assert_eq!(
        rows(qualify::Contract::new(), &qualify::inputs()),
        [[Pass], [Pass]]
    );
    assert_eq!(
        rows(order_0::Contract::new(), &order_0::inputs()),
        [[Fail, Pass]]
    );
    assert_eq!(
        rows(order_1::Contract::new(), &order_1::inputs()),
        [[Undecided]]
    );
    assert_eq!(rows(order_2::Contract::new(), &order_2::inputs()), [[Pass]]);
    assert_eq!(rows(order_3::Contract::new(), &order_3::inputs()), [[Pass]]);
    assert_eq!(
        rows(mixed::Contract::new(), &mixed::inputs()),
        [[Pass, Fail], [Fail, Fail]]
    );
    TICKET.set(Some(0));
    let measured = MeasureExperiment::builder()
        .service_contract_id("museum-hours")
        .service_contract(population::Contract::new)
        .samples(10)
        .inputs(&population::inputs())
        .baseline_dir(root.join("measure"))
        .build()
        .run();
    let row = &measured.spec().statistics.per_criterion.as_ref().unwrap()["agrees"];
    assert_eq!((row.successes, row.failures, row.undecided), (8, 1, 1));
    let measured_latency = measured
        .spec()
        .statistics
        .latency_distribution
        .as_ref()
        .unwrap();
    assert_eq!(measured_latency.latencies_ms.len(), 8);
    assert!(row.normative_judgement.is_none());
    assert_eq!(
        measured.judgements()[0].state(),
        feotest::experiment::JudgementState::Inconclusive
    );
    assert_eq!(measured.judgements()[0].samples(), 10);
    let test = ProbabilisticTest::for_contract(population::Contract::new())
        .samples(10)
        .inputs(&population::inputs())
        .disable_early_termination()
        .run();
    let xml = feotest::reporting::VerdictXmlWriter::write_record(
        test.verdict_record(),
        Some("2027-01-01T10:00:00Z"),
    );
    assert!(xml.contains("decided-by-judge-failures"), "{xml}");
    assert!(xml.contains(r#"<latency successful-samples="8">"#), "{xml}");
    std::fs::write(root.join("verdict.xml"), xml).unwrap();
    let points = population::explore(10, &root.join("explore")).unwrap();
    assert_eq!(points.len(), 2);
    for path in points {
        let point = feotest::spec::explore::ExplorationSpec::from_yaml(
            &std::fs::read_to_string(path).unwrap(),
        )
        .unwrap();
        check_passing_latencies(point.latency.unwrap());
    }
    let path = population::optimize("sweep", 10, &root.join("optimize")).unwrap();
    let sweep = feotest::spec::optimization::OptimizationSpec::from_yaml(
        &std::fs::read_to_string(path).unwrap(),
    )
    .unwrap();
    assert_eq!(sweep.iterations.len(), 2);
    for iteration in sweep.iterations {
        check_passing_latencies(iteration.latency.unwrap());
    }
}

fn check_passing_latencies(latency: feotest::spec::explore::ExplorationLatencyBlock) {
    assert_eq!(latency.total_samples, 10);
    assert_eq!(latency.contributing_samples, 8);
    assert_eq!(latency.sorted_passing_latencies_ms.len(), 8);
}
