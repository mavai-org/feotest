//! Drive the shared retrieval declaration through all four public modes.
use super::*;
use std::{
    ffi::OsString,
    fs,
    path::Path,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
mod compiled {
    include!(concat!(env!("OUT_DIR"), "/retrieval.rs"));
}

#[allow(dead_code)]
mod swapped {
    include!(concat!(env!("OUT_DIR"), "/retrieval-swapped.rs"));
}
#[allow(dead_code)]
mod mixed {
    include!(concat!(env!("OUT_DIR"), "/retrieval-mixed.rs"));
}

#[allow(dead_code)]
mod multiplicity {
    include!(concat!(env!("OUT_DIR"), "/retrieval-multiplicity.rs"));
}

pub fn verify_multiplicity() {
    use feotest::{
        controls::TokenLedger,
        criteria::{
            CriterionOutcome::{Fail, Pass},
            Sample,
        },
    };
    use serde_json::json;
    let criteria = multiplicity::Contract::new().criteria();
    let inputs = multiplicity::inputs();
    let valid = json!({"bound": [true, "1", 1], "literal":["hours","hours"],
                       "contains":["hours"], "legacy":["hours"]});
    for (field, observed, outcome) in [
        ("bound", json!([true, "1", 1]), Pass),
        ("bound", json!([1.0, 1, true, true, "1", "1"]), Pass),
        ("bound", json!([true, 1]), Fail),
        ("bound", json!([1, "1"]), Fail),
        ("bound", json!([true, "1"]), Fail),
        ("bound", json!([true, "1", 1, null]), Fail),
        ("literal", json!(["hours"]), Fail),
        ("literal", json!(["hours", "hours", "hours"]), Fail),
        ("legacy", json!(["hours", "hours"]), Fail),
        ("contains", json!([]), Fail),
    ] {
        let mut response = valid.clone();
        response[field] = observed;
        let output = response.to_string();
        let result = criteria
            .evaluate_sample(&Sample::new(&inputs[0], &output), &mut TokenLedger::new())
            .unwrap();
        assert_eq!(result[0].outcome(), outcome, "{response}");
    }
}

const KEY: &str = "mavai:assessment/1";
const DIGEST: &str = "3c2507f8ec7348147d3340a726a7e79e949ca713921a8f8d2b6b620b3b0042df";
static TEST_MODE: AtomicBool = AtomicBool::new(false);
static SECOND_INPUT: AtomicUsize = AtomicUsize::new(0);

pub fn factory(_temperature: f64) -> impl Fn(&str, &mut Cost) -> Result<String, InvokeError> {
    |question, _| {
        let both = TEST_MODE.load(Ordering::Relaxed)
            && question.starts_with("What")
            && SECOND_INPUT.fetch_add(1, Ordering::Relaxed) >= 2;
        Ok(if both {
            r#"["tickets","hours"]"#
        } else {
            r#"["hours"]"#
        }
        .into())
    }
}
pub fn exchange(args: &[OsString]) {
    match args {
        [command, path] if command == "write" => verify(Path::new(path)),
        [command, path] if command == "read" => {
            let path = Path::new(path);
            let spec = BaselineSpec::from_yaml(&fs::read_to_string(path).unwrap()).unwrap();
            let contract = compiled::Contract::new();
            assert_eq!(spec.covariates.get(KEY).map(String::as_str), Some(DIGEST));
            let isolated =
                std::env::temp_dir().join(format!("feotest-read-{}", std::process::id()));
            fs::create_dir(&isolated).unwrap();
            fs::copy(path, isolated.join("record.yaml")).unwrap();
            let check = |injected: bool| {
                let inputs = compiled::inputs();
                let test = ProbabilisticTest::for_contract(compiled::Contract::new())
                    .inputs(&inputs)
                    .smoke()
                    .samples(2);
                let result = if injected {
                    test.baseline_spec(spec.clone()).run()
                } else {
                    test.spec_resolver(SpecResolver::with_dir(&isolated)).run()
                };
                assert!(result.verdict_record().baseline_provenance().is_some());
                let inputs = swapped::inputs();
                let test = ProbabilisticTest::for_contract(swapped::Contract::new())
                    .inputs(&inputs)
                    .smoke()
                    .samples(2);
                let result = if injected {
                    test.baseline_spec(spec.clone()).run()
                } else {
                    test.spec_resolver(SpecResolver::with_dir(&isolated)).run()
                };
                assert!(result.verdict_record().baseline_provenance().is_none());
            };
            assert_ne!(
                contract.resolve_covariates().get(KEY),
                swapped::Contract::new().resolve_covariates().get(KEY)
            );
            check(true);
            check(false);
            fs::remove_dir_all(isolated).unwrap();
            println!("matched unchanged assessment; refused changed assessment");
        }
        _ => panic!("expected write DIRECTORY or read BASELINE"),
    }
}

pub fn verify(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let inputs = compiled::inputs();
    let contract = compiled::Contract::new();
    assert_eq!(contract.resolve_covariates().get(KEY), Some(DIGEST));
    TEST_MODE.store(false, Ordering::Relaxed);
    let measure = MeasureExperiment::builder()
        .service_contract_id(contract.id())
        .service_contract(compiled::Contract::new)
        .samples(2)
        .inputs(&inputs)
        .baseline_dir(dir.join("measured"))
        .build()
        .run();
    fs::copy(measure.spec_path().unwrap(), dir.join("baseline.yaml")).unwrap();
    let explore = compiled::explore(2, &dir.join("experiments")).unwrap();
    fs::copy(&explore[0], dir.join("explore.yaml")).unwrap();
    let optimize = compiled::optimize("sweep", 2, &dir.join("experiments")).unwrap();
    fs::copy(optimize, dir.join("optimize.yaml")).unwrap();
    TEST_MODE.store(true, Ordering::Relaxed);
    SECOND_INPUT.store(0, Ordering::Relaxed);
    let verdict = ProbabilisticTest::for_contract(compiled::Contract::new())
        .inputs(&inputs)
        .samples(200)
        .disable_early_termination()
        .run();
    let xml = feotest::reporting::VerdictXmlWriter::write_record(
        verdict.verdict_record(),
        Some(&feotest::spec::common::now_iso8601()),
    );
    assert!(xml.contains("fail=\"2\"") && xml.contains("verdict=\"PASS\""));
    assert!(xml.contains("held=\"false\""));
    fs::write(dir.join("verdict.xml"), xml).unwrap();
    TEST_MODE.store(false, Ordering::Relaxed);
    for file in ["baseline.yaml", "explore.yaml", "optimize.yaml"] {
        let yaml: serde_yaml::Value =
            serde_yaml::from_str(&fs::read_to_string(dir.join(file)).unwrap()).unwrap();
        let row = match file {
            "baseline.yaml" => &yaml["criteria"],
            "explore.yaml" => &yaml["statistics"]["criteria"],
            _ => &yaml["iterations"][0]["statistics"]["criteria"],
        };
        let checks = row["expected-passages"]["standings"]["rows"]
            .as_sequence()
            .unwrap();
        let failed = checks
            .iter()
            .find(|r| r["inputIndex"] == 1 && r["form"] == "equals-set")
            .unwrap();
        assert_eq!(failed["expected"].as_str(), Some(r#"["tickets", "hours"]"#));
        assert_eq!(failed["observed"][0]["held"], false);
        assert_eq!(
            failed["observed"][0]["excerpt"].as_str(),
            Some(r#"["hours"]"#)
        );
    }
}

pub fn verify_sizing(dir: &Path) {
    let inputs = mixed::inputs();
    let root = dir.join("mixed");
    let measured = MeasureExperiment::builder()
        .service_contract_id(mixed::Contract::new().id())
        .service_contract(mixed::Contract::new)
        .inputs(&inputs)
        .samples(512)
        .baseline_dir(&root)
        .build()
        .run();
    let spec = BaselineSpec::from_yaml(&fs::read_to_string(measured.spec_path().unwrap()).unwrap())
        .unwrap();
    let run = ProbabilisticTest::for_contract(mixed::Contract::new())
        .inputs(&inputs)
        .baseline_dir(&root)
        .disable_early_termination()
        .run();
    let rows = run.verdict_record().functional_assessment().criteria();
    assert_eq!(rows.len(), 2);
    let measured_size = rows[1].total();
    assert_eq!(rows[1].name(), "measured");
    for alternative in ["missing", "changed", "extra-judge"] {
        let mut candidate = spec.clone();
        match alternative {
            "missing" => {
                candidate.covariates.remove(KEY);
            }
            "changed" => {
                candidate.covariates.insert(
                    KEY.into(),
                    swapped::Contract::new()
                        .resolve_covariates()
                        .get(KEY)
                        .unwrap()
                        .into(),
                );
            }
            _ => {
                candidate
                    .covariates
                    .insert("judge:extra".into(), "different".into());
            }
        }
        let location = root.join(alternative);
        fs::create_dir_all(&location).unwrap();
        fs::write(
            location.join("candidate.yaml"),
            candidate.signed_yaml().unwrap(),
        )
        .unwrap();
        for injected in [true, false] {
            let test = ProbabilisticTest::for_contract(mixed::Contract::new())
                .inputs(&inputs)
                .disable_early_termination();
            let result = if injected {
                test.baseline_spec(candidate.clone()).run()
            } else {
                test.baseline_dir(&location).run()
            };
            let verdict = result.verdict_record();
            assert!(verdict.baseline_provenance().is_none());
            assert!(verdict.warnings().iter().any(|warning| {
                warning.code() == "EMPIRICAL_CRITERION_SKIPPED"
                    && warning.message().contains("measured")
            }));
            let rows = verdict.functional_assessment().criteria();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].name(), "hours");
            assert_ne!(rows[0].total(), measured_size);
        }
    }
}

pub fn labelled_set_observations_preserve_source_semantics() {
    use feotest::criteria::json::Comparison;
    let corpus: serde_json::Value = serde_json::from_str(include_str!(
        "../../../oracle/corpus/bindings/set-equality.json"
    ))
    .unwrap();
    for case in corpus["scoring"].as_array().unwrap() {
        let expected = case["expected"].as_array().unwrap();
        let selected = &case["selected"];
        for (source, comparison) in [
            ("bound", Comparison::DistinctSet(expected.clone())),
            ("literal", Comparison::EqualsSet(expected.clone())),
            ("legacy", Comparison::EqualsSet(expected.clone())),
        ] {
            assert_eq!(
                comparison.on(Some("$[*]"), "ids", false)(selected).is_ok(),
                case[source].as_bool().unwrap(),
                "{} {source}",
                case["name"]
            );
        }
    }
}
