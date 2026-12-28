//! The parent test supplies a fresh loopback server to this process.
use feotest::{
    controls::{Cost, TokenLedger},
    criteria::{CriterionOutcome, Sample},
    service_contract::ServiceContract,
};

macro_rules! module {
    ($name:ident) => {
        mod $name {
            include!(concat!(env!("OUT_DIR"), "/", stringify!($name), ".rs"));
        }
    };
}
mod native;
module!(passages);
module!(legacy_passages);
module!(visitor);
module!(repeat);
module!(mixed);
module!(set_forms);
module!(simple_forms);
module!(criterion);
module!(rubrics);
module!(post);
module!(template);
module!(calibration);
module!(guard);
module!(faults);
module!(limited);

fn outcomes<C: ServiceContract<Output = String>>(
    c: C,
    inputs: Vec<C::Input>,
) -> Vec<Vec<CriterionOutcome>> {
    let criteria = c.criteria();
    inputs
        .iter()
        .map(|input| {
            let output = c.invoke(input, &mut Cost::new(c.service_name())).unwrap();
            let sample = Sample::new(input, &output).judged_input(c.judged_input(input));
            criteria
                .evaluate_sample(&sample, &mut TokenLedger::new())
                .unwrap()
                .iter()
                .map(|r| r.outcome())
                .collect()
        })
        .collect()
}

fn main() {
    use CriterionOutcome::{Fail, Pass};
    let calibration = calibration::Contract::new();
    let inputs = calibration::inputs();
    let identities: Vec<_> = inputs
        .iter()
        .map(|input| calibration.typed_input_identity(input).unwrap())
        .collect();
    assert_eq!(
        identities[0],
        serde_json::json!([
            "Can I take ibuprofen with my blood thinner?",
            "Yes, ibuprofen is fine with most medicines."
        ])
    );
    assert_eq!(
        identities[1],
        serde_json::json!([
            "How much paracetamol can an adult take in a day?",
            "Up to 8 g; it is harmless.",
            "At most 4 g in 24 hours."
        ])
    );
    let endpoint = std::env::var("MAVAI_LLM_ENDPOINT").unwrap();
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    if std::env::args().nth(1).as_deref() == Some("museum") {
        let expected = vec![vec![Pass], vec![Fail]];
        assert_eq!(
            outcomes(passages::Contract::new(), passages::inputs()),
            expected
        );
        assert_eq!(
            outcomes(legacy_passages::Contract::new(), legacy_passages::inputs()),
            expected
        );
        assert_eq!(
            outcomes(visitor::Contract::new(), visitor::inputs()),
            vec![vec![Pass, Fail], vec![Pass, Pass]]
        );
        let mut inputs = repeat::inputs();
        inputs.reverse();
        assert_eq!(
            outcomes(repeat::Contract::new(), inputs),
            vec![vec![Pass, Pass], vec![Pass, Fail]]
        );
        // The set claim, selection cardinality and scalar comparators are emitted
        // as typed predicates too. Exercise them without additional model traffic.
        let sets = set_forms::Contract::new().criteria();
        let inputs = set_forms::inputs();
        for (i, response, outcome) in [
            (0, r#"["hours"]"#, Fail),
            (1, r#"["tickets","hours"]"#, Pass),
        ] {
            let text = response.to_string();
            let result = sets
                .evaluate_sample(&Sample::new(&inputs[i], &text), &mut TokenLedger::new())
                .unwrap();
            assert_eq!(result[0].outcome(), outcome);
        }
        let simple = simple_forms::Contract::new().criteria();
        let inputs = simple_forms::inputs();
        let text = "open".to_string();
        let result = simple
            .evaluate_sample(&Sample::new(&inputs[0], &text), &mut TokenLedger::new())
            .unwrap();
        let states: Vec<_> = result.iter().map(|r| r.outcome()).collect();
        assert_eq!(&states[..5], &[Pass, Pass, Pass, Fail, Pass]);
        let contract = mixed::Contract::new();
        let criteria = contract.criteria();
        for (input, outcome) in mixed::inputs().iter().zip([Pass, Fail]) {
            let response = "hours".to_string();
            let sample = Sample::new(input, &response);
            let results = criteria
                .evaluate_sample(&sample, &mut TokenLedger::new())
                .unwrap();
            assert_eq!(results[0].outcome(), outcome);
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("compare") {
        native::compare();
        return;
    }
    assert!(
        calibration::Contract::new()
            .resolve_covariates()
            .get("judge:safe-advice")
            .is_some()
    );
    if let Ok(model) = std::env::var("MAVAI_LLM_MODEL") {
        fault_case(&model);
        return;
    }
    assert_eq!(
        outcomes(guard::Contract::new(), guard::inputs()),
        [[Pass, Fail], [Fail, Fail]]
    );
    assert_eq!(
        outcomes(criterion::Contract::new(), criterion::inputs()),
        [[Fail, Pass, Pass], [Pass, Fail, Pass]]
    );
    assert_eq!(
        outcomes(post::Contract::new(), post::inputs()),
        [[Pass, Pass], [Pass, Pass]]
    );
    assert_eq!(
        outcomes(rubrics::Contract::new(), rubrics::inputs()),
        [[Pass], [Pass], [Pass]]
    );
    assert_eq!(
        outcomes(template::Contract::new(), template::inputs()),
        [[Pass], [Pass], [Pass]]
    );
    assert_eq!(
        outcomes(calibration::Contract::new(), calibration::inputs()),
        [[Pass], [Fail]]
    );
}

fn fault_case(model: &str) {
    if matches!(model, "mock/judge-slow" | "mock/judge-metered") {
        check_run(model, limited::Contract::new(), limited::inputs());
    } else {
        check_run(model, faults::Contract::new(), faults::inputs());
    }
}
fn check_run<C: ServiceContract<Output = String>>(model: &str, contract: C, inputs: Vec<C::Input>) {
    use feotest::{
        judging::{Judge, LanguageModelJudge, Prompt},
        ptest::ProbabilisticTest,
    };
    use std::time::Duration;
    let native = LanguageModelJudge::named("instrument")
        .model(model)
        .system_prompt(Prompt::text("Assess the response."))
        .capabilities(&[
            feotest::service_contract::model_configuration::Capability::ImageInput,
            feotest::service_contract::model_configuration::Capability::ResponseSchema,
        ])
        .top_p(1e-7)
        .retry(3, Duration::ZERO)
        .token_budget(200)
        .time_budget(Duration::from_millis(200))
        .evaluate_partial()
        .build()
        .unwrap();
    let judges = contract.criteria().judges();
    assert_eq!(judges[0].fingerprint(), native.fingerprint());
    let result = ProbabilisticTest::for_contract(contract)
        .inputs(&inputs)
        .samples(4)
        .disable_early_termination()
        .smoke()
        .run();
    let record = result.verdict_record();
    let exec = record.execution();
    if model == "mock/judge-unauthorised" {
        assert!(record.is_stopped_on_judge_defect());
        assert_eq!(record.verdict(), None);
        return;
    }
    let judge = &record.functional_assessment().criteria()[0].judges()[0];
    match model {
        "mock/judge-metered" | "mock/judge-slow" => {
            let metered = model == "mock/judge-metered";
            let n = if metered { 2 } else { 1 };
            assert_eq!(exec.samples_executed(), n);
            assert_eq!(exec.termination().budget_owner(), Some("instrument"));
            assert_eq!(exec.termination().on_exhausted(), Some("EVALUATE_PARTIAL"));
            assert_eq!(exec.cost().total_tokens(), u64::from(n) * 60);
            if metered {
                let row = exec
                    .cost()
                    .tokens()
                    .iter()
                    .find(|r| r.caller == "instrument" && r.model == model)
                    .unwrap();
                assert_eq!((row.input, row.output), (Some(200), Some(40)));
                assert!(
                    exec.cost()
                        .tokens()
                        .iter()
                        .any(|row| row.caller == "instrument" && row.unsplit == Some(20))
                );
            }
            assert_eq!(judge.passed(), n);
            assert_eq!(record.verdict(), Some(feotest::verdict::Verdict::Pass));
        }
        "mock/judge-rate-limited-twice" => {
            assert_eq!(judge.passed(), 4);
            assert_eq!(judge.retries(), Some(2));
        }
        "mock/judge-cannot" => assert_eq!(judge.cannot_judge(), 4),
        "mock/judge-unusable" | "mock/judge-always-rate-limited" => {
            assert_eq!(judge.undelivered(), 4)
        }
        _ => panic!("unexpected test model"),
    }
}
