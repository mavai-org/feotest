//! Compile a contract and services declaration from a consumer's Cargo build script.
mod analysis;
mod bindings;
pub use bindings::{Binding, DefaultValue, Inputs, Scalar};
mod grammar;
mod operands;
mod resources;
mod semantics;
mod symbols;
mod syntax;

#[cfg(test)]
use serde_json::Value;
use std::{env, fs, path::Path};

fn load(
    path: &Path,
    document: grammar::Document,
) -> Result<(serde_yaml::Value, operands::Tables), String> {
    let source = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut value: serde_yaml::Value =
        serde_yaml::from_str(&source).map_err(|e| format!("{}: {e}", path.display()))?;
    let data = serde_json::to_value(&value).map_err(|e| format!("{}: {e}", path.display()))?;
    document
        .validate(&data)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let operands = resources::resolve(
        path,
        &mut value,
        matches!(document, grammar::Document::Contract),
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((value, operands))
}

#[cfg(test)]
fn read(path: &Path, document: grammar::Document) -> Result<Value, String> {
    serde_json::to_value(load(path, document)?.0).map_err(|e| format!("{}: {e}", path.display()))
}

/// Compile a text contract with one normative substring check and a single local service.
///
/// Call once in `build.rs`, passing the service type's YAML name and the Rust
/// path of its invoker in the consuming crate. The invoker accepts `&str`
/// and `&mut feotest::controls::Cost` and returns `Result<String, InvokeError>`.
/// Include `feotest_contract.rs` from Cargo's `OUT_DIR` in the consumer.
///
/// # Errors
///
/// Reports unreadable files, invalid or unsupported declarations, an unresolved
/// service or type, an invalid Rust binding path, or an unavailable output directory.
pub fn compile(
    contract_path: impl AsRef<Path>,
    services_path: impl AsRef<Path>,
    binding: (&str, &str),
) -> Result<(), String> {
    compile_with_bindings(
        contract_path,
        services_path,
        &[Binding::bare(binding.0, binding.1)],
    )
}

/// Compile the two files with the given local type registrations.
///
/// # Errors
///
/// Returns a build diagnostic for invalid sources or registrations and I/O failures.
pub fn compile_with_bindings(
    contract_path: impl AsRef<Path>,
    services_path: impl AsRef<Path>,
    bindings: &[Binding<'_>],
) -> Result<(), String> {
    let contract_path = contract_path.as_ref();
    let services_path = services_path.as_ref();
    for path in [contract_path, services_path] {
        resources::watch(path)?;
    }
    let (authored_services, _) = load(services_path, grammar::Document::Services)?;
    let services = serde_json::to_value(&authored_services).map_err(|e| e.to_string())?;
    let (authored, operands) = load(contract_path, grammar::Document::Contract)?;
    let contract =
        serde_json::to_value(authored).map_err(|e| format!("{}: {e}", contract_path.display()))?;
    let mut symbols = symbols::Symbols::default();
    symbols.register("scorer", "pass-rate");
    for b in bindings {
        if b.name.is_empty() || !symbols.register(b.namespace, b.name) {
            return Err(format!(
                "empty or duplicate {} registration {:?}",
                b.namespace, b.name
            ));
        }
        if b.namespace == "transform" && matches!(b.name, "json" | "xml" | "yaml" | "raw") {
            return Err(format!("reserved transformation name {:?}", b.name));
        }
    }
    semantics::services(&services, &symbols)
        .map_err(|e| format!("{}: {e}", services_path.display()))?;
    semantics::contract(&contract, Some(&services), &symbols)
        .map_err(|e| format!("{}: {e}", contract_path.display()))?;
    let legacy = contract["inputs"].as_array().and_then(|entries| {
        entries
            .iter()
            .position(|entry| entry.get("expected").is_some())
    });
    let mut declaration: syntax::Contract = serde_json::from_value(contract)
        .map_err(|e| format!("{}: {e}", contract_path.display()))?;
    declaration.operands = operands;
    let program = analysis::check(
        declaration,
        serde_yaml::from_value(authored_services)
            .map_err(|e| format!("{}: {e}", services_path.display()))?,
        bindings,
    )
    .map_err(|error| error.render(contract_path, services_path))?;
    let out = env::var_os("OUT_DIR").ok_or("Cargo build script requires OUT_DIR")?;
    let file = Path::new(&out).join("feotest_contract.rs");
    fs::write(&file, prettyplease::unparse(&program.rust()))
        .map_err(|e| format!("{}: {e}", file.display()))?;
    if let Some(i) = legacy {
        println!(
            "cargo:warning={}: inputs[{i}].expected is deprecated; use criterion checks with values and from-input. Existing scoring is preserved in mavai-contract/1.",
            contract_path.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
