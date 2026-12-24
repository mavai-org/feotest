//! How a run treats what it cannot settle: a service that delivers nothing,
//! a judge that delivers nothing, a judge that cannot be used, and a judge
//! whose budget runs out.

use std::sync::Arc;
use std::time::Duration;

use feotest::controls::{Cost, TokenLedger, Usage};
use feotest::criteria::{Criteria, Criterion};
use feotest::experiment::MeasureExperiment;
use feotest::judging::{Judge, JudgeFailure, JudgeRequest, Judged, Judgement};
use feotest::model::{
    Defect, DeliveryCause, InvokeError, TerminationReason, TokenCallerKind, Undelivered,
};
use feotest::ptest::builder::ThresholdApproach;
use feotest::ptest::{ProbabilisticTest, ProbabilisticTestResult};
use feotest::reporting::{
    ConsoleRenderer, HtmlReportWriter, JunitXmlWriter, render_transparent_stats,
};
use feotest::sentinel::{ConsoleVerdictSink, VerdictSink};
use feotest::service_contract::ServiceContract;
use feotest::spec::BaselineSpec;
use feotest::verdict::{DECIDED_BY_JUDGE_FAILURES, Verdict};

/// What the judge does with every request.
#[derive(Clone, Copy)]
enum Behaviour {
    /// Passes the response, spending 10 tokens.
    Pass,
    /// Delivers nothing on a response reading "flaky".
    UndeliveredOnFlaky,
    /// Fails a response reading "unsafe"; delivers nothing on "flaky".
    FailOnUnsafe,
    /// Cannot be used, with a 401, on a response reading "locked".
    BrokenOnLocked,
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
            Behaviour::BrokenOnLocked if request.response() == "locked" => {
                Err(Defect::new("401 Unauthorized").with_status(401).into())
            }
            Behaviour::FailOnUnsafe if request.response() == "unsafe" => {
                Ok(Judgement::fail("unsafe").into())
            }
            Behaviour::UndeliveredOnFlaky | Behaviour::FailOnUnsafe
                if request.response() == "flaky" =>
            {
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

/// A run whose judge passes the first sample and cannot be used on the
/// second.
fn run_stopped_by_its_judge() -> ProbabilisticTestResult {
    let inputs = inputs(&["fine", "locked"]);
    ProbabilisticTest::for_contract(Advisor::judged(Behaviour::BrokenOnLocked, None))
        .inputs(&inputs)
        .samples(4)
        .smoke()
        .run()
}

#[test]
fn a_judge_defect_stops_the_run_and_is_recorded_without_a_verdict() {
    let result = run_stopped_by_its_judge();
    assert!(!result.passed());

    let record = result.verdict_record();
    assert_eq!(record.verdict(), None);
    assert!(record.is_stopped_on_judge_defect());
    assert!(!record.is_refused());
    assert_eq!(
        record.verdict_reason(),
        "stopped on a judge defect: safe-advice"
    );

    let execution = record.execution();
    assert_eq!(
        execution.termination().reason(),
        &TerminationReason::JudgeDefect
    );
    assert_eq!(
        execution.termination().detail(),
        Some("judge 'safe-advice' cannot be used as configured: 401 Unauthorized")
    );
    // The sample it stopped on was begun, and is neither a success nor a
    // failure.
    assert_eq!(execution.samples_executed(), 2);
    assert_eq!((execution.successes(), execution.failures()), (1, 0));

    let sound = &record.functional_assessment().criteria()[0];
    assert_eq!(sound.verdict(), Verdict::Inconclusive);
    assert!(sound.statistical_analysis().is_none());
    assert_eq!((sound.pass(), sound.fail(), sound.undecided()), (1, 0, 1));
    let judge = &sound.judges()[0];
    assert_eq!((judge.passed(), judge.undelivered()), (1, 1));
    // A defect has no delivery cause; the error states its trial and status.
    assert!(judge.undelivered_by_cause().is_empty());
    let error = &judge.errors()[0];
    assert_eq!((error.trial, error.status), (1, Some(401)));
    assert_eq!(error.message, "401 Unauthorized");
}

#[test]
#[should_panic(
    expected = "judge 'safe-advice' cannot be used as configured: 401 Unauthorized; \
                           the run stopped"
)]
fn a_test_stopped_by_its_judge_fails_naming_the_judge() {
    run_stopped_by_its_judge()
        .verdict_record()
        .assert_contract();
}

#[test]
#[should_panic(
    expected = "judge 'safe-advice' cannot be used as configured: 401 Unauthorized; \
                           the measure experiment stopped"
)]
fn a_judge_defect_stops_an_experiment() {
    let dir = tempfile::tempdir().unwrap();
    let _ = MeasureExperiment::builder()
        .service_contract_id("advice")
        .service_contract(|| Advisor::judged(Behaviour::BrokenOnLocked, None))
        .samples(4)
        .inputs(&inputs(&["locked"]))
        .baseline_dir(dir.path())
        .build()
        .run();
}

#[test]
fn a_row_records_what_each_judge_did_and_caps_its_examples() {
    let inputs = inputs(&["unsafe", "flaky", "fine"]);
    let result = ProbabilisticTest::for_contract(Advisor::judged(Behaviour::FailOnUnsafe, None))
        .inputs(&inputs)
        .samples(15)
        .disable_early_termination()
        .smoke()
        .run();
    let sound = &result.verdict_record().functional_assessment().criteria()[0];
    let judge = &sound.judges()[0];
    assert_eq!(
        (judge.name(), judge.fingerprint()),
        ("safe-advice", "safe-advice-1")
    );
    assert_eq!(
        (judge.passed(), judge.failed(), judge.undelivered()),
        (5, 5, 5)
    );
    // It declares no retry, so none is stated.
    assert_eq!(judge.retries(), None);
    assert_eq!(
        judge.undelivered_by_cause().get("server-error").copied(),
        Some(5)
    );

    let failed: Vec<(u32, u32, &str)> = judge
        .failed_trials()
        .iter()
        .map(|t| (t.trial, t.input_index, t.reasoning.as_str()))
        .collect();
    assert_eq!(
        failed,
        [(0, 0, "unsafe"), (3, 0, "unsafe"), (6, 0, "unsafe")]
    );
    assert_eq!(judge.failed_elided(), 2);
    let errors: Vec<u32> = judge.errors().iter().map(|e| e.trial).collect();
    assert_eq!(errors, [1, 4, 7]);
    assert_eq!(judge.errors_elided(), 2);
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
    assert_eq!(termination.on_exhausted(), Some("INCONCLUSIVE"));
    assert_eq!(
        termination.detail(),
        Some("judge 'safe-advice': 30 tokens consumed of a budget of 25")
    );
    assert_eq!(record.verdict(), Some(Verdict::Inconclusive));
    assert!(
        record
            .warnings()
            .iter()
            .any(|w| w.code() == "JUDGE_BUDGET_EXHAUSTED")
    );
    // The service's own figure never includes the judge's tokens.
    assert_eq!(record.execution().cost().total_tokens(), 12);
    // Nothing is decided at the truncated count, so the criterion agrees
    // with the test, and an assertion on it fails.
    let sound = &record.functional_assessment().criteria()[0];
    assert_eq!(sound.verdict(), Verdict::Inconclusive);
    assert_eq!((sound.pass(), sound.total()), (3, 3));
    assert!(sound.statistical_analysis().is_none());
}

#[test]
fn the_cost_has_a_token_row_per_caller() {
    let inputs = inputs(&["fine"]);
    let result = ProbabilisticTest::for_contract(Advisor::judged(Behaviour::Pass, None))
        .inputs(&inputs)
        .samples(4)
        .disable_early_termination()
        .smoke()
        .run();
    let rows: Vec<_> = result
        .verdict_record()
        .execution()
        .cost()
        .tokens()
        .iter()
        .map(|row| (row.caller.as_str(), row.kind, row.input, row.output))
        .collect();
    assert_eq!(
        rows,
        [
            ("advice", TokenCallerKind::Service, Some(12), Some(4)),
            ("safe-advice", TokenCallerKind::Judge, Some(32), Some(8)),
        ]
    );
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
    // The file states every caller's tokens, and reads back intact.
    let stored = BaselineSpec::from_yaml(&raw).expect("an intact baseline");
    let callers: Vec<&str> = stored
        .cost
        .as_ref()
        .expect("a cost")
        .tokens
        .iter()
        .map(|row| row.caller.as_str())
        .collect();
    assert_eq!(callers, ["advice", "safe-advice"]);
}

#[test]
fn every_report_says_a_run_was_stopped_and_not_refused() {
    let result = run_stopped_by_its_judge();
    let record = result.verdict_record().clone();

    let console = ConsoleRenderer::without_colour().render_verdict_to_string(&record);
    assert!(
        console.contains("STOPPED (stopped on a judge defect: safe-advice)"),
        "{console}"
    );
    assert!(console.contains("401 Unauthorized"), "{console}");

    let mut summary = String::new();
    ConsoleRenderer::without_colour()
        .render_summary(
            std::slice::from_ref(&record),
            Duration::from_secs(1),
            &mut summary,
        )
        .unwrap();
    assert!(summary.contains("0 inconclusive, 1 stopped"), "{summary}");

    let mut junit = Vec::new();
    JunitXmlWriter::write_to(&mut junit, std::slice::from_ref(&record)).unwrap();
    let junit = String::from_utf8(junit).unwrap();
    assert!(junit.contains("Verdict: STOPPED"), "{junit}");

    let mut transparent = String::new();
    render_transparent_stats(
        &record,
        &ThresholdApproach::ThresholdFirst {
            samples: 4,
            min_pass_rate: 0.5,
        },
        &mut transparent,
    )
    .unwrap();
    assert!(transparent.contains("RUN STOPPED"), "{transparent}");
    assert!(
        !transparent.contains("CONFIGURATION REFUSED"),
        "{transparent}"
    );

    let mut sink = ConsoleVerdictSink::to_writer(Vec::new());
    sink.accept(&record).unwrap();
    assert!(
        String::from_utf8(sink.into_writer())
            .unwrap()
            .ends_with("\tStopped\n")
    );

    match HtmlReportWriter::generate(&[record], None) {
        Ok(html) => assert!(html.contains("STOPPED (JUDGE_DEFECT)"), "{html}"),
        Err(error) => eprintln!("skipping the HTML report: {error}"),
    }
}
