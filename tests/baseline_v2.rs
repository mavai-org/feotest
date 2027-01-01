//! Offline replay of the released mavai-R v0.17.7 selections and `PUnit` exports.
use feotest::controls::{Cost, TokenLedger};
use feotest::criteria::{CheckPolicy, Criteria, Criterion, Judging};
use feotest::experiment::MeasureExperiment;
use feotest::judging::{Judge, JudgeFailure, JudgeRequest, Judged, Judgement};
use feotest::model::InvokeError;
use feotest::ptest::{ProbabilisticTest, builder::ThresholdApproach};
use feotest::service_contract::{CovariateCategory, CovariateDeclaration, ServiceContract};
use feotest::spec::{BaselineSpec, CovariateProfile, SpecResolver};
use feotest::statistics::{risk_driven_sizing::resolved_sizing, rules::ConfigurationError};
use feotest::verdict::RuleEvidence;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const FIXTURES: &str = "tests/fixtures/baseline-v2";
fn fixture(name: &str) -> PathBuf {
    Path::new(FIXTURES).join(format!("{name}.yaml"))
}
fn exported(prefix: &str) -> PathBuf {
    include_str!("fixtures/baseline-v2/exports.sha256")
        .lines()
        .map(|line| line.split_once("  ").unwrap().1)
        .find(|name| name.starts_with(prefix))
        .map(|name| Path::new(FIXTURES).join("exports").join(name))
        .unwrap()
}

fn resolver(dir: &Path, current: &BaselineSpec) -> SpecResolver {
    let profile = current
        .covariates
        .iter()
        .fold(CovariateProfile::builder(), |b, (k, v)| b.put(k, v))
        .build();
    SpecResolver::with_dir(dir).for_contract(
        &current.service_name,
        current.inputs_identity.clone(),
        &profile,
        current.judge_bindings.clone().unwrap(),
        current.decision_judge_identity.clone(),
    )
}

#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Case {
    current: String,
    candidates: Vec<String>,
    select: Option<String>,
    expected_samples: Option<u32>,
    hint: Option<String>,
    #[serde(default)]
    explicit: bool,
    #[serde(default)]
    errors: Vec<String>,
}

#[test]
fn released_directory_matrix() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("fixtures/baseline-v2/selection.json")).unwrap();
    assert_eq!(cases.len(), 28);
    for case in cases {
        let dir = tempfile::tempdir().unwrap();
        let current = SpecResolver::resolve_file(fixture(&case.current)).unwrap();
        let id = &current.service_contract_id;
        let query = resolver(dir.path(), &current);
        let paths = case
            .candidates
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let prefix = if Some(name) == case.hint.as_ref() {
                    id.as_str()
                } else {
                    "candidate"
                };
                let path = dir.path().join(format!("{prefix}-{i}-{name}.yaml"));
                fs::copy(fixture(name), &path).unwrap();
                path
            })
            .collect::<Vec<_>>();
        let result = if case.explicit {
            query.resolve_path(id, &paths[0])
        } else {
            query
                .resolve_with_diagnostics(id)
                .map(|(spec, diagnostics)| {
                    if !case.errors.is_empty() {
                        assert_eq!(diagnostics.len(), case.errors.len(), "{case:?}");
                        for (actual, reason) in diagnostics.iter().zip(&case.errors) {
                            assert!(actual.to_string().contains(reason), "{case:?}: {actual}");
                        }
                    }
                    spec
                })
        };
        let count = result.as_ref().map_or(0, |s| s.execution.samples_executed);
        assert_eq!(
            count,
            case.expected_samples.unwrap_or(0),
            "{case:?} {result:?}"
        );
        if let Some(name) = &case.select {
            let selected = case.candidates.iter().position(|n| n == name).unwrap();
            assert_eq!(result.unwrap().source_path.as_ref(), Some(&paths[selected]));
            for (path, reason) in paths.iter().zip(&case.errors) {
                assert!(
                    query
                        .resolve_path(id, path)
                        .unwrap_err()
                        .to_string()
                        .contains(reason)
                );
            }
        } else {
            let error = result.unwrap_err().to_string();
            for reason in &case.errors {
                assert!(error.contains(reason), "{case:?}: {error}");
            }
        }
    }
}

#[test]
fn released_semantic_negatives_and_unicode_order() {
    for file in fs::read_dir(FIXTURES).unwrap() {
        let path = file.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap();
        if name.starts_with("bad-") {
            let reason = name.splitn(3, '-').nth(2).unwrap();
            let err = SpecResolver::resolve_file(&path).unwrap_err().to_string();
            assert!(err.contains(reason), "{err}");
        }
    }
    for name in ["unicode", "repeat", "optional"] {
        SpecResolver::resolve_file(fixture(name)).unwrap();
    }
    let java = fs::read_to_string(fixture("java")).unwrap();
    assert!(BaselineSpec::from_yaml(&format!("serviceName: duplicate\n{java}")).is_err());
    let historical = SpecResolver::resolve_file(fixture("baseline-museum-choice")).unwrap();
    assert!(historical.judge_bindings.is_none());
    let current = SpecResolver::resolve_file(fixture("choice")).unwrap();
    assert!(
        resolver(Path::new(FIXTURES), &current)
            .resolve_path(
                &current.service_contract_id,
                fixture("baseline-museum-choice")
            )
            .unwrap_err()
            .to_string()
            .contains("remeasure")
    );
}

#[test]
fn reads_all_ten_original_exports() {
    let manifest = include_str!("fixtures/baseline-v2/exports.sha256");
    assert_eq!(manifest.lines().count(), 10);
    for line in manifest.lines() {
        let (digest, name) = line.split_once("  ").unwrap();
        let path = exported(name);
        let bytes = fs::read_to_string(&path).unwrap();
        assert_eq!(format!("{:x}", Sha256::digest(bytes.as_bytes())), digest);
        let spec = BaselineSpec::from_yaml(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        let result =
            resolver(path.parent().unwrap(), &spec).resolve_path(&spec.service_contract_id, &path);
        if name.starts_with("qualify-") {
            assert!(result.unwrap_err().to_string().contains("descriptive-only"));
        } else if name.starts_with("museum-hours") {
            assert_eq!(result.unwrap().execution.samples_executed, 10);
        }
    }
}

struct LocalJudge(&'static str, &'static str);
impl Judge for LocalJudge {
    fn name(&self) -> &'static str {
        self.0
    }
    fn fingerprint(&self) -> &'static str {
        self.1
    }
    fn configuration(&self) -> Vec<(String, String)> {
        vec![]
    }
    fn judge(&self, _: &JudgeRequest, _: &mut TokenLedger) -> Result<Judged, JudgeFailure> {
        Ok(Judgement::pass().into())
    }
}
fn safety() -> Arc<dyn Judge> {
    Arc::new(LocalJudge("safety", "aaaaaaaaaaa1"))
}

#[test]
fn declared_slots_include_optional_skipped_repeated_and_scoped_checks() {
    let criteria = Criteria::of([Criterion::<String>::empirical()
        .pass_rate()
        .name("advice")
        .judged_by(safety())
        .satisfies("fails first", |_| {
            Err(feotest::model::ContractViolation::new("failure", "skip"))
        })
        .judged(
            Judging::by(safety()).whole_response().scoped(
                CheckPolicy::default()
                    .optional()
                    .when(|input: &bool| *input),
            ),
        )
        .build()]);
    let inputs = [true, false];
    assert_eq!(
        criteria
            .judge_bindings(&inputs, false)
            .ineligible_reason
            .as_deref(),
        Some("unproved-applicability")
    );
    let sites = criteria.judge_bindings(&inputs, true).sites.unwrap();
    assert_eq!(
        sites
            .iter()
            .map(|s| (s.slot, s.optional))
            .collect::<Vec<_>>(),
        [(0, false), (2, true)]
    );
    let conflicts = Criteria::of([Criterion::<String>::empirical()
        .pass_rate()
        .name("advice")
        .judged_by(safety())
        .judged_by(Arc::new(LocalJudge("safety", "changed")))
        .build()]);
    assert_eq!(
        conflicts
            .judge_bindings(&inputs, true)
            .ineligible_reason
            .as_deref(),
        Some("heterogeneous-site")
    );
}

#[derive(Clone, Copy)]
enum Source {
    Java,
    File,
    Oracle,
}
#[derive(Clone)]
struct Pair {
    source: Source,
    swapped: bool,
    calls: Arc<AtomicUsize>,
}
impl Pair {
    fn new(source: Source, swapped: bool) -> Self {
        Self {
            source,
            swapped,
            calls: Arc::default(),
        }
    }
}
impl ServiceContract for Pair {
    type Input = String;
    type Output = String;
    fn id(&self) -> &'static str {
        match self.source {
            Source::File => "judged-pair",
            _ => "advice",
        }
    }
    fn service_name(&self) -> &'static str {
        match self.source {
            Source::File => "echo-service",
            Source::Java => "advice",
            Source::Oracle => "echo",
        }
    }
    fn baseline_inputs_identity(&self, inputs: &[String]) -> Option<String> {
        assert_eq!(inputs, ["fixture"]);
        Some(
            match self.source {
                Source::Java => {
                    "sha256:1ef44c62b760e241638315d4abbdbaccd1f88669d76117a124cf12e4ccbee2c8"
                }
                Source::File => {
                    "sha256:edf5bae3ceccc341e87ee08e96e5e9c07402cb2055d5f01152d2bc71e3c7f44e"
                }
                Source::Oracle => "b7d41f0c9a2e",
            }
            .into(),
        )
    }
    fn covariates(&self) -> Vec<CovariateDeclaration> {
        self.resolve_covariates()
            .entries()
            .iter()
            .map(|(k, _)| CovariateDeclaration::new(k, CovariateCategory::Configuration))
            .collect()
    }
    fn resolve_covariates(&self) -> CovariateProfile {
        if matches!(self.source, Source::File) {
            CovariateProfile::builder()
                .put("serviceType", "echo-model")
                .put("prefix", "echo:")
                .build()
        } else {
            CovariateProfile::empty()
        }
    }
    fn invoke(&self, input: &String, _: &mut Cost) -> Result<String, InvokeError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(input.clone())
    }
    fn judged_input(&self, input: &String) -> Option<String> {
        Some(input.clone())
    }
    fn criteria(&self) -> Criteria<String> {
        let (a, b): (Arc<dyn Judge>, Arc<dyn Judge>) = match self.source {
            Source::File => (
                Arc::new(LocalJudge("mentions-aspirin", "114b34fa")),
                Arc::new(LocalJudge("approves", "823b2dc1")),
            ),
            _ => (safety(), Arc::new(LocalJudge("clarity", "bbbbbbbbbbb2"))),
        };
        let row = |name, swap| {
            let (first, second) = if swap { (&b, &a) } else { (&a, &b) };
            Criterion::empirical()
                .pass_rate()
                .name(name)
                .judged_by(first.clone())
                .judged_by(second.clone())
                .build()
        };
        let advice = row("advice", self.swapped);
        if matches!(self.source, Source::File) {
            Criteria::of([advice, row("fixed", false)])
        } else {
            Criteria::of([advice])
        }
    }
}

fn sizing_pair(pair: &Pair, valid: &Path, rejected: &Path, count: u32) {
    let dir = tempfile::tempdir().unwrap();
    let wrong = dir.path().join("0-incompatible.yaml");
    let right = dir.path().join("1-compatible.yaml");
    fs::copy(rejected, &wrong).unwrap();
    fs::copy(valid, &right).unwrap();
    let query = resolver(dir.path(), &SpecResolver::resolve_file(valid).unwrap());
    assert!(
        query
            .resolve_path(pair.id(), &wrong)
            .unwrap_err()
            .to_string()
            .contains("binding-mismatch")
    );
    let selected = query.resolve(pair.id()).unwrap();
    assert_eq!(selected.source_path.as_ref(), Some(&right));
    assert_eq!(selected.execution.samples_executed, count);

    let inputs = ["fixture".to_owned()];
    let test = || {
        ProbabilisticTest::for_contract(pair.clone())
            .inputs(&inputs)
            .baseline_dir(dir.path())
            .disable_early_termination()
    };
    let refused = test().samples(count + 1).run();
    assert_eq!(
        refused.verdict_record().configuration_errors(),
        [ConfigurationError::TestLargerThanBaseline]
    );
    assert_eq!(pair.calls.load(Ordering::Relaxed), 0);

    let sized = resolved_sizing(count, count, 0.8, 0.05, 0.8);
    let result = if count == 1 {
        assert!(sized.is_none());
        test().samples(1).run()
    } else {
        test()
            .approach(ThresholdApproach::RiskDriven {
                design_alternative_rate: 0.8,
                confidence: 0.95,
                target_power: 0.8,
            })
            .run()
    };
    let record = result.verdict_record();
    let provenance = record.baseline_provenance().unwrap();
    assert_eq!(provenance.source_file(), "1-compatible.yaml");
    assert_eq!(provenance.baseline_samples(), count);
    let requested = sized.as_ref().map_or(
        1,
        feotest::statistics::risk_driven_sizing::ResolvedSizing::required_samples,
    );
    // Independent exact-binomial results: the 14-trial design rejects
    // at two failures, the 8-trial design at one.
    let (planned, power) = match count {
        100 => (14, Some((-3.6_f64).mul_add(0.8_f64.powi(13), 1.0))),
        1000 => (8, Some(1.0 - 0.8_f64.powi(8))),
        1 => (1, None),
        _ => unreachable!(),
    };
    assert_eq!(requested, planned);
    assert_eq!(record.execution().samples_planned(), requested);
    assert_eq!(pair.calls.load(Ordering::Relaxed), requested as usize);
    for row in record.functional_assessment().criteria() {
        let RuleEvidence::Regression(evidence) = row.statistical_analysis().unwrap().evidence()
        else {
            panic!("expected Fisher regression")
        };
        assert_eq!(
            (evidence.baseline_successes, evidence.baseline_trials),
            (count, count)
        );
        if let Some(expected) = &sized {
            assert!((evidence.resolved_test_power.unwrap() - expected.power()).abs() < 1e-10);
            assert!((expected.power() - power.unwrap()).abs() < 1e-10);
        }
    }
    eprintln!(
        "selected {} using {count}/{count}, planned {requested}, resolved power {:?}",
        valid.display(),
        sized.map(|s| s.power())
    );
}

#[test]
fn public_sizing_uses_only_the_eligible_file_in_both_directions() {
    for (source, reference, swapped) in [
        (
            Source::Java,
            exported("advice.reference"),
            exported("advice.other"),
        ),
        (
            Source::File,
            exported("file.yaml"),
            exported("file-swap.yaml"),
        ),
    ] {
        sizing_pair(&Pair::new(source, false), &reference, &swapped, 100);
        sizing_pair(&Pair::new(source, true), &swapped, &reference, 1000);
    }
    for (name, n) in [("largeCompatible", 1000), ("smallCompatible", 1)] {
        sizing_pair(
            &Pair::new(Source::Oracle, false),
            &fixture(name),
            &fixture("largeSwap"),
            n,
        );
    }
}

#[test]
fn invalid_confidence_refuses_explicit_lookup_and_cannot_win_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let original = exported("advice.reference");
    let raw = fs::read_to_string(&original).unwrap();
    let body = raw
        .split_once("contentFingerprint:")
        .unwrap()
        .0
        .replace("confidenceLevel: 0.95", "confidenceLevel: 2.0");
    let bad = dir.path().join("0-invalid.yaml");
    fs::write(
        &bad,
        format!(
            "{body}contentFingerprint: \"sha256:{:x}\"\n",
            Sha256::digest(body.as_bytes())
        ),
    )
    .unwrap();
    let query = resolver(dir.path(), &SpecResolver::resolve_file(&original).unwrap());
    let diagnostic = query.resolve("advice").unwrap_err().to_string();
    assert!(
        diagnostic.contains("confidenceLevel") && diagnostic.contains("invalid-record"),
        "{diagnostic}"
    );
    let good = dir.path().join("1-valid.yaml");
    fs::copy(original, &good).unwrap();
    assert!(
        query
            .resolve_path("advice", &bad)
            .unwrap_err()
            .to_string()
            .contains("invalid-record")
    );
    assert_eq!(query.resolve("advice").unwrap().source_path, Some(good));
    let pair = Pair::new(Source::Java, false);
    assert!(
        std::panic::catch_unwind(|| ProbabilisticTest::for_contract(pair.clone())
            .inputs(&["fixture".into()])
            .baseline_path(&bad)
            .samples(1)
            .run())
        .is_err()
    );
    assert_eq!(pair.calls.load(Ordering::Relaxed), 0);
}

#[test]
fn native_measure_round_trip_keeps_swaps_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let run = |swap| {
        MeasureExperiment::builder()
            .service_contract_id("judged-pair")
            .service_contract(move || Pair::new(Source::File, swap))
            .inputs(&["fixture".into()])
            .samples(10)
            .baseline_dir(dir.path())
            .build()
            .run()
    };
    let reference = run(false);
    let swap = run(true);
    assert_ne!(reference.spec_path(), swap.spec_path());
    for measurement in [&reference, &swap] {
        let path = measurement.spec_path().unwrap();
        let query = resolver(dir.path(), measurement.spec());
        assert_eq!(
            query.resolve("judged-pair").unwrap().source_path.as_deref(),
            Some(path)
        );
    }
}
