use feotest::{
    controls::Cost,
    criteria::{Criteria, Criterion},
    model::{ContractViolation, InvokeError, Outcome, ThresholdOrigin},
    service_contract::ServiceContract,
};

pub struct Echo;

fn contains(text: &str, character: char) -> Outcome {
    if text.contains(character) {
        Ok(())
    } else {
        Err(ContractViolation::new(
            "contains",
            format!("expected {character}"),
        ))
    }
}

impl ServiceContract for Echo {
    type Input = String;
    type Output = String;
    fn id(&self) -> &str {
        "measured-echo"
    }
    fn service_name(&self) -> &str {
        "greeter"
    }
    fn invoke(&self, text: &String, cost: &mut Cost) -> Result<String, InvokeError> {
        super::echo(text, cost)
    }
    fn criteria(&self) -> Criteria<String> {
        let requirement = |name, origin, reference: &'static str| {
            Criterion::meeting()
                .pass_rate(0.8)
                .name(name)
                .satisfies("contains", |s: &String| contains(s, 'a'))
                .build()
                .with_threshold_origin(origin)
                .with_contract_ref(reference)
        };
        Criteria::of([
            requirement("normative", ThresholdOrigin::Sla, "Agreement & annex"),
            requirement("policy", ThresholdOrigin::Policy, "Policy B"),
            Criterion::empirical()
                .pass_rate()
                .name("empirical")
                .satisfies("contains", |s: &String| contains(s, 'b'))
                .build(),
        ])
        .with_opportunistic_empirical()
    }
}
