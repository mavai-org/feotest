use feotest::experiment::MeasureExperiment;
mod shopping {
    include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"));
}
fn main() {
    let destination = std::env::args_os().nth(1).expect("baseline directory");
    if destination == "lookup" {
        for path in std::env::args_os().skip(2) {
            check_lookup(std::path::Path::new(&path));
        }
        return;
    }
    #[cfg(feature = "development")]
    if destination == "explore" {
        let output = std::env::args_os().nth(2).expect("exploration directory");
        shopping::explore(9, std::path::Path::new(&output)).expect("development exploration");
        return;
    }
    let samples = std::env::args()
        .nth(2)
        .map_or(6, |n| n.parse().expect("sample count"));
    let inputs = shopping::inputs();
    let (result, rows) = MeasureExperiment::builder()
        .service_contract_id("shopping-intent")
        .service_contract(shopping::Contract::new)
        .samples(samples)
        .inputs(&inputs)
        .baseline_dir(&destination)
        .build()
        .measure_decisions("routes-correctly");
    let file = std::fs::File::create(std::path::Path::new(&destination).join("trials.json"))
        .expect("open observations");
    serde_json::to_writer(file, &rows).expect("write observations");
    println!("{}", result.spec_path().expect("saved baseline").display());
}

fn check_lookup(path: &std::path::Path) {
    use feotest::spec::{BaselineSpec, CovariateProfile, SpecResolver};
    let baseline = BaselineSpec::from_yaml(&std::fs::read_to_string(path).unwrap()).unwrap();
    let resolver = SpecResolver::with_dir(path.parent().unwrap())
        .for_binding(&baseline.service_name, baseline.inputs_identity.clone());
    for same_revision in [true, false] {
        let mut profile = CovariateProfile::builder();
        for (key, value) in &baseline.covariates {
            let candidate = if key == "model" && !same_revision {
                if value.ends_with("v1") {
                    "mock/shopping-v2"
                } else {
                    "mock/shopping-v1"
                }
            } else {
                value
            };
            profile = profile.put(key, candidate);
        }
        let result =
            resolver.resolve_with_covariates(&baseline.service_contract_id, &profile.build(), &[]);
        assert_eq!(
            result.is_ok(),
            same_revision,
            "baseline lookup {path:?}: {result:?}"
        );
    }
}
