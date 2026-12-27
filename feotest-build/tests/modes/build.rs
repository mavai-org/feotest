fn main() -> Result<(), String> {
    feotest_build::compile(
        "contract.yaml",
        "services.yaml",
        ("local-echo", "crate::echo"),
    )
}
