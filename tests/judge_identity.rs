//! A judge's place in a run's identity: each judge a contract's criteria
//! name is a configuration covariate, `judge:<name>`, valued by its
//! fingerprint. A changed judge fails baseline selection; a changed retry,
//! which the fingerprint leaves out, does not.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use feotest::controls::{Cost, TokenLedger};
use feotest::criteria::{Criteria, Criterion};
use feotest::experiment::MeasureExperiment;
use feotest::judging::{Judge, JudgeFailure, JudgeRequest, Judged, Judgement};
use feotest::model::{ContractViolation, InvokeError};
use feotest::ptest::{ProbabilisticTest, ProbabilisticTestResult};
use feotest::service_contract::ServiceContract;
use feotest::spec::BaselineSpec;
use feotest::verdict::Verdict;

/// A judge whose fingerprint and retry the test chooses, passing every
/// response.
struct Tunable {
    fingerprint: &'static str,
    retry: &'static str,
}

impl Judge for Tunable {
    fn name(&self) -> &'static str {
        "safe-advice"
    }

    fn fingerprint(&self) -> &'static str {
        self.fingerprint
    }

    fn configuration(&self) -> Vec<(String, String)> {
        vec![
            ("model".to_owned(), "haiku".to_owned()),
            ("retry".to_owned(), self.retry.to_owned()),
        ]
    }

    fn judge(&self, _: &JudgeRequest, _: &mut TokenLedger) -> Result<Judged, JudgeFailure> {
        Ok(Judgement::pass().into())
    }
}

/// A service echoing its input, its one criterion judged against the
/// baseline.
struct Advisor {
    judge: Arc<dyn Judge>,
}

impl Advisor {
    fn judged(fingerprint: &'static str, retry: &'static str) -> Self {
        Self {
            judge: Arc::new(Tunable { fingerprint, retry }),
        }
    }
}

impl ServiceContract for Advisor {
    type Input = String;
    type Output = String;

    fn id(&self) -> &'static str {
        "advice"
    }

    fn invoke(&self, input: &String, _: &mut Cost) -> Result<String, InvokeError> {
        Ok(input.clone())
    }

    fn judged_input(&self, input: &String) -> Option<String> {
        Some(input.clone())
    }

    fn criteria(&self) -> Criteria<String> {
        Criteria::of([Criterion::empirical()
            .pass_rate()
            .name("sound")
            .judged_by(Arc::clone(&self.judge))
            .build()])
    }
}

fn inputs() -> Vec<String> {
    vec!["fine".to_owned()]
}

/// Measures the baseline with the given judge; the path it was written to.
fn measure(dir: &Path, fingerprint: &'static str, retry: &'static str) -> PathBuf {
    MeasureExperiment::builder()
        .service_contract_id("advice")
        .service_contract(move || Advisor::judged(fingerprint, retry))
        .samples(100)
        .inputs(&inputs())
        .baseline_dir(dir)
        .build()
        .run()
        .spec_path()
        .expect("written")
        .to_path_buf()
}

fn test(dir: &Path, fingerprint: &'static str, retry: &'static str) -> ProbabilisticTestResult {
    ProbabilisticTest::for_contract(Advisor::judged(fingerprint, retry))
        .inputs(&inputs())
        .samples(20)
        .baseline_dir(dir)
        .run()
}

#[test]
fn measure_records_the_judge_as_a_covariate_and_its_configuration_as_provenance() {
    let dir = tempfile::tempdir().unwrap();
    let path = measure(dir.path(), "aaaaaaaaaaaa", "2 attempts");

    let filename = path.file_name().unwrap().to_string_lossy().into_owned();
    // advice-<binding>-<footprint>-<the judge's covariate hash>.yaml
    let parts: Vec<&str> = filename.trim_end_matches(".yaml").split('-').collect();
    assert_eq!(parts.len(), 4, "{filename}");
    assert_eq!((parts[2].len(), parts[3].len()), (4, 4), "{filename}");

    // The key survives the file: written, read back, integrity checked.
    let stored = BaselineSpec::from_yaml(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        stored
            .covariates
            .get("judge:safe-advice")
            .map(String::as_str),
        Some("aaaaaaaaaaaa")
    );
    assert_eq!(
        stored
            .provenance
            .get("judge:safe-advice:retry")
            .map(String::as_str),
        Some("2 attempts")
    );
    assert_eq!(
        stored
            .provenance
            .get("judge:safe-advice:model")
            .map(String::as_str),
        Some("haiku")
    );
}

#[test]
fn a_changed_judge_retry_still_matches_the_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let _ = measure(dir.path(), "aaaaaaaaaaaa", "2 attempts");

    let result = test(dir.path(), "aaaaaaaaaaaa", "5 attempts");
    let record = result.verdict_record();
    assert!(record.baseline_provenance().is_some());
    assert!(
        record
            .warnings()
            .iter()
            .all(|w| w.code() != "BASELINE_SELECTION_FAILED")
    );
    assert_eq!(record.verdict(), Some(Verdict::Pass));
}

#[test]
fn a_changed_judge_fails_selection_and_the_criterion_is_inconclusive() {
    let dir = tempfile::tempdir().unwrap();
    let _ = measure(dir.path(), "aaaaaaaaaaaa", "2 attempts");

    let result = test(dir.path(), "bbbbbbbbbbbb", "2 attempts");
    let record = result.verdict_record();
    assert!(record.baseline_provenance().is_none());
    let sound = &record.functional_assessment().criteria()[0];
    assert_eq!(sound.verdict(), Verdict::Inconclusive);
    assert_eq!(record.verdict(), Some(Verdict::Inconclusive));
    let notice = record
        .warnings()
        .iter()
        .find(|w| w.code() == "BASELINE_SELECTION_FAILED")
        .expect("a notice");
    assert!(
        notice
            .message()
            .starts_with("judge 'safe-advice' changed since the baseline was measured"),
        "{}",
        notice.message()
    );
    assert!(
        notice
            .message()
            .contains("run the measure experiment again"),
        "{}",
        notice.message()
    );
}

/// The advisor with a stipulated criterion beside the baseline-derived one.
struct Stipulated(Advisor);

impl ServiceContract for Stipulated {
    type Input = String;
    type Output = String;

    fn id(&self) -> &'static str {
        "advice"
    }

    fn invoke(&self, input: &String, cost: &mut Cost) -> Result<String, InvokeError> {
        self.0.invoke(input, cost)
    }

    fn judged_input(&self, input: &String) -> Option<String> {
        self.0.judged_input(input)
    }

    fn criteria(&self) -> Criteria<String> {
        Criteria::of([
            Criterion::empirical()
                .pass_rate()
                .name("sound")
                .judged_by(Arc::clone(&self.0.judge))
                .build(),
            Criterion::meeting()
                .pass_rate(0.5)
                .name("answered")
                .satisfies("is not empty", |response: &String| {
                    if response.is_empty() {
                        Err(ContractViolation::new("is not empty", "empty"))
                    } else {
                        Ok(())
                    }
                })
                .build(),
        ])
    }
}

#[test]
fn a_changed_judge_leaves_a_stipulated_criterion_decided() {
    let dir = tempfile::tempdir().unwrap();
    let _ = measure(dir.path(), "aaaaaaaaaaaa", "2 attempts");

    let contract = Stipulated(Advisor::judged("bbbbbbbbbbbb", "2 attempts"));
    let result = ProbabilisticTest::for_contract(contract)
        .inputs(&inputs())
        .samples(20)
        .baseline_dir(dir.path())
        .run();
    let record = result.verdict_record();
    let verdicts: Vec<Verdict> = record
        .functional_assessment()
        .criteria()
        .iter()
        .map(feotest::verdict::CriterionRow::verdict)
        .collect();
    assert_eq!(verdicts, [Verdict::Inconclusive, Verdict::Pass]);
    assert_eq!(record.verdict(), Some(Verdict::Inconclusive));
}

#[test]
#[should_panic(expected = "the run cannot be sized: judge 'safe-advice' changed")]
fn a_changed_judge_stops_a_run_that_the_baseline_would_size() {
    use feotest::ptest::validation_api::ThresholdApproach;

    let dir = tempfile::tempdir().unwrap();
    let _ = measure(dir.path(), "aaaaaaaaaaaa", "2 attempts");

    let _ = ProbabilisticTest::for_contract(Advisor::judged("bbbbbbbbbbbb", "2 attempts"))
        .inputs(&inputs())
        .approach(ThresholdApproach::ConfidenceFirst {
            confidence: 0.95,
            min_detectable_effect: 0.05,
            power: 0.8,
        })
        .baseline_dir(dir.path())
        .run();
}

#[test]
fn the_verdict_discloses_each_judge_by_its_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let _ = measure(dir.path(), "aaaaaaaaaaaa", "2 attempts");

    let result = test(dir.path(), "aaaaaaaaaaaa", "2 attempts");
    assert!(
        result
            .verdict_record()
            .environment()
            .contains(&("judge:safe-advice".to_owned(), "aaaaaaaaaaaa".to_owned()))
    );
}
