//! Compile the actual oracle documents with local service implementations.
use feotest_build::{Binding, Inputs, Scalar};
use std::{env, fs, path::PathBuf};
fn main() -> Result<(), String> {
    let corpus = PathBuf::from(env::var_os("FEOTEST_ORACLE").expect("oracle directory"));
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-env-changed=FEOTEST_ORACLE");
    let cases = [
        ("views", "contract-views-path", "order-service"),
        (
            "scalar",
            "contract-value-comparison-scalar",
            "quote-service",
        ),
        (
            "sets",
            "contract-value-comparison-set",
            "buildings-annotator",
        ),
        ("claim", "contract-set-of", "buildings-extractor"),
        ("duplicates", "contract-set-of-duplicate-member", "s"),
        ("files", "contract-file-inputs", "assistant"),
        ("roots", "contract-roots", "assistant"),
        ("partial", "contract-partial-credit", "quote-extractor"),
        (
            "default_view",
            "contract-default-view-sole-transform",
            "quote-extractor",
        ),
    ];
    for (module, file, name) in cases {
        let binding = if name == "assistant" {
            Binding::bare(name, "crate::message").with_inputs(Inputs::Structured)
        } else {
            Binding::bare(name, "crate::echo")
        };
        let bindings = [
            binding,
            Binding::transform("basket-judge", "crate::project"),
            Binding::check("looks-right", "crate::looks_right"),
        ];
        // Register the service by its bare name in an otherwise unrelated model catalog.
        feotest_build::compile_with_bindings(
            corpus.join(format!("{file}.yaml")),
            corpus.join("services-language-model-full.yaml"),
            &bindings,
        )?;
        fs::rename(
            out.join("feotest_contract.rs"),
            out.join(format!("{module}.rs")),
        )
        .map_err(|e| e.to_string())?;
    }
    feotest_build::compile_with_bindings(
        "projections.yaml",
        corpus.join("services-language-model-full.yaml"),
        &[
            Binding::bare("projection", "crate::echo"),
            Binding::transform("xml-reader", "crate::xml_reader"),
            Binding::transform("json-reader", "crate::project"),
        ],
    )?;
    fs::rename(out.join("feotest_contract.rs"), out.join("projections.rs"))
        .map_err(|e| e.to_string())?;
    feotest_build::compile_with_bindings(
        "model.yaml",
        corpus.join("services-language-model-full.yaml"),
        &[Binding::language_model_adapter("crate::local_model")],
    )?;
    fs::rename(out.join("feotest_contract.rs"), out.join("model.rs")).map_err(|e| e.to_string())?;
    feotest_build::compile_with_bindings(
        "paced.yaml",
        corpus.join("services-run-controls-bare.yaml"),
        &[Binding::bare("echo", "crate::positional")
            .with_inputs(Inputs::Positional(&[
                Scalar::Text,
                Scalar::Integer,
                Scalar::Boolean,
            ]))
            .with_covariates(&[("revision", "crate::revision")])],
    )?;
    Ok(())
}
