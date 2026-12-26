use feotest_build::Binding;

fn main() -> Result<(), String> {
    feotest_build::compile_with_bindings(
        "contract.yaml",
        "services.yaml",
        &[
            Binding::bare("echo", "crate::echo"),
            Binding::transform("tokenize", "crate::tokenize"),
            Binding::check("two-words", "crate::two_words"),
        ],
    )
}
