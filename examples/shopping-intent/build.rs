fn main() -> Result<(), String> {
    let contract = if std::env::var_os("CARGO_FEATURE_DEVELOPMENT").is_some() {
        "development.yaml"
    } else {
        "contract.yaml"
    };
    feotest_build::compile_with_bindings(contract, "services.yaml", &[])
}
