use feotest::{
    controls::Cost,
    experiment::MeasureExperiment,
    model::InvokeError,
    ptest::ProbabilisticTest,
    service_contract::ServiceContract,
    spec::{BaselineSpec, SpecResolver},
};

mod experiments {
    include!(concat!(env!("OUT_DIR"), "/experiments.rs"));
}
fn sample_at(temperature: f64) -> impl Fn(&str, &mut Cost) -> Result<String, InvokeError> {
    move |text, _| {
        let index = text.parse::<u32>().unwrap();
        let passes = if temperature < 0.1 {
            5
        } else if temperature < 0.3 {
            4
        } else if temperature < 0.9 {
            3
        } else {
            1
        };
        Ok(if index < passes { "pass" } else { "fail" }.into())
    }
}
mod native;
mod retrieval;
mod risk;
mod compiled {
    include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"));
}

fn echo(text: &str, _: &mut Cost) -> Result<String, InvokeError> {
    Ok(text.to_owned())
}

fn main() {
    let directory = std::env::args_os().nth(1).expect("baseline directory");
    if directory == "exchange" {
        let args: Vec<_> = std::env::args_os().skip(2).collect();
        retrieval::exchange(&args);
        return;
    }
    retrieval::verify(&std::path::Path::new(&directory).join("retrieval"));
    retrieval::labelled_set_observations_preserve_source_semantics();
    retrieval::verify_multiplicity();
    retrieval::verify_sizing(std::path::Path::new(&directory));
    risk::verify(std::path::Path::new(&directory));
    let root = std::path::Path::new(&directory).join("experiments");
    assert_eq!(experiments::Contract::new().id(), "shopping-basket");
    assert_eq!(experiments::inputs().len(), 5);
    let explored = experiments::explore(5, &root).unwrap();
    assert_eq!(explored.len(), 3);
    for (path, (value, successes)) in explored.iter().zip([(0.2, 4), (0.0, 5), (0.5, 3)]) {
        let doc: serde_yaml::Value =
            serde_yaml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(
            doc["configuration"].as_str(),
            path.file_stem().unwrap().to_str()
        );
        assert_eq!(doc["factors"]["temperature"].as_f64(), Some(value));
        assert_eq!(doc["statistics"]["successes"].as_u64(), Some(successes));
        assert_eq!(
            doc["configurationName"].as_str(),
            (successes == 5).then_some("cold")
        );
    }
    for (id, expected) in [
        ("temperature-grid", vec![0.2, 0.0, 0.5, 1.0, 0.0, 0.5]),
        ("bounded", vec![0.2, 0.0, 0.6, 1.0]),
        ("descending", vec![1.0, 0.5, 0.0]),
        ("refined", vec![0.2, 0.0, 0.6, 1.0, 0.0, 0.3, 0.6]),
        ("capped", vec![0.2, 0.0]),
    ] {
        let path = experiments::optimize(id, 5, &root).unwrap();
        let spec: serde_yaml::Value =
            serde_yaml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let values: Vec<_> = spec["iterations"]
            .as_sequence()
            .unwrap()
            .iter()
            .map(|i| i["factors"]["temperature"].as_f64().unwrap())
            .collect();
        assert_eq!(values, expected);
        if id == "temperature-grid" {
            let oracle: serde_yaml::Value = serde_yaml::from_str(include_str!(
                "../../../../tests/conformance/interchange/optimize-selection.yaml"
            ))
            .unwrap();
            for field in ["bestIteration", "bestFactors", "selection"] {
                assert_eq!(spec["convergence"][field], oracle["convergence"][field]);
            }
        }
    }
    let declared = compiled::inputs();
    let mut identities = std::collections::BTreeMap::new();
    for (name, inputs) in [
        ("declared", declared.clone()),
        ("reversed", declared.iter().rev().cloned().collect()),
        (
            "duplicate",
            vec![
                declared[0].clone(),
                declared[1].clone(),
                declared[1].clone(),
            ],
        ),
        ("literal", vec![declared.join(",")]),
    ] {
        let result = MeasureExperiment::builder()
            .service_contract_id(compiled::Contract.id())
            .service_contract(|| compiled::Contract)
            .samples(120)
            .inputs(&inputs)
            .baseline_dir(std::path::Path::new(&directory).join(name))
            .build()
            .run();
        let path = result.spec_path().expect("persisted baseline");
        let record = BaselineSpec::from_yaml(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(record.inputs_identity, result.spec().inputs_identity);
        let rows = record.statistics.per_criterion.as_ref().unwrap();
        let expected_successes = match name {
            "duplicate" => (40, 80),
            "literal" => (120, 120),
            _ => (60, 60),
        };
        assert_eq!(
            (rows["normative"].successes, rows["empirical"].successes),
            expected_successes
        );
        identities.insert(name, record.inputs_identity.clone());
        println!("IDENTITY {name} {}", record.inputs_identity);

        let tested = ProbabilisticTest::for_contract(compiled::Contract)
            .inputs(&inputs)
            .samples(120)
            .disable_early_termination()
            .spec_resolver(SpecResolver::with_dir(
                std::path::Path::new(&directory).join(name),
            ))
            .run();
        let twin = ProbabilisticTest::for_contract(native::Echo)
            .inputs(&inputs)
            .samples(120)
            .disable_early_termination()
            .baseline_spec(record)
            .run();
        let twin_record = twin.verdict_record();
        assert_eq!(tested.verdict_record().verdict(), twin_record.verdict());
        for (row, native_row) in tested
            .verdict_record()
            .functional_assessment()
            .criteria()
            .iter()
            .zip(twin_record.functional_assessment().criteria())
        {
            assert_eq!(
                (
                    row.name(),
                    row.pass(),
                    row.fail(),
                    row.verdict(),
                    row.contract_ref()
                ),
                (
                    native_row.name(),
                    native_row.pass(),
                    native_row.fail(),
                    native_row.verdict(),
                    native_row.contract_ref()
                )
            );
        }
        let expected_verdict = if name == "literal" {
            feotest::verdict::Verdict::Pass
        } else {
            feotest::verdict::Verdict::Fail
        };
        assert_eq!(tested.verdict_record().verdict(), Some(expected_verdict));
        let xml = feotest::reporting::VerdictXmlWriter::write_record(
            tested.verdict_record(),
            Some("2026-12-27T00:00:00Z"),
        );
        std::fs::write(
            std::path::Path::new(&directory)
                .join(name)
                .join("verdict.xml"),
            xml,
        )
        .unwrap();
        let summary = tested.verdict_record().spec_provenance().unwrap();
        assert_eq!(summary.contract_ref(), Some("Agreement & annex"));
        let rows = tested.verdict_record().functional_assessment().criteria();
        assert_eq!(rows.len(), 3);
        for row in rows {
            let reference = match row.name() {
                "normative" => Some("Agreement & annex"),
                "policy" => Some("Policy B"),
                _ => None,
            };
            assert_eq!(row.contract_ref(), reference);
            let expected = match row.name() {
                "normative" | "policy" => expected_successes.0,
                "empirical" => expected_successes.1,
                other => panic!("unexpected criterion {other}"),
            };
            assert_eq!(row.pass(), expected);
        }
    }
    // The existing directory contains a baseline for a different corpus.
    let missing = ProbabilisticTest::for_contract(compiled::Contract)
        .inputs(&["another".to_owned()])
        .samples(120)
        .disable_early_termination()
        .spec_resolver(SpecResolver::with_dir(
            std::path::Path::new(&directory).join("declared"),
        ))
        .run();
    let record = missing.verdict_record();
    assert_eq!(record.verdict(), Some(feotest::verdict::Verdict::Pass));
    assert_eq!(record.functional_assessment().criteria().len(), 2);
    assert!(record.warnings().iter().any(|w| w.code() == "EMPIRICAL_CRITERION_SKIPPED" && w.message().contains("empirical")));
    assert_eq!(identities["declared"], identities["reversed"]);
    assert_ne!(identities["declared"], identities["duplicate"]);
    assert_ne!(identities["declared"], identities["literal"]);
}
