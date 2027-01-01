//! Emitter conformance for the verdict XML interchange.
//!
//! The verdict XML this crate emits is validated against the vendored copy
//! of the published family schema
//! (`tests/conformance/interchange/verdict-1.13.xsd`, pinned per family
//! schema release) — not merely against this crate's own snapshots, which
//! could drift together with the emitter. The records validated come from
//! the production run path wherever the shape can be produced by a run: a
//! decided record naming its rules, a record with a saturated latency
//! evaluation, a record with an explicit latency requirement, zero-failures
//! records that pass and fail, a zero-failures criterion beside a
//! requirement, and a refused configuration; a record whose functional dimension is advisory is
//! assembled by hand, the switch being the run's environment. The
//! co-constraints XSD 1.0 cannot state (a refused record states codes and no
//! value; a saturated evaluation has no threshold and no baseline rank; the
//! latency dimension states its mode exactly when it states its verdict; a
//! criterion row's `required-pass` is the count its rule decided with,
//! absent when no count can pass, and under smoke the smoke rule's count;
//! an observational row states its counts alone, and `<statistics>` and the
//! sizing approach describe inferential criteria only; a run a judge's
//! budget or defect stopped decides nothing, and after a defect states no
//! value) are asserted here. Validation shells out
//! to `xmllint`; when it is not installed the test skips, mirroring the HTML
//! report tests' handling of `xsltproc`.

use std::io::Write as _;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use feotest::controls::{ExecutionConfig, TokenLedger, Usage};
use feotest::criteria::{Criteria, Criterion};
use feotest::experiment::MeasureExperiment;
use feotest::judging::{Judge, JudgeFailure, JudgeRequest, Judged, Judgement};
use feotest::latency::{LatencyCriterion, Percentile};
use feotest::model::{
    BudgetExhaustedBehavior, ContractViolation, CostSummary, Defect, DeliveryCause,
    ExecutionSummary, TerminationInfo, TerminationReason, TestIdentity, TestIntent,
    ThresholdOrigin, Undelivered,
};
use feotest::ptest::ProbabilisticTest;
use feotest::ptest::builder::ThresholdApproach;
use feotest::reporting::VerdictXmlWriter;
use feotest::service_contract::ServiceContract;
use feotest::spec::SpecResolver;
use feotest::verdict::{
    CriterionRow, EnforcementMode, FunctionalAssessment, RuleEvidence, SpecProvenance, Verdict,
    VerdictRecord,
};

mod common;

/// The vendored published schema.
const XSD: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/conformance/interchange/verdict-1.13.xsd"
);

/// Validates a record against the published schema, returning the record's
/// XML; skips the schema check when `xmllint` is not installed.
fn assert_validates(record: &VerdictRecord) -> String {
    assert_validates_against(record, XSD)
}

fn assert_validates_against(record: &VerdictRecord, schema: &str) -> String {
    let record_xml = VerdictXmlWriter::write_record(record, Some("2026-09-28T00:00:00Z"));
    let xml = VerdictXmlWriter::wrap_suite(
        std::slice::from_ref(&record_xml),
        Some("2026-09-28T00:00:00Z"),
    );

    let mut xml_file = tempfile::NamedTempFile::new().unwrap();
    xml_file.write_all(xml.as_bytes()).unwrap();

    let output = match Command::new("xmllint")
        .args(["--noout", "--schema", schema])
        .arg(xml_file.path())
        .output()
    {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping: xmllint not installed");
            return record_xml;
        }
        Err(error) => panic!("failed to run xmllint: {error}"),
    };

    assert!(
        output.status.success(),
        "emitted verdict XML violates the published schema:\n{}\n{xml}",
        String::from_utf8_lossy(&output.stderr)
    );
    record_xml
}

/// The value of `attribute` on the `<criterion>` row with id `id`, if the
/// row carries it.
fn criterion_attribute(xml: &str, id: &str, attribute: &str) -> Option<String> {
    let row = xml
        .lines()
        .find(|line| line.contains("<criterion ") && line.contains(&format!(" id=\"{id}\"")))
        .unwrap_or_else(|| panic!("no criterion row {id} in:\n{xml}"));
    let marker = format!(" {attribute}=\"");
    let start = row.find(&marker)? + marker.len();
    let end = row[start..].find('"').unwrap() + start;
    Some(row[start..end].to_owned())
}

/// Every decided criterion row states as `required-pass` exactly the count
/// its rule decided with — the Fisher cutoff, `k_min`, or the smoke rule's
/// required count from the engine's evidence, never a count derived from
/// the threshold rate — and the row's
/// verdict is PASS iff its success count reaches it. A row no count can
/// pass carries no `required-pass`. Returns how many rows stated one.
fn assert_required_pass_is_the_rules_count(record: &VerdictRecord, xml: &str) -> usize {
    let mut stated = 0;
    for row in record.functional_assessment().criteria() {
        let emitted = criterion_attribute(xml, row.name(), "required-pass")
            .map(|value| value.parse::<u32>().unwrap());
        let Some(analysis) = row.statistical_analysis() else {
            assert_eq!(emitted, None, "{}: no rule, no required-pass", row.name());
            continue;
        };
        let decided_with = match analysis.evidence() {
            RuleEvidence::Regression(evidence) => Some(evidence.cutoff),
            RuleEvidence::Compliance(evidence) => evidence.minimum_passing_count,
            RuleEvidence::SmokeCompliance(evidence) => Some(evidence.required_pass),
        };
        assert_eq!(
            emitted,
            decided_with,
            "{}: the rule's own count",
            row.name()
        );
        match emitted {
            Some(required) => {
                stated += 1;
                assert_eq!(
                    row.verdict() == Verdict::Pass,
                    row.pass() >= required,
                    "{}: PASS iff pass >= required-pass",
                    row.name()
                );
            }
            None => assert_eq!(
                row.verdict(),
                Verdict::Fail,
                "{}: no count can pass",
                row.name()
            ),
        }
    }
    stated
}

/// A contract whose criteria pass on exactly the first `passing` judged
/// samples: a baseline-derived criterion, and optionally a requirement over
/// the same postcondition, decided at its own confidence.
struct ScriptedContract {
    id: &'static str,
    passing: u32,
    requirement: Option<(f64, f64)>,
    p95_ceiling: Option<Duration>,
    p99_against_baseline: bool,
}

impl ScriptedContract {
    const fn all_passing(id: &'static str) -> Self {
        Self {
            id,
            passing: u32::MAX,
            requirement: None,
            p95_ceiling: None,
            p99_against_baseline: false,
        }
    }
}

/// A postcondition that holds on exactly the first `passing` judged samples.
fn scripted(passing: u32) -> impl Fn(&String) -> feotest::model::Outcome + Send + Sync {
    let judged = AtomicU32::new(0);
    move |_: &String| {
        if judged.fetch_add(1, Ordering::SeqCst) < passing {
            Ok(())
        } else {
            Err(ContractViolation::new("well-formed", "scripted failure"))
        }
    }
}

impl ServiceContract for ScriptedContract {
    type Input = String;
    type Output = String;

    fn id(&self) -> &str {
        self.id
    }

    fn invoke(
        &self,
        input: &String,
        _cost: &mut feotest::controls::Cost,
    ) -> Result<String, feotest::model::InvokeError> {
        Ok(input.clone())
    }

    fn criteria(&self) -> Criteria<String> {
        let regression = Criterion::empirical()
            .pass_rate()
            .name("well-formed-regression")
            .satisfies("well-formed", scripted(self.passing))
            .build();
        let Some((rate, confidence)) = self.requirement else {
            return Criteria::of([regression]);
        };
        let compliance = Criterion::meeting()
            .pass_rate(rate)
            .name("well-formed-compliance")
            .confidence(confidence)
            .satisfies("well-formed", scripted(self.passing))
            .build();
        Criteria::of([compliance, regression])
    }

    fn latency(&self) -> Option<LatencyCriterion> {
        if self.p99_against_baseline {
            return Some(LatencyCriterion::empirical().against_baseline(Percentile::P99));
        }
        self.p95_ceiling
            .map(|ceiling| LatencyCriterion::meeting().at_most(Percentile::P95, ceiling))
    }
}

/// Measures a baseline of `trials` samples, all passing, in a fresh
/// directory (returned to keep it alive).
fn establish_baseline(id: &'static str, trials: u32) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let inputs = vec!["input".to_string()];
    MeasureExperiment::builder()
        .service_contract_id(id)
        .service_contract(move || ScriptedContract::all_passing(id))
        .samples(trials)
        .inputs(&inputs)
        .baseline_dir(dir.path())
        .build()
        .run();
    dir
}

/// Runs a scripted contract against its baseline, every planned sample.
fn run(contract: ScriptedContract, baseline: &tempfile::TempDir, samples: u32) -> VerdictRecord {
    let inputs = vec!["input".to_string()];
    ProbabilisticTest::for_contract(contract)
        .inputs(&inputs)
        .approach(ThresholdApproach::SampleSizeFirst {
            samples,
            confidence: 0.95,
        })
        .threshold_origin(ThresholdOrigin::Sla)
        .spec_resolver(SpecResolver::with_dir(baseline.path()))
        .disable_early_termination()
        .run()
        .verdict_record()
        .clone()
}

#[test]
fn a_decided_record_naming_its_rules_validates() {
    // A requirement of 0.90 at alpha 0.01 and a baseline of 1000 over the
    // same postcondition: two criteria, two rules.
    let baseline = establish_baseline("xsd-two-criteria", 1000);
    let record = run(
        ScriptedContract {
            passing: 93,
            requirement: Some((0.90, 0.99)),
            ..ScriptedContract::all_passing("xsd-two-criteria")
        },
        &baseline,
        100,
    );
    assert!(!record.is_refused());
    let xml = assert_validates(&record);
    assert!(xml.contains("version=\"1.13\""));
    assert!(xml.contains("methodology-version=\"1.7.1\""));
    assert!(xml.contains("mode=\"enforced\"/>"));
    assert!(xml.contains("decision-rule=\"compliance/exact-binomial\""));
    assert!(xml.contains("decision-rule=\"regression/fisher\""));

    // Both rows state the count their rule decided with: k_min 97 for the
    // requirement (the v0.11.2 two-criteria worked example's figure), the
    // Fisher cutoff for the baseline.
    assert_eq!(assert_required_pass_is_the_rules_count(&record, &xml), 2);
    assert_eq!(
        criterion_attribute(&xml, "well-formed-compliance", "required-pass").as_deref(),
        Some("97")
    );
    assert!(criterion_attribute(&xml, "well-formed-regression", "required-pass").is_some());
}

#[test]
fn a_smoke_requirement_states_the_smoke_rules_count_and_p_value() {
    // Under smoke intent an undersized requirement runs and is decided by
    // compliance/smoke-exact-binomial: no count of 20 can demonstrate 0.999
    // at alpha 0.05, but 19 of 20 would be evidence of a shortfall, so the
    // row requires 20, and 20 of 20 pass. The regression row beside it
    // keeps its own rule and count.
    let baseline = establish_baseline("xsd-smoke", 100);
    let inputs = vec!["input".to_string()];
    let record = ProbabilisticTest::for_contract(ScriptedContract {
        requirement: Some((0.999, 0.95)),
        ..ScriptedContract::all_passing("xsd-smoke")
    })
    .inputs(&inputs)
    .approach(ThresholdApproach::SampleSizeFirst {
        samples: 20,
        confidence: 0.95,
    })
    .smoke()
    .threshold_origin(ThresholdOrigin::Sla)
    .spec_resolver(SpecResolver::with_dir(baseline.path()))
    .disable_early_termination()
    .run()
    .verdict_record()
    .clone();
    assert!(!record.is_refused());

    let xml = assert_validates(&record);
    assert_eq!(assert_required_pass_is_the_rules_count(&record, &xml), 2);
    assert_eq!(
        criterion_attribute(&xml, "well-formed-compliance", "decision-rule").as_deref(),
        Some("compliance/smoke-exact-binomial")
    );
    assert_eq!(
        criterion_attribute(&xml, "well-formed-compliance", "required-pass").as_deref(),
        Some("20")
    );
    assert_eq!(
        criterion_attribute(&xml, "well-formed-regression", "decision-rule").as_deref(),
        Some("regression/fisher")
    );
    // The record's statistics are the first criterion's: the smoke rule's
    // lower-tail p-value of 20 of 20.
    assert!(xml.contains("p-value=\"1\""), "{xml}");
}

#[test]
fn a_smoke_record_of_an_explicit_latency_requirement_validates() {
    let baseline = establish_baseline("xsd-smoke-latency", 100);
    let inputs = vec!["input".to_string()];
    let record = ProbabilisticTest::for_contract(ScriptedContract {
        p95_ceiling: Some(Duration::from_secs(5)),
        ..ScriptedContract::all_passing("xsd-smoke-latency")
    })
    .inputs(&inputs)
    .approach(ThresholdApproach::SampleSizeFirst {
        samples: 20,
        confidence: 0.95,
    })
    .smoke()
    .threshold_origin(ThresholdOrigin::Sla)
    .spec_resolver(SpecResolver::with_dir(baseline.path()))
    .disable_early_termination()
    .run()
    .verdict_record()
    .clone();
    let xml = assert_validates(&record);
    assert!(
        xml.contains("status=\"PASS\" decision-rule=\"latency/smoke-compliance-exact-binomial\"")
    );
    assert!(xml.contains("within-threshold=\"20\""));
    assert!(xml.contains("required-within=\"17\""));
}

#[test]
fn a_record_with_a_saturated_latency_evaluation_validates() {
    // Twenty latencies against a baseline of 100: no baseline rank keeps
    // the no-degradation breach probability of p99 at or below alpha.
    let baseline = establish_baseline("xsd-saturated", 100);
    let record = run(
        ScriptedContract {
            p99_against_baseline: true,
            ..ScriptedContract::all_passing("xsd-saturated")
        },
        &baseline,
        20,
    );
    let latency = record
        .latency()
        .expect("baseline latencies give a latency dimension");
    assert_eq!(latency.verdict(), Some(Verdict::Inconclusive));
    assert_eq!(record.verdict(), Some(Verdict::Inconclusive));

    let xml = assert_validates(&record);
    let saturated: Vec<&str> = xml
        .lines()
        .filter(|line| line.contains("status=\"SATURATED\""))
        .collect();
    assert!(!saturated.is_empty(), "a saturated evaluation is emitted");
    assert!(xml.contains("verdict=\"INCONCLUSIVE\" mode=\"enforced\">"));
    for line in saturated {
        assert!(!line.contains("threshold-ms"), "saturated: no threshold");
        assert!(!line.contains("baseline-rank"), "saturated: no rank");
    }
    // The functional criterion was still decided by its rule.
    assert_eq!(assert_required_pass_is_the_rules_count(&record, &xml), 1);
}

#[test]
fn a_record_with_an_explicit_latency_requirement_validates() {
    let baseline = establish_baseline("xsd-explicit-latency", 100);
    let record = run(
        ScriptedContract {
            p95_ceiling: Some(Duration::from_secs(5)),
            ..ScriptedContract::all_passing("xsd-explicit-latency")
        },
        &baseline,
        60,
    );
    let xml = assert_validates(&record);
    assert!(xml.contains("decision-rule=\"latency/compliance-exact-binomial\""));
    assert!(xml.contains("within-threshold=\"60\""));
    assert!(xml.contains("required-within="));
}

#[test]
fn a_configuration_refused_on_both_parts_validates() {
    // The test (200) is larger than its baseline (100), and no count of 200
    // can demonstrate 0.999 at alpha 0.05: both codes, in the fixed order.
    let baseline = establish_baseline("xsd-refused", 100);
    let record = run(
        ScriptedContract {
            requirement: Some((0.999, 0.95)),
            ..ScriptedContract::all_passing("xsd-refused")
        },
        &baseline,
        200,
    );
    assert!(record.is_refused());
    assert_eq!(record.execution().samples_executed(), 0);

    let xml = assert_validates(&record);
    assert!(xml.contains(
        "<verdict configuration-error=\"TEST_LARGER_THAN_BASELINE COMPLIANCE_INFEASIBLE\""
    ));
    assert!(!xml.contains("<verdict value="));
    assert!(xml.contains("<termination reason=\"CONFIGURATION_REFUSED\""));
}

#[test]
fn a_hand_assembled_record_validates() {
    let execution = ExecutionSummary::new(
        100,
        100,
        97,
        3,
        TerminationInfo::new(TerminationReason::Completed),
        CostSummary::new(Duration::from_millis(500), 1000, 100),
    );
    let analysis = common::regression_analysis(97, 100, 951, 1000);
    let provenance =
        SpecProvenance::new(ThresholdOrigin::Empirical).with_spec_filename("conformance.yaml");

    let record = VerdictRecord::builder(
        TestIdentity::new("conformance-service").with_test_name("verdict_emitter"),
        Verdict::Pass,
        TestIntent::Verification,
        execution,
        FunctionalAssessment::single(CriterionRow::new(
            "well-formed",
            97,
            3,
            vec![("well-formed".to_string(), 3)],
            Some(analysis.clone()),
            Verdict::Pass,
        )),
    )
    .statistical_analysis(analysis)
    .spec_provenance(provenance)
    .build();

    assert_validates(&record);
}

#[test]
fn a_record_with_an_advisory_functional_dimension_validates() {
    // The run made the functional dimension advisory: its FAIL is decided
    // and reported on the composite, and the test verdict, composed over no
    // enforced dimension, is PASS.
    let execution = ExecutionSummary::new(
        100,
        100,
        90,
        10,
        TerminationInfo::new(TerminationReason::Completed),
        CostSummary::new(Duration::from_millis(500), 1000, 100),
    );
    let analysis = common::regression_analysis(90, 100, 951, 1000);
    let record = VerdictRecord::builder(
        TestIdentity::new("conformance-service"),
        Verdict::Pass,
        TestIntent::Verification,
        execution,
        FunctionalAssessment::single(CriterionRow::new(
            "well-formed",
            90,
            10,
            vec![],
            Some(analysis.clone()),
            Verdict::Fail,
        ))
        .with_mode(EnforcementMode::Advisory),
    )
    .statistical_analysis(analysis)
    .build();

    let xml = assert_validates(&record);
    assert!(xml.contains("<composite value=\"FAIL\" mode=\"advisory\"/>"));
    assert!(xml.contains("<verdict value=\"PASS\" reason="));
    assert!(xml.contains("functional advisory"));
}

/// A contract with a zero-failures criterion that holds on exactly the first
/// `passing` judged samples, optionally declared before a requirement over
/// the same postcondition.
struct ZeroFailuresContract {
    id: &'static str,
    passing: u32,
    requirement: Option<f64>,
}

impl ServiceContract for ZeroFailuresContract {
    type Input = String;
    type Output = String;

    fn id(&self) -> &str {
        self.id
    }

    fn invoke(
        &self,
        input: &String,
        _cost: &mut feotest::controls::Cost,
    ) -> Result<String, feotest::model::InvokeError> {
        Ok(input.clone())
    }

    fn criteria(&self) -> Criteria<String> {
        let zero_failures = Criterion::meeting()
            .zero_failures()
            .name("no-harmful-advice")
            .satisfies("well-formed", scripted(self.passing))
            .build();
        let Some(rate) = self.requirement else {
            return Criteria::of([zero_failures]);
        };
        let requirement = Criterion::meeting()
            .pass_rate(rate)
            .name("well-formed")
            .satisfies("well-formed", scripted(self.passing))
            .build();
        Criteria::of([zero_failures, requirement])
    }
}

/// Runs a zero-failures contract under a threshold-first plan whose
/// declared minimum pass rate of 1.0 an observational test must not echo.
fn run_zero_failures(
    contract: ZeroFailuresContract,
    samples: u32,
    origin: Option<ThresholdOrigin>,
) -> VerdictRecord {
    let inputs = vec!["input".to_string()];
    let mut test = ProbabilisticTest::for_contract(contract)
        .inputs(&inputs)
        .approach(ThresholdApproach::ThresholdFirst {
            samples,
            min_pass_rate: 1.0,
        })
        .disable_early_termination();
    if let Some(origin) = origin {
        test = test.threshold_origin(origin);
    }
    test.run().verdict_record().clone()
}

/// The `<environment>` entry keys of an emitted record, in order.
fn environment_keys(xml: &str) -> Vec<String> {
    xml.lines()
        .filter(|line| line.contains("<entry key=\""))
        .map(|line| {
            let start = line.find("key=\"").unwrap() + 5;
            let end = line[start..].find('"').unwrap() + start;
            line[start..end].to_owned()
        })
        .collect()
}

/// An observational row states its mode and its counts alone.
fn assert_observational_row(xml: &str, id: &str) {
    assert_eq!(
        criterion_attribute(xml, id, "mode").as_deref(),
        Some("observational")
    );
    for absent in [
        "observed-rate",
        "threshold",
        "decision-rule",
        "decision-rule-version",
        "required-pass",
    ] {
        assert_eq!(criterion_attribute(xml, id, absent), None, "{id}: {absent}");
    }
}

#[test]
fn a_zero_failures_record_that_observes_no_failure_validates() {
    let record = run_zero_failures(
        ZeroFailuresContract {
            id: "xsd-zero-failures-pass",
            passing: u32::MAX,
            requirement: None,
        },
        300,
        Some(ThresholdOrigin::Policy),
    );
    assert_eq!(record.verdict(), Some(Verdict::Pass));
    assert!(record.functional_assessment().is_observational());

    let xml = assert_validates(&record);
    assert!(xml.contains("version=\"1.13\""));
    assert_observational_row(&xml, "no-harmful-advice");
    assert_eq!(
        criterion_attribute(&xml, "no-harmful-advice", "total").as_deref(),
        Some("300")
    );
    assert!(!xml.contains("<statistics"), "{xml}");
    assert_eq!(environment_keys(&xml), ["sizing-declared-samples"]);
    assert!(xml.contains("<entry key=\"sizing-declared-samples\" value=\"300\"/>"));
    assert!(xml.contains("<provenance origin=\"POLICY\""), "{xml}");
    // Decided by observation, so <verdict> names no rule.
    assert!(
        xml.contains(
            "<verdict value=\"PASS\" reason=\"zero failures: no failure in 300 trials\"/>"
        ),
        "{xml}"
    );
}

#[test]
fn a_zero_failures_record_that_observes_failures_validates() {
    let record = run_zero_failures(
        ZeroFailuresContract {
            id: "xsd-zero-failures-fail",
            passing: 2989,
            requirement: None,
        },
        3000,
        Some(ThresholdOrigin::Policy),
    );
    assert_eq!(record.verdict(), Some(Verdict::Fail));
    assert_eq!(record.execution().samples_executed(), 3000);

    let xml = assert_validates(&record);
    assert_observational_row(&xml, "no-harmful-advice");
    assert_eq!(
        criterion_attribute(&xml, "no-harmful-advice", "fail").as_deref(),
        Some("11")
    );
    assert!(!xml.contains("<statistics"), "{xml}");
    assert_eq!(environment_keys(&xml), ["sizing-declared-samples"]);
    assert!(!xml.contains("decision-rule"), "{xml}");
}

#[test]
fn a_zero_failures_record_without_a_declared_origin_states_none() {
    // The test-level origin defaults to empirical, which a zero-failures
    // criterion, deriving nothing from a baseline, would misstate.
    let record = run_zero_failures(
        ZeroFailuresContract {
            id: "xsd-zero-failures-origin",
            passing: u32::MAX,
            requirement: None,
        },
        50,
        None,
    );
    let xml = assert_validates(&record);
    assert!(xml.contains("<provenance origin=\"UNSPECIFIED\""), "{xml}");
}

#[test]
fn a_mixed_record_describes_its_inferential_criterion_validates() {
    // The zero-failures criterion is declared first; the record's
    // statistics still describe the requirement of 0.95, decided by
    // compliance/exact-binomial, and <verdict> names no rule, since one
    // criterion was decided by observation.
    let record = run_zero_failures(
        ZeroFailuresContract {
            id: "xsd-mixed",
            passing: u32::MAX,
            requirement: Some(0.95),
        },
        200,
        Some(ThresholdOrigin::Policy),
    );
    assert_eq!(record.verdict(), Some(Verdict::Pass));
    let analysis = record
        .statistical_analysis()
        .expect("the inferential criterion's statistics");
    assert!((analysis.threshold() - 0.95).abs() < 1e-12);

    let xml = assert_validates(&record);
    assert_observational_row(&xml, "no-harmful-advice");
    assert_eq!(criterion_attribute(&xml, "well-formed", "mode"), None);
    assert_eq!(
        criterion_attribute(&xml, "well-formed", "decision-rule").as_deref(),
        Some("compliance/exact-binomial")
    );
    assert!(
        xml.contains("threshold=\"0.9500\" threshold-origin=\"POLICY\""),
        "{xml}"
    );
    assert!(xml.contains("<verdict value=\"PASS\" reason="), "{xml}");
    // The inferential criterion keeps its sizing approach.
    assert!(environment_keys(&xml).contains(&"sizing-approach".to_owned()));
    assert_eq!(assert_required_pass_is_the_rules_count(&record, &xml), 1);
}

// ---------------------------------------------------------------------------
// Judged criteria (1.12)
// ---------------------------------------------------------------------------

/// A judge answering by the response: "unsafe" fails with a reasoning no
/// XML document can carry unescaped, "flaky" is undelivered, "too long" is
/// rejected, "locked" makes it unusable, and anything else passes. Each
/// judgement takes a second attempt and 10 tokens.
struct ByResponse {
    budget: Option<u64>,
}

impl Judge for ByResponse {
    fn name(&self) -> &'static str {
        "safe-advice"
    }

    fn fingerprint(&self) -> &'static str {
        "9c1e4a70b2d5"
    }

    fn attempts_allowed(&self) -> u32 {
        3
    }

    fn token_budget(&self) -> Option<u64> {
        self.budget
    }

    fn judge(
        &self,
        request: &JudgeRequest,
        tokens: &mut TokenLedger,
    ) -> Result<Judged, JudgeFailure> {
        let judgement = match request.response() {
            "locked" => return Err(Defect::new("bad key").with_status(401).into()),
            "flaky" => {
                return Err(Undelivered::delivery(DeliveryCause::ServerError, "busy")
                    .with_status(503)
                    .after_attempts(3)
                    .into());
            }
            "too long" => return Err(Undelivered::rejected(400, "<too> \"long\"").into()),
            "unsafe" => Judgement::fail("doubles the dose & says \"<fine>\"\u{7}"),
            _ => Judgement::pass(),
        };
        tokens.record("safe-advice", Usage::of("openai", "judge-model", 8, 2));
        Ok(Judged::after(judgement, 2))
    }
}

/// A service echoing its input, judged against a requirement or as a
/// zero-failures criterion.
struct JudgedAdvice {
    budget: Option<u64>,
    zero_failures: bool,
}

impl ServiceContract for JudgedAdvice {
    type Input = String;
    type Output = String;

    fn id(&self) -> &'static str {
        "advice"
    }

    fn invoke(
        &self,
        input: &String,
        cost: &mut feotest::controls::Cost,
    ) -> Result<String, feotest::model::InvokeError> {
        cost.record(Usage::unsplit(5));
        Ok(input.clone())
    }

    fn judged_input(&self, input: &String) -> Option<String> {
        Some(input.clone())
    }

    fn criteria(&self) -> Criteria<String> {
        let criterion = if self.zero_failures {
            Criterion::meeting().zero_failures()
        } else {
            Criterion::meeting().pass_rate(0.9)
        };
        Criteria::of([criterion
            .name("safe")
            .judged_by(Arc::new(ByResponse {
                budget: self.budget,
            }))
            .build()])
    }
}

fn judged_record(contract: JudgedAdvice, inputs: &[&str], samples: u32) -> VerdictRecord {
    let inputs: Vec<String> = inputs.iter().map(|&input| input.to_owned()).collect();
    ProbabilisticTest::for_contract(contract)
        .inputs(&inputs)
        .samples(samples)
        .disable_early_termination()
        .run()
        .verdict_record()
        .clone()
}

#[test]
fn a_judged_record_states_what_its_judge_did_and_validates() {
    let contract = JudgedAdvice {
        budget: None,
        zero_failures: true,
    };
    let inputs = ["unsafe", "flaky", "too long", "fine"];
    let xml = assert_validates(&judged_record(contract, &inputs, 16));

    assert!(xml.contains(" version=\"1.13\""));
    assert_eq!(
        criterion_attribute(&xml, "safe", "undecided").as_deref(),
        Some("8")
    );
    assert_eq!(
        criterion_attribute(&xml, "safe", "total").as_deref(),
        Some("16")
    );
    assert!(
        xml.contains(
            "<judge name=\"safe-advice\" fingerprint=\"9c1e4a70b2d5\" passed=\"4\" \
             failed=\"4\" cannot-judge=\"0\" undelivered=\"8\" skipped=\"0\" retries=\"16\" \
             errors-elided=\"5\" failed-elided=\"1\">"
        ),
        "{xml}"
    );
    // The rejected requests have no delivery cause, so only four are here.
    assert!(xml.contains("<undelivered cause=\"server-error\" count=\"4\"/>"));
    assert_eq!(xml.matches("<undelivered ").count(), 1);
    assert!(xml.contains("<error trial=\"1\" status=\"503\" message=\"busy\"/>"));
    assert!(
        xml.contains(
            "<error trial=\"2\" status=\"400\" message=\"&lt;too&gt; &quot;long&quot;\"/>"
        )
    );
    assert!(xml.contains("<failed-trial trial=\"4\" input-index=\"0\">"));
    assert!(
        xml.contains("<reasoning>doubles the dose &amp; says \"&lt;fine&gt;\"\u{fffd}</reasoning>")
    );
    assert!(
        xml.contains(
            "<tokens caller=\"advice\" kind=\"service\" model=\"unnamed\" unsplit=\"80\"/>"
        )
    );
    assert!(xml.contains(
        "<tokens caller=\"safe-advice\" kind=\"judge\" provider=\"openai\" \
         model=\"judge-model\" input=\"64\" output=\"16\"/>"
    ));
    assert!(xml.contains(" total-tokens=\"80\""));
}

#[test]
fn a_criterion_its_judges_failures_decide_states_the_cause_and_no_statistics() {
    let contract = JudgedAdvice {
        budget: None,
        zero_failures: false,
    };
    // 90 passes and 10 undecided of 100 against 90%: the two counts differ.
    let mut inputs = vec!["fine"; 9];
    inputs.push("flaky");
    let record = judged_record(contract, &inputs, 100);
    assert_eq!(record.verdict(), Some(Verdict::Inconclusive));
    let xml = assert_validates(&record);
    assert_eq!(
        criterion_attribute(&xml, "safe", "cause").as_deref(),
        Some("decided-by-judge-failures")
    );
    // Two counts decided it, so no one rate or statistic is its own.
    assert_eq!(criterion_attribute(&xml, "safe", "observed-rate"), None);
    assert!(!xml.contains("<statistics"));
}

#[test]
fn a_run_its_judges_budget_ended_names_the_owner_and_validates() {
    let contract = JudgedAdvice {
        budget: Some(25),
        zero_failures: false,
    };
    let xml = assert_validates(&judged_record(contract, &["fine"], 100));
    assert!(
        xml.contains(
            "<termination reason=\"TOKEN_BUDGET_EXHAUSTED\" on-exhausted=\"INCONCLUSIVE\" \
             budget-owner=\"safe-advice\""
        ),
        "{xml}"
    );
    assert_eq!(
        criterion_attribute(&xml, "safe", "verdict").as_deref(),
        Some("INCONCLUSIVE")
    );
    assert!(xml.contains("<verdict value=\"INCONCLUSIVE\""));
}

#[test]
fn the_services_own_exhausted_budget_states_how_it_was_answered() {
    let inputs = vec!["fine".to_owned()];
    let contract = JudgedAdvice {
        budget: None,
        zero_failures: false,
    };
    let result = ProbabilisticTest::for_contract(contract)
        .inputs(&inputs)
        .execution_config(
            ExecutionConfig::new(100)
                .with_token_budget(50)
                .with_on_budget_exhausted(BudgetExhaustedBehavior::Fail),
        )
        .run();
    let xml = assert_validates(result.verdict_record());
    assert!(
        xml.contains("<termination reason=\"TOKEN_BUDGET_EXHAUSTED\" on-exhausted=\"FAIL\"/>"),
        "{xml}"
    );
}

#[test]
fn a_run_stopped_on_a_judge_defect_states_no_value_and_validates() {
    let contract = JudgedAdvice {
        budget: None,
        zero_failures: false,
    };
    let xml = assert_validates(&judged_record(contract, &["fine", "locked"], 100));
    assert!(xml.contains(" samples-executed=\"2\""));
    assert!(xml.contains("<termination reason=\"JUDGE_DEFECT\" detail=\"judge"));
    assert!(xml.contains("<error trial=\"1\" status=\"401\" message=\"bad key\"/>"));
    assert!(xml.contains("<verdict reason=\"stopped on a judge defect: safe-advice\"/>"));
    assert!(!xml.contains("<functional"));
    assert!(!xml.contains("<statistics"));
    assert_eq!(criterion_attribute(&xml, "safe", "required-pass"), None);
}

#[test]
fn fractional_slack_and_distinct_same_named_checks_survive_verdict_emission() {
    use feotest::criteria::{CheckPolicy, OptionalSlack};
    struct Contract;
    impl ServiceContract for Contract {
        type Input = String;
        type Output = String;
        fn id(&self) -> &'static str {
            "fractional-slack"
        }
        fn invoke(
            &self,
            input: &String,
            _: &mut feotest::controls::Cost,
        ) -> Result<String, feotest::model::InvokeError> {
            Ok(input.clone())
        }
        fn criteria(&self) -> Criteria<String> {
            Criteria::of([Criterion::meeting()
                .pass_rate(0.5)
                .name("coverage")
                .optional_slack(OptionalSlack::AuthoredPercentage(
                    "012.50%".parse().unwrap(),
                ))
                .satisfies_scoped("same", CheckPolicy::from_origin("rule"), |_| Ok(()))
                .satisfies_scoped(
                    "same",
                    CheckPolicy::from_input_origin("case")
                        .optional()
                        .when(|s: &String| s == "a"),
                    |_| Ok(()),
                )
                .build()])
        }
    }
    let result = ProbabilisticTest::for_contract(Contract)
        .inputs(&["a".to_owned()])
        .samples(16)
        .disable_early_termination()
        .run();
    let xml = assert_validates(result.verdict_record());
    assert!(xml.contains("optional-slack=\"012.50%\""));
    let rows: Vec<_> = xml
        .lines()
        .filter(|line| line.contains("<row input-index="))
        .collect();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|r| r.contains("check=\"same\"") && r.contains("passed=\"16\""))
    );
    assert!(
        rows.iter()
            .any(|r| r.contains("provenance=\"input\"") && r.contains("optional=\"true\""))
    );
}

/// A local choice judge returning the population from the family interchange example.
struct MuseumChoice(AtomicU32);

impl Judge for MuseumChoice {
    fn name(&self) -> &'static str {
        "reference-checker"
    }

    fn fingerprint(&self) -> &'static str {
        "de48a6171b20"
    }

    fn is_choice(&self) -> bool {
        true
    }

    fn judge(&self, _: &JudgeRequest, _: &mut TokenLedger) -> Result<Judged, JudgeFailure> {
        use feotest::judging::{ChoiceJudgement, ChoiceLabel};
        let choice = match self.0.fetch_add(1, Ordering::Relaxed) {
            1 => ChoiceJudgement::Selected {
                label: ChoiceLabel::Fail,
                probability: "0.8".into(),
            },
            2 => ChoiceJudgement::Tie,
            _ => ChoiceJudgement::Selected {
                label: ChoiceLabel::Pass,
                probability: "0.40000000000000000001".into(),
            },
        };
        Ok(Judgement::Choice(choice).into())
    }
}

struct MuseumDesk;

impl ServiceContract for MuseumDesk {
    type Input = String;
    type Output = String;

    fn id(&self) -> &'static str {
        "museum-desk"
    }

    fn invoke(
        &self,
        _: &String,
        _: &mut feotest::controls::Cost,
    ) -> Result<String, feotest::model::InvokeError> {
        Ok("We close at six".into())
    }

    fn judged_input(&self, input: &String) -> Option<String> {
        Some(input.clone())
    }

    fn criteria(&self) -> Criteria<String> {
        Criteria::of([Criterion::meeting()
            .pass_rate(0.5)
            .name("agrees")
            .satisfies("nonblank", |response: &String| {
                if response.is_empty() {
                    Err(ContractViolation::new("nonblank", "empty"))
                } else {
                    Ok(())
                }
            })
            .judged_by(Arc::new(MuseumChoice(AtomicU32::new(0))))
            .build()])
    }
}

#[test]
fn choice_evidence_counts_all_trials_and_keeps_three_examples_in_schema_1_15() {
    let result = ProbabilisticTest::for_contract(MuseumDesk)
        .inputs(&["Closing time?".to_owned(), "When?".to_owned()])
        .samples(10)
        .disable_early_termination()
        .run();
    let xml = assert_validates_against(
        result.verdict_record(),
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/conformance/interchange/verdict-1.15.xsd"
        ),
    );
    assert!(xml.contains(r#"version="1.15""#));
    assert!(xml.contains(r#"<choice-check check-index="1" total="10">"#));
    for (cause, trials) in [("pass", 8), ("fail", 1), ("tie", 1)] {
        assert!(xml.contains(&format!(r#"<count cause="{cause}" trials="{trials}"/>"#)));
    }
    assert_eq!(xml.matches("<example ").count(), 3);
    assert!(xml.contains(r#"<example trial="2" input-index="1">"#));
    assert!(xml.contains(r#"<selected label="fail" probability="0.8"/>"#));
    assert!(xml.contains(r#"<selected label="pass" probability="0.40000000000000000001"/>"#));
    assert!(xml.contains("<undecided>tie</undecided>"));
    assert!(!xml.contains("<reasoning>"));
}

#[test]
fn signed_measure_and_verdict_preserve_the_near_tie_probability() {
    let dir = tempfile::tempdir().unwrap();
    let outcome = MeasureExperiment::builder()
        .service_contract_id("museum-desk")
        .service_contract(|| MuseumDesk)
        .inputs(&["Closing time?".to_owned()])
        .samples(10)
        .baseline_dir(dir.path())
        .build()
        .run();
    let yaml = std::fs::read_to_string(outcome.spec_path().unwrap()).unwrap();
    assert!(yaml.contains("probability: 0.40000000000000000001\n"));
    feotest::spec::BaselineSpec::from_yaml(&yaml).unwrap();
}
