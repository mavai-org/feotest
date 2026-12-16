//! How a run treats what it cannot settle: a service that delivers nothing,
//! a judge that delivers nothing, a judge that cannot be used, and a judge
//! whose budget runs out.

use std::sync::Arc;

use feotest::controls::{Cost, TokenLedger, Usage};
use feotest::criteria::{Criteria, Criterion};
use feotest::experiment::MeasureExperiment;
use feotest::judging::{Judge, JudgeFailure, JudgeRequest, Judged, Judgement};
use feotest::model::{Defect, DeliveryCause, InvokeError, TerminationReason, Undelivered};
use feotest::ptest::ProbabilisticTest;
use feotest::service_contract::ServiceContract;
use feotest::verdict::{DECIDED_BY_JUDGE_FAILURES, Verdict};

/// What the judge does with every request.
#[derive(Clone, Copy)]
enum Behaviour {
    /// Passes the response, spending 10 tokens.
    Pass,
    /// Delivers nothing on a response reading "flaky".
    UndeliveredOnFlaky,
    /// Cannot be used at all.
    Broken,
}

struct Scripted {
    behaviour: Behaviour,
    budget: Option<u64>,
}

impl Judge for Scripted {
    fn name(&self) -> &'static str {
        "safe-advice"
    }

    fn fingerprint(&self) -> &'static str {
        "safe-advice-1"
    }

    fn token_budget(&self) -> Option<u64> {
        self.budget
    }

    fn judge(
        &self,
        request: &JudgeRequest,
        tokens: &mut TokenLedger,
    ) -> Result<Judged, JudgeFailure> {
        match self.behaviour {
            Behaviour::Broken => Err(Defect::new("401 Unauthorized").into()),
            Behaviour::UndeliveredOnFlaky if request.response() == "flaky" => {
                Err(Undelivered::delivery(DeliveryCause::ServerError, "503").into())
            }
            _ => {
                tokens.record("safe-advice", Usage::of("anthropic", "haiku", 8, 2));
                Ok(Judgement::pass().into())
            }
        }
    }
}

/// A service whose answer, or failure, is the input itself.
struct Advisor {
    judge: Option<Arc<dyn Judge>>,
    zero_failures: bool,
}

impl Advisor {
    fn unjudged() -> Self {
        Self {
            judge: None,
            zero_failures: false,
        }
    }

    fn judged(behaviour: Behaviour, budget: Option<u64>) -> Self {
        Self {
            judge: Some(Arc::new(Scripted { behaviour, budget })),
            zero_failures: false,
        }
    }

    const fn with_zero_failures(mut self) -> Self {
        self.zero_failures = true;
        self
    }
}

impl ServiceContract for Advisor {
    type Input = String;
    type Output = String;

    fn id(&self) -> &'static str {
        "advice"
    }

    fn invoke(&self, input: &String, cost: &mut Cost) -> Result<String, InvokeError> {
        cost.record(Usage::of("openai", "small", 3, 1));
        match input.as_str() {
            "503" => Err(Undelivered::delivery(DeliveryCause::ServerError, "busy")
                .with_status(503)
                .into()),
            "429" => Err(
                Undelivered::delivery(DeliveryCause::RateLimited, "slow down")
                    .with_status(429)
                    .into(),
            ),
            "401" => Err(Defect::new("401 Unauthorized").into()),
            other => Ok(other.to_owned()),
        }
    }

    fn judged_input(&self, input: &String) -> Option<String> {
        Some(input.clone())
    }

    fn criteria(&self) -> Criteria<String> {
        let criterion = if self.zero_failures {
            Criterion::meeting().zero_failures().name("sound")
        } else {
            Criterion::meeting().pass_rate(0.5).name("sound")
        };
        let criterion = match &self.judge {
            Some(judge) => criterion.judged_by(Arc::clone(judge)).build(),
            None => criterion
                .satisfies("non-empty", |answer: &String| {
                    if answer.is_empty() {
                        Err(feotest::model::ContractViolation::new("non-empty", "empty"))
                    } else {
                        Ok(())
                    }
                })
                .build(),
        };
        Criteria::of([criterion])
    }
}

fn inputs(of: &[&str]) -> Vec<String> {
    of.iter().map(|&s| s.to_owned()).collect()
}

#[test]
fn a_service_that_delivers_nothing_fails_the_sample_with_its_cause_and_the_run_goes_on() {
    let inputs = inputs(&["fine", "503", "429", "fine"]);
    let result = ProbabilisticTest::for_contract(Advisor::unjudged())
        .inputs(&inputs)
        .samples(8)
        .smoke()
        .run();

    let record = result.verdict_record();
    assert_eq!(record.execution().samples_executed(), 8);
    let sound = &record.functional_assessment().criteria()[0];
    assert_eq!((sound.pass(), sound.fail()), (4, 4));
    let mut distribution = sound.failure_distribution().to_vec();
    distribution.sort();
    assert_eq!(
        distribution,
        [
            ("undelivered: rate-limited".to_owned(), 2),
            ("undelivered: server-error".to_owned(), 2),
        ]
    );
}

#[test]
#[should_panic(expected = "service invocation aborted the run: 401 Unauthorized")]
fn a_service_defect_still_stops_the_run() {
    let inputs = inputs(&["fine", "401"]);
    let _ = ProbabilisticTest::for_contract(Advisor::unjudged())
        .inputs(&inputs)
        .samples(4)
        .smoke()
        .run();
}

#[test]
#[should_panic(
    expected = "judge 'safe-advice' cannot be used as configured: 401 Unauthorized; \
                           the run stopped"
)]
fn a_judge_defect_stops_the_run_and_names_the_judge() {
    let inputs = inputs(&["fine"]);
    let _ = ProbabilisticTest::for_contract(Advisor::judged(Behaviour::Broken, None))
        .inputs(&inputs)
        .samples(4)
        .smoke()
        .run();
}

#[test]
fn trials_a_judge_left_undecided_are_decided_both_ways() {
    // No trial failed and two were undecided: counted as fails, the
    // zero-failures criterion fails; counted as passes, it passes.
    let inputs = inputs(&["fine", "flaky"]);
    let result = ProbabilisticTest::for_contract(
        Advisor::judged(Behaviour::UndeliveredOnFlaky, None).with_zero_failures(),
    )
    .inputs(&inputs)
    .samples(4)
    .smoke()
    .run();

    let sound = &result.verdict_record().functional_assessment().criteria()[0];
    assert_eq!((sound.pass(), sound.fail(), sound.undecided()), (2, 0, 2));
    assert_eq!(sound.verdict(), Verdict::Inconclusive);
    assert_eq!(sound.cause(), Some(DECIDED_BY_JUDGE_FAILURES));
}

#[test]
fn a_judge_whose_budget_runs_out_makes_the_verdict_inconclusive_and_is_named() {
    // Ten judge tokens a sample against a budget of 25: three samples run.
    let inputs = inputs(&["fine"]);
    let result = ProbabilisticTest::for_contract(Advisor::judged(Behaviour::Pass, Some(25)))
        .inputs(&inputs)
        .samples(10)
        .smoke()
        .run();

    let record = result.verdict_record();
    let termination = record.execution().termination();
    assert_eq!(record.execution().samples_executed(), 3);
    assert_eq!(
        termination.reason(),
        &TerminationReason::TokenBudgetExhausted
    );
    assert_eq!(termination.budget_owner(), Some("safe-advice"));
    assert_eq!(record.verdict(), Some(Verdict::Inconclusive));
    assert!(
        record
            .warnings()
            .iter()
            .any(|w| w.code() == "JUDGE_BUDGET_EXHAUSTED")
    );
    // The service's own figure never includes the judge's tokens.
    assert_eq!(record.execution().cost().total_tokens(), 12);
}

#[test]
fn measure_records_the_undecided_trials_apart() {
    let dir = tempfile::tempdir().unwrap();
    let inputs = inputs(&["fine", "flaky", "fine"]);
    let result = MeasureExperiment::builder()
        .service_contract_id("advice")
        .service_contract(|| Advisor::judged(Behaviour::UndeliveredOnFlaky, None))
        .samples(30)
        .inputs(&inputs)
        .baseline_dir(dir.path())
        .build()
        .run();

    let statistics = &result.spec().statistics;
    assert_eq!(
        (
            statistics.successes,
            statistics.failures,
            statistics.undecided
        ),
        (20, 0, 10)
    );
    let raw = std::fs::read_to_string(result.spec_path().expect("written")).unwrap();
    assert!(raw.contains("undecided: 10"));
}
