fn main() -> Result<(), String> {
    feotest_build::compile_with_bindings("contract.yaml", "services.yaml", BINDINGS)
}
