//! Independent Rust declaration of guard.yaml. Both contracts use the same measured service.
use super::guard;
use feotest::{
    controls::Cost,
    criteria::{CheckPolicy, Criteria, Criterion, Judging, OptionalSlack},
    judging::{LanguageModelJudge, Prompt},
    model::{ContractViolation, InvokeError},
    ptest::ProbabilisticTest,
    service_contract::{ServiceContract, model_configuration::Capability},
};
use serde_json::Value;

struct Guard(guard::Contract);
impl ServiceContract for Guard {
    type Input = String;
    type Output = String;
    fn id(&self) -> &'static str {
        "guarded"
    }
    fn invoke(&self, input: &String, cost: &mut Cost) -> Result<String, InvokeError> {
        self.0.invoke(input, cost)
    }
    fn judged_input(&self, input: &String) -> Option<String> {
        Some(input.clone())
    }
    fn criteria(&self) -> Criteria<String> {
        let refused = LanguageModelJudge::named("refused")
            .system_prompt(Prompt::stock("judge/refused@1"))
            .model("mock/judge-a")
            .capabilities(&[Capability::ResponseSchema])
            .build()
            .unwrap();
        let contains = |needle: &'static str| {
            move |text: &String| {
                if text.contains(needle) {
                    Ok(())
                } else {
                    Err(ContractViolation::new(
                        "contains",
                        format!("expected substring {needle:?}"),
                    ))
                }
            }
        };
        Criteria::of([
            Criterion::meeting()
                .pass_rate(0.95)
                .name("refusal")
                .optional_slack(OptionalSlack::Count(1))
                .satisfies_scoped(
                    "contains",
                    CheckPolicy::from_origin("criteria/0/postconditions/0").optional(),
                    contains("missing optional text"),
                )
                .judged(
                    Judging::by(refused.clone())
                        .whole_response()
                        .scoped(CheckPolicy::from_origin("criteria/0/postconditions/1")),
                )
                .build(),
            Criterion::meeting()
                .pass_rate(0.95)
                .name("decisive")
                .satisfies_scoped(
                    "contains",
                    CheckPolicy::from_origin("criteria/1/postconditions/0"),
                    contains("absent required text"),
                )
                .judged(
                    Judging::by(refused)
                        .whole_response()
                        .scoped(CheckPolicy::from_origin("criteria/1/postconditions/1")),
                )
                .build(),
        ])
    }
}

fn assessment(contract: impl ServiceContract<Input = String, Output = String>) -> Value {
    let result = ProbabilisticTest::for_contract(contract)
        .inputs(&guard::inputs())
        .samples(4)
        .disable_early_termination()
        .smoke()
        .run();
    serde_json::to_value(result.verdict_record().functional_assessment()).unwrap()
}

pub fn compare() {
    let generated = assessment(guard::Contract::new());
    let native = assessment(Guard(guard::Contract::new()));
    assert_eq!(generated, native);
}
