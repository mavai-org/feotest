use feotest::{
    controls::{Cost, Usage},
    criteria::{Criteria, Criterion},
    model::{ContractViolation, Defect, DeliveryCause, InvokeError, Undelivered},
    ptest::ProbabilisticTest,
    service_contract::ServiceContract,
    verdict::Verdict,
};

mod generated {
    include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"));
}

fn echo(input: &str, cost: &mut Cost) -> Result<String, InvokeError> {
    cost.record(Usage::unsplit(1));
    match input {
        "unavailable" => Err(Undelivered::delivery(DeliveryCause::ServerError, "busy").into()),
        "misconfigured" => Err(Defect::new("invalid configuration").into()),
        text => Ok(text.to_owned()),
    }
}

struct Native;

impl ServiceContract for Native {
    type Input = String;
    type Output = String;

    fn id(&self) -> &'static str {
        "polite-greeting"
    }
    fn service_name(&self) -> &'static str {
        "greeter"
    }
    fn invoke(&self, input: &String, cost: &mut Cost) -> Result<String, InvokeError> {
        echo(input, cost)
    }
    fn criteria(&self) -> Criteria<String> {
        Criteria::of([Criterion::meeting()
            .pass_rate(0.8)
            .name("polite")
            .satisfies("contains", |response: &String| {
                if response.contains("hello") {
                    Ok(())
                } else {
                    Err(ContractViolation::new(
                        "contains",
                        "expected substring \"hello\"",
                    ))
                }
            })
            .build()])
    }
}

#[derive(Debug, PartialEq)]
struct Observed {
    verdict: Verdict,
    criterion: String,
    passed: u32,
    failed: u32,
    failures: Vec<(String, u32)>,
}

fn observe(
    contract: impl ServiceContract<Input = String, Output = String>,
    inputs: &[String],
) -> Observed {
    let result = ProbabilisticTest::for_contract(contract)
        .inputs(inputs)
        .samples(100)
        .run();
    let record = result.verdict_record();
    let [row] = record.functional_assessment().criteria() else {
        panic!("expected one criterion")
    };
    Observed {
        verdict: row.verdict(),
        criterion: row.name().to_owned(),
        passed: row.pass(),
        failed: row.fail(),
        failures: row.failure_distribution().to_vec(),
    }
}

// Make the compiled criterion observable one input at a time for the
// differential test, independently of the runner's sampling policy.
fn print_sample_results() {
    use feotest::criteria::CriterionTarget;
    let criteria = generated::Contract.criteria();
    let targets = criteria.targets();
    let [(name, CriterionTarget::NormativeRate(rate))] = targets.as_slice() else {
        panic!("expected one normative criterion");
    };
    println!("{name} {rate}");
    for input in generated::inputs() {
        let output = generated::Contract
            .invoke(&input, &mut Cost::new("consumer"))
            .unwrap();
        let results = criteria.evaluate(&output, None);
        println!("{}", results[0].passed());
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--sample-results") {
        print_sample_results();
        return;
    }
    for text in ["delivered", "unavailable", "misconfigured"] {
        let mut direct = Cost::new("consumer");
        let mut compiled = Cost::new("consumer");
        assert_eq!(
            generated::Contract.invoke(&text.to_string(), &mut compiled),
            echo(text, &mut direct)
        );
        assert_eq!(compiled.tokens_recorded(), 1);
    }
    let inputs = generated::inputs();
    assert_eq!(generated::Contract.id(), Native.id());
    assert_eq!(generated::Contract.service_name(), Native.service_name());
    assert_eq!(
        generated::Contract.resolve_covariates().entries(),
        &[("serviceType".into(), "local-echo".into())]
    );
    let observed = observe(generated::Contract, &inputs);
    assert_eq!(observed, observe(Native, &inputs));
    println!(
        "{} {} {}",
        observed.verdict, observed.passed, observed.failed
    );
}
