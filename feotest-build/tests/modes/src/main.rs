use feotest::{
    controls::Cost, experiment::MeasureExperiment, model::InvokeError, ptest::ProbabilisticTest,
    service_contract::ServiceContract, spec::BaselineSpec,
};

mod compiled {
    include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"));
}

fn echo(text: &str, _: &mut Cost) -> Result<String, InvokeError> {
    Ok(text.to_owned())
}

fn main() {
    let directory = std::env::args_os().nth(1).expect("baseline directory");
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
            .baseline_spec(record)
            .run();
        let expected_verdict = if name == "literal" {
            feotest::verdict::Verdict::Pass
        } else {
            feotest::verdict::Verdict::Fail
        };
        assert_eq!(tested.verdict_record().verdict(), Some(expected_verdict));
        let rows = tested.verdict_record().functional_assessment().criteria();
        assert_eq!(rows.len(), 2);
        for row in rows {
            let expected = match row.name() {
                "normative" => expected_successes.0,
                "empirical" => expected_successes.1,
                other => panic!("unexpected criterion {other}"),
            };
            assert_eq!(row.pass(), expected);
        }
    }
    assert_eq!(identities["declared"], identities["reversed"]);
    assert_ne!(identities["declared"], identities["duplicate"]);
    assert_ne!(identities["declared"], identities["literal"]);
}
