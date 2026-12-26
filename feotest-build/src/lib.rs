//! Compile a contract and services declaration from a consumer's Cargo build script.
mod analysis;
mod syntax;

use serde::de::DeserializeOwned;
use std::{env, fs, path::Path};

fn read<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let source = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    syntax::parse(&source).map_err(|e| format!("{}: {e}", path.display()))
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
    let contract_path = contract_path.as_ref();
    let services_path = services_path.as_ref();
    for path in [contract_path, services_path] {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let program = analysis::check(read(contract_path)?, read(services_path)?, binding)
        .map_err(|error| error.render(contract_path, services_path))?;
    let out = env::var_os("OUT_DIR").ok_or("Cargo build script requires OUT_DIR")?;
    let file = Path::new(&out).join("feotest_contract.rs");
    fs::write(&file, prettyplease::unparse(&program.rust()))
        .map_err(|e| format!("{}: {e}", file.display()))
}

#[cfg(test)]
mod tests;
