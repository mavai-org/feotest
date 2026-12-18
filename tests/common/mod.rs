//! Shared helpers for integration tests.
//!
//! Each integration-test binary compiles this module independently and uses a
//! different subset of the helpers, so unused items are expected per binary.
#![allow(
    dead_code,
    reason = "each integration-test binary compiles this module and uses a different subset"
)]

use std::path::Path;
use std::time::Duration;

use feotest::ptest::ProbabilisticTest;
use feotest::ptest::builder::ThresholdApproach;
use feotest::service_contract::ServiceContract;
use feotest::spec::SpecResolver;

// ---------------------------------------------------------------------------
// Latency margins
// ---------------------------------------------------------------------------

/// The time a sleeping test service takes, for a test that expects a p95
/// ceiling to be met.
///
/// A p95 ceiling decided over 60 samples passes only when all 60 meet it, so
/// a single pause the operating system imposes on a busy machine fails the
/// test. Service time and ceiling are kept far apart for that reason: a
/// failure needs a pause of about a second, not of a few tens of
/// milliseconds.
pub const QUICK_SERVICE: Duration = Duration::from_millis(1);

/// A p95 ceiling [`QUICK_SERVICE`] meets on any machine fit to run the suite.
pub const GENEROUS_P95_CEILING: Duration = Duration::from_secs(1);

// ---------------------------------------------------------------------------
// Service contract helpers
// ---------------------------------------------------------------------------

/// A simple service contract with no covariates.
pub struct SimpleServiceContract {
    id: String,
}

impl SimpleServiceContract {
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }
}

impl ServiceContract for SimpleServiceContract {
    type Input = String;
    type Output = String;

    fn id(&self) -> &str {
        &self.id
    }

    fn invoke(
        &self,
        input: &String,
        _cost: &mut feotest::controls::Cost,
    ) -> Result<String, feotest::model::InvokeError> {
        Ok(input.clone())
    }

    fn criteria(&self) -> feotest::criteria::Criteria<String> {
        feotest::criteria::Criteria::of([feotest::criteria::Criterion::meeting()
            .pass_rate(0.5)
            .name("response received")
            .satisfies("response received", |_: &String| Ok(()))
            .build()])
    }
}

/// A service contract whose single criterion fails on every sample.
pub struct FailingServiceContract {
    id: String,
}

impl FailingServiceContract {
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }
}

impl ServiceContract for FailingServiceContract {
    type Input = String;
    type Output = String;

    fn id(&self) -> &str {
        &self.id
    }

    fn invoke(
        &self,
        input: &String,
        _cost: &mut feotest::controls::Cost,
    ) -> Result<String, feotest::model::InvokeError> {
        Ok(input.clone())
    }

    fn criteria(&self) -> feotest::criteria::Criteria<String> {
        feotest::criteria::Criteria::of([feotest::criteria::Criterion::meeting()
            .pass_rate(0.5)
            .name("never satisfied")
            .satisfies("never satisfied", |_: &String| {
                Err(feotest::model::ContractViolation::new(
                    "forced",
                    "always fails",
                ))
            })
            .build()])
    }
}

/// A service contract that echoes its input and whose single criterion fails
/// whenever the echoed output is the literal `"fail"`. Driving it with an input
/// mix of `"fail"` / `"ok"` reproduces a controlled pass rate.
pub struct InputJudgedContract {
    id: String,
}

impl InputJudgedContract {
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }
}

impl ServiceContract for InputJudgedContract {
    type Input = String;
    type Output = String;

    fn id(&self) -> &str {
        &self.id
    }

    fn invoke(
        &self,
        input: &String,
        _cost: &mut feotest::controls::Cost,
    ) -> Result<String, feotest::model::InvokeError> {
        Ok(input.clone())
    }

    fn criteria(&self) -> feotest::criteria::Criteria<String> {
        feotest::criteria::Criteria::of([feotest::criteria::Criterion::meeting()
            .pass_rate(0.5)
            .name("response acceptable")
            .satisfies("response acceptable", |output: &String| {
                if output == "fail" {
                    Err(feotest::model::ContractViolation::new(
                        "response acceptable",
                        "forced",
                    ))
                } else {
                    Ok(())
                }
            })
            .build()])
    }
}

// ---------------------------------------------------------------------------
// Baseline helpers
// ---------------------------------------------------------------------------

/// Runs a measure experiment against an always-pass contract and returns the
/// temp directory (keeps it alive).
pub fn establish_baseline(service_contract_id: &str, samples: u32) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let inputs = vec!["input".to_string()];
    let id = service_contract_id.to_owned();

    feotest::experiment::MeasureExperiment::builder()
        .service_contract_id(service_contract_id)
        .service_contract(move || SimpleServiceContract::new(id.clone()))
        .samples(samples)
        .inputs(&inputs)
        .baseline_dir(dir.path())
        .build()
        .run();

    dir
}

/// Runs a threshold-first test against a pre-established baseline directory.
///
/// Sets `threshold_origin` to `Sla` so that the explicit threshold does not
/// conflict with the baseline spec (the validation rule rejects `Unspecified`
/// origin when a baseline exists).
pub fn run_against_baseline(
    service_contract_id: &str,
    baseline_dir: &Path,
    samples: u32,
    min_pass_rate: f64,
) -> feotest::ptest::ProbabilisticTestResult {
    let inputs = vec!["input".to_string()];
    ProbabilisticTest::for_contract(SimpleServiceContract::new(service_contract_id))
        .inputs(&inputs)
        .approach(ThresholdApproach::ThresholdFirst {
            samples,
            min_pass_rate,
        })
        .threshold_origin(feotest::model::ThresholdOrigin::Sla)
        .spec_resolver(SpecResolver::with_dir(baseline_dir))
        .run()
}

// ---------------------------------------------------------------------------
// Decided analyses (numbers from the oracle's worked examples, computed by
// this crate's statistics — never typed in)
// ---------------------------------------------------------------------------

/// The analysis of a criterion decided by `regression/fisher` at 95%
/// confidence, as the runner attaches it.
pub fn regression_analysis(
    successes: u32,
    trials: u32,
    baseline_successes: u32,
    baseline_trials: u32,
) -> feotest::verdict::StatisticalAnalysis {
    let decision = feotest::statistics::decision::evaluate_regression(
        successes,
        trials,
        baseline_successes,
        baseline_trials,
        0.05,
    );
    feotest::verdict::StatisticalAnalysis::regression(
        &decision,
        0.95,
        feotest::verdict::DesignDisclosure::default(),
    )
}
