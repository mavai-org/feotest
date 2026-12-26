# feotest-build

Compile a pair of YAML declarations from a Cargo build script. Add this crate as a build dependency and feotest 0.7.0 as a regular dependency. Register the local service type in the build script.

```rust
fn main() -> Result<(), String> {
    feotest_build::compile("contract.yaml", "services.yaml", ("local-echo", "crate::echo"))
}
```

The invoker in your crate takes `&str` and `&mut feotest::controls::Cost` and returns `Result<String, feotest::model::InvokeError>`. The compiler supports one service of the registered type with an empty configuration, text inputs and one normative raw-text `contains` criterion. Cargo tracks edits to either file. Include the generated module and use its contract and inputs with the normal feotest runner.

```rust
mod generated {
    include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"));
}

let inputs = generated::inputs();
let result = feotest::ptest::ProbabilisticTest::for_contract(generated::Contract)
    .inputs(&inputs)
    .samples(100)
    .run();
```

The [consumer](tests/consumer) includes the declarations, typed binding and a hand-written comparison contract.
