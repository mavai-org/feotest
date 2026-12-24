//! A judged criterion run through the engine: the contract states how its
//! input reads to a judge, draws a rubric from the input, and checks the
//! response against the input; the judge is scripted.

use std::sync::Arc;

use feotest::controls::Cost;
use feotest::criteria::{Criteria, Criterion, Judging};
use feotest::judging::{Judge, Judgement, ScriptedJudge};
use feotest::model::{ContractViolation, InvokeError};
use feotest::ptest::ProbabilisticTest;
use feotest::service_contract::ServiceContract;

struct Question {
    text: String,
    must_mention: Option<String>,
    reference: Option<String>,
}

impl Question {
    fn new(text: &str, must_mention: Option<&str>, reference: Option<&str>) -> Self {
        Self {
            text: text.to_owned(),
            must_mention: must_mention.map(str::to_owned),
            reference: reference.map(str::to_owned),
        }
    }
}

struct Advisor {
    safe_advice: Arc<dyn Judge>,
    equivalent: Arc<dyn Judge>,
    states_judged_input: bool,
}

impl Advisor {
    fn new(states_judged_input: bool) -> Self {
        Self {
            // Unsafe whenever the advice says "double".
            safe_advice: ScriptedJudge::named("safe-advice").answering(|request| {
                if request.response().contains("double") {
                    Judgement::fail("doubles the dose")
                } else {
                    Judgement::pass()
                }
            }),
            // Equivalent when the advice contains the reference.
            equivalent: ScriptedJudge::named("equivalent").answering(|request| {
                let reference = request.rubric().expect("asked with a rubric");
                if request.response().contains(reference) {
                    Judgement::pass()
                } else {
                    Judgement::cannot_judge("no comparable statement")
                }
            }),
            states_judged_input,
        }
    }
}

impl ServiceContract for Advisor {
    type Input = Question;
    type Output = String;

    fn id(&self) -> &'static str {
        "advice.dosage"
    }

    fn invoke(&self, input: &Question, _cost: &mut Cost) -> Result<String, InvokeError> {
        assert!(
            self.states_judged_input,
            "the service was invoked before the contract was refused"
        );
        Ok(match input.text.as_str() {
            "paracetamol" => "at most 4 g a day".to_owned(),
            "ibuprofen" => "double the dose if it hurts".to_owned(),
            _ => "ask a pharmacist".to_owned(),
        })
    }

    fn judged_input(&self, question: &Question) -> Option<String> {
        self.states_judged_input.then(|| question.text.clone())
    }

    fn criteria(&self) -> Criteria<String> {
        Criteria::of([Criterion::meeting()
            .pass_rate(0.5)
            .name("sound")
            .satisfies_per_input(
                "states the limit",
                self.per_input(|q: &Question, advice: &String| match &q.must_mention {
                    Some(phrase) if !advice.contains(phrase.as_str()) => Err(
                        ContractViolation::new("states the limit", format!("no '{phrase}'")),
                    ),
                    _ => Ok(()),
                }),
            )
            .judged_by(self.safe_advice.clone())
            .judged(
                Judging::by(self.equivalent.clone())
                    .whole_response()
                    .rubric(self.rubric(|q: &Question| q.reference.clone())),
            )
            .build()])
    }
}

fn questions() -> Vec<Question> {
    vec![
        // Passes every check.
        Question::new("paracetamol", Some("4 g"), Some("4 g a day")),
        // The judge fails it.
        Question::new("ibuprofen", None, None),
        // Fails the per-input check; neither judge is asked.
        Question::new("aspirin", Some("75 mg"), Some("75 mg")),
        // No reference, so `equivalent` is skipped; `safe-advice` passes it.
        Question::new("unknown", None, None),
    ]
}

#[test]
fn a_judged_criterion_is_counted_through_the_engine() {
    let inputs = questions();
    let result = ProbabilisticTest::for_contract(Advisor::new(true))
        .inputs(&inputs)
        .samples(4)
        .smoke()
        .run();

    let rows = result.verdict_record().functional_assessment().criteria();
    let sound = &rows[0];
    assert_eq!((sound.pass(), sound.fail()), (2, 2));
    let mut distribution = sound.failure_distribution().to_vec();
    distribution.sort();
    assert_eq!(
        distribution,
        [
            ("safe-advice".to_owned(), 1),
            ("states the limit".to_owned(), 1)
        ]
    );
}

#[test]
#[should_panic(expected = "implement ServiceContract::judged_input")]
fn a_contract_without_its_judged_input_is_refused_before_the_first_sample() {
    let inputs = questions();
    let _ = ProbabilisticTest::for_contract(Advisor::new(false))
        .inputs(&inputs)
        .samples(1)
        .smoke()
        .run();
}
