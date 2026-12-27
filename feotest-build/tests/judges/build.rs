use std::{env, fs, path::PathBuf};
fn main() -> Result<(), String> {
    let corpus = PathBuf::from("../../oracle/corpus/valid");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for (case, category) in [
        ("judge-undeclared", "judge-undeclared"),
        ("judge-wrong-type", "judge-wrong-type"),
        (
            "judge-stock-requires-rubric-criterion",
            "judge-stock-requires-rubric",
        ),
        ("judge-stock-takes-no-rubric", "judge-stock-takes-no-rubric"),
    ] {
        let invalid = corpus.join("../invalid").join(format!("{case}.yaml"));
        let refusal =
            feotest_build::compile_with_bindings(invalid, corpus.join("services-judges.yaml"), &[])
                .expect_err("invalid judge declaration");
        assert!(refusal.contains(category), "{case}: {refusal}");
    }
    for (module, contract, services) in [
        ("criterion", "contract-judge-criterion", "services-judges"),
        ("post", "contract-judge-postconditions", "services-judges"),
        (
            "rubrics",
            "contract-judge-per-input-rubric",
            "services-judges",
        ),
        (
            "template",
            "contract-judge-request-template",
            "services-judge-request-template",
        ),
        (
            "calibration",
            "contract-judge-under-test",
            "services-judges",
        ),
        ("guard", "guard", "services-judges"),
        ("limited", "faults", "controlled"),
        ("faults", "faults", "retry"),
    ] {
        let contract = if matches!(contract, "guard" | "faults") {
            PathBuf::from(format!("{contract}.yaml"))
        } else {
            corpus.join(format!("{contract}.yaml"))
        };
        feotest_build::compile_with_bindings(
            contract,
            if matches!(module, "limited" | "faults") {
                PathBuf::from(format!("{services}.yaml"))
            } else {
                corpus.join(format!("{services}.yaml"))
            },
            &[],
        )?;
        fs::rename(
            out.join("feotest_contract.rs"),
            out.join(format!("{module}.rs")),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}
