use feotest::{
    controls::Cost,
    criteria::{Criteria, Criterion},
    model::{ContractViolation, InvokeError},
    ptest::ProbabilisticTest,
    service_contract::ServiceContract,
    verdict::Verdict,
};

mod generated {
    include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"));
}

fn echo(input: &str, _: &mut Cost) -> Result<String, InvokeError> {
    Ok(input.to_owned())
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

fn main() {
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
