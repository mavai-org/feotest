fn main() -> Result<(), String> {
    feotest_build::compile_with_bindings(
        "sampler.yaml",
        "experiments.yaml",
        &[feotest_build::Binding::factory(
            "local-sampler",
            "crate::sample_at",
            &[("temperature", feotest_build::Scalar::Number)],
        )],
    )?;
    let out =
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo output directory"));
    std::fs::rename(out.join("feotest_contract.rs"), out.join("experiments.rs"))
        .map_err(|e| e.to_string())?;
    for (contract, generated) in [
        (
            "../../oracle/corpus/valid/contract-bound-passages.yaml",
            "retrieval.rs",
        ),
        ("retrieval-swapped.yaml", "retrieval-swapped.rs"),
        ("retrieval-mixed.yaml", "retrieval-mixed.rs"),
        ("retrieval-multiplicity.yaml", "retrieval-multiplicity.rs"),
    ] {
        feotest_build::compile_with_bindings(
            contract,
            "retrieval-services.yaml",
            &[feotest_build::Binding::factory(
                "offline-catalogue",
                "crate::retrieval::factory",
                &[("temperature", feotest_build::Scalar::Number)],
            )],
        )?;
        std::fs::rename(out.join("feotest_contract.rs"), out.join(generated))
            .map_err(|e| e.to_string())?;
    }
    for case in [
        "provenance-and-claims",
        "zero-failures-mixed",
        "latency-explicit",
        "latency-empirical",
    ] {
        feotest_build::compile(
            format!("../../oracle/corpus/valid/contract-{case}.yaml"),
            "oracle-services.yaml",
            ("local-response", "crate::risk::respond"),
        )?;
        std::fs::rename(
            out.join("feotest_contract.rs"),
            out.join(format!("{case}.rs")),
        )
        .map_err(|e| e.to_string())?;
    }
    feotest_build::compile(
        "contract.yaml",
        "services.yaml",
        ("local-echo", "crate::echo"),
    )
}
